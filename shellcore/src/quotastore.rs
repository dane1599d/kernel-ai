//! The agents' quotas the person set, kept in `/system/state/quotas` so a
//! lowering survives llm's restart (the manager's follow-up to F5). llm
//! holds the quotas only in its memory; the shell keeps the file, writes it
//! with each `agent_quota_set` and its undo, and tells llm again whatever it
//! has lost ([`Shell::replay_quotas`], each pass, at most every
//! [`REPLAY_NS`], and never while no quota is set).
//!
//! The file is `kai-quotas 1`, then one line an agent with a quota, `<agent>
//! <tokens a day>`. An agent with none has no line. A file out of shape is
//! audited and read as no quota, and is not written over until a quota is
//! set again: a lowering the person made is not lifted by a guess.

use crate::Shell;
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;

/// The file's first line.
pub const HEADER: &str = "kai-quotas 1";
/// How often, at most, llm's quotas are held to the file's.
pub const REPLAY_NS: u64 = 10_000_000_000;

/// The quotas as the file last gave them, and when llm was last checked.
#[derive(Clone, Debug, Default)]
pub(crate) struct QuotaBook {
    saved: Option<BTreeMap<String, u32>>,
    checked_ns: Option<u64>,
}

/// The quotas `text` holds, or `None` if it is out of shape.
pub(crate) fn parse(text: &str) -> Option<BTreeMap<String, u32>> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut quotas = BTreeMap::new();
    for line in lines.filter(|l| !l.is_empty()) {
        let (agent, tokens) = line.split_once(' ')?;
        if !agentabi::AGENTS.contains(&agent) || !tokens.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        quotas.insert(String::from(agent), tokens.parse().ok()?);
    }
    Some(quotas)
}

/// The file for `quotas`.
pub(crate) fn encode(quotas: &BTreeMap<String, u32>) -> String {
    let mut text = format!("{HEADER}\n");
    for (agent, tokens) in quotas {
        text.push_str(&format!("{agent} {tokens}\n"));
    }
    text
}

impl Shell {
    /// The saved quotas, read once.
    fn saved_quotas(&mut self) -> BTreeMap<String, u32> {
        if let Some(saved) = &self.quota_book.saved {
            return saved.clone();
        }
        let saved = match self.host.quotas_read() {
            Ok(None) => BTreeMap::new(),
            Ok(Some(text)) => parse(&text).unwrap_or_else(|| {
                self.host
                    .audit("agent quotas: /system/state/quotas is out of shape; none is replayed");
                BTreeMap::new()
            }),
            // Read again on the next pass.
            Err(why) => {
                self.host.audit(&format!(
                    "agent quotas: the saved quotas were not read: {why}"
                ));
                return BTreeMap::new();
            }
        };
        self.quota_book.saved = Some(saved.clone());
        saved
    }

    /// Saves `agent`'s quota, `tokens` a day or none, beside the others.
    pub(crate) fn save_quota(&mut self, agent: &str, tokens: Option<u32>) -> Result<(), String> {
        let mut quotas = self.saved_quotas();
        match tokens {
            Some(tokens) => quotas.insert(String::from(agent), tokens),
            None => quotas.remove(agent),
        };
        self.quota_book.saved = Some(quotas.clone());
        self.host.quotas_write(&encode(&quotas))
    }

    /// Tells llm each saved quota it does not hold, as after its restart. At
    /// most every [`REPLAY_NS`]; nothing at all while none is saved.
    pub fn replay_quotas(&mut self) {
        let now = self.host.now_ns();
        if self
            .quota_book
            .checked_ns
            .is_some_and(|at| now.saturating_sub(at) < REPLAY_NS)
        {
            return;
        }
        self.quota_book.checked_ns = Some(now);
        let saved = self.saved_quotas();
        if saved.is_empty() {
            return;
        }
        // llm not up yet: the next pass tries again.
        let Ok(held) = self.host.agent_quota("quota-list") else {
            return;
        };
        for (agent, tokens) in &saved {
            let holds = held.lines().any(|line| {
                let mut words = line.split(' ');
                words.next() == Some(agent) && words.nth(2) == Some(&format!("{tokens}"))
            });
            if holds {
                continue;
            }
            let told = self
                .host
                .agent_quota(&format!("quota-set {agent} {tokens}"));
            let said = match told {
                Ok(_) => format!(
                    "agent quotas: llm was told again that {agent} may use {tokens} tokens a day"
                ),
                Err(why) => format!("agent quotas: llm was not told {agent}'s quota again: {why}"),
            };
            self.host.audit(&said);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_reads_back_and_a_bad_one_is_none() {
        let mut quotas = BTreeMap::new();
        quotas.insert(String::from("goals"), 0);
        quotas.insert(String::from("maint"), 500);
        assert_eq!(parse(&encode(&quotas)), Some(quotas));
        assert_eq!(parse(&encode(&BTreeMap::new())), Some(BTreeMap::new()));
        for bad in [
            "",
            "kai-quotas 2\n",
            "kai-quotas 1\ngoals\n",
            "kai-quotas 1\nkai 5\n",
            "kai-quotas 1\ngoals -1\n",
            "kai-quotas 1\ngoals 99999999999\n",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
    }
}
