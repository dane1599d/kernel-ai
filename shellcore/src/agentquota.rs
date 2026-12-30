//! The agent rows (row F5 of `docs/plans/agents-os.md`; ADR 0013 section 2):
//! `agent_list` and `agent_quota_set`, the person's, carried out through llm,
//! which holds each agent's tokens a day by badge and takes `quota-set` and
//! `quota-list` from the shell's route alone (`agentsched::jobs::Quota`).
//!
//! - **Lowering runs, raising asks**, like `app_mem_limit`: a quota above the
//!   one in force (none is no limit, so any quota on an agent with none is a
//!   lowering) asks on the card with the old and the new, and only its yes
//!   sets it. A vague line's reading asks too.
//! - **Undo puts it back**: the entry's inverse is the quota it replaced.
//! - **The person's alone**: an agent's step never sets or reads one.

use crate::actions::{How, Pending};
use crate::actlog::{Change, Entry, Form, State};
use crate::goalrows::Asked;
use crate::undo::{Inverse, Name, Refused};
use crate::{Reply, Shell};
use agentabi::Tier;
use agentabi::consent::{Decision, Why};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use termcore::once::{CallArg, call_text};

/// What an agent's step is told.
pub const PERSON_ONLY: &str = "agents' quotas are the person's: an agent may not set or read them";

/// A raise waiting for the card's yes: the agent and its new tokens a day.
#[derive(Clone, Debug)]
pub(crate) struct Raise {
    agent: String,
    tokens: u32,
    /// The quota the card showed it replacing.
    from: Option<u32>,
}

/// One line of llm's `quota-list`.
struct Listed<'a> {
    agent: &'a str,
    class: &'a str,
    used: &'a str,
    quota: Option<u32>,
    state: &'a str,
}

/// `quota-list`'s lines; a line out of shape is left out.
fn listed(text: &str) -> Vec<Listed<'_>> {
    text.lines()
        .filter_map(|line| {
            let mut words = line.split(' ');
            let (agent, class, used, quota, state) = (
                words.next()?,
                words.next()?,
                words.next()?,
                words.next()?,
                words.next()?,
            );
            let quota = match quota {
                "none" => None,
                n => Some(n.parse().ok()?),
            };
            Some(Listed {
                agent,
                class,
                used,
                quota,
                state,
            })
        })
        .collect()
}

/// A quota in words.
fn quota_words(quota: Option<u32>) -> String {
    quota.map_or_else(|| String::from("no quota"), |t| format!("{t} tokens a day"))
}

/// A quota as llm takes it.
fn quota_word(quota: Option<u32>) -> String {
    quota.map_or_else(|| String::from("none"), |t| format!("{t}"))
}

impl Shell {
    /// An agent row's call, with the door's decision.
    pub(crate) fn agent_call(
        &mut self,
        id: u64,
        request: &str,
        row: &str,
        values: &[(&'static str, String)],
        decision: Decision,
    ) -> Reply {
        if self.agent_acting().is_some() {
            return Reply::err(PERSON_ONLY);
        }
        let value = |name: &str| {
            values
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| v.trim_matches('"'))
        };
        match row {
            "agent_list" => self.agent_list(id, request),
            _ => {
                let agent = value("agent").unwrap_or_default();
                match value("tokens").and_then(|t| t.parse::<u32>().ok()) {
                    Some(tokens) => self.agent_quota_set(id, request, agent, tokens, decision),
                    None => Reply::err("agent_quota_set needs the tokens a day"),
                }
            }
        }
    }

    /// llm's `quota-list`.
    fn quota_list(&self) -> Result<String, String> {
        self.host
            .agent_quota("quota-list")
            .map_err(|why| format!("the agents could not be listed: {why}"))
    }

    /// `agent_list`: each agent's class, tokens used today, quota and state.
    fn agent_list(&mut self, id: u64, request: &str) -> Reply {
        let text = match self.quota_list() {
            Ok(text) => text,
            Err(why) => return Reply::err(why),
        };
        // llm meters the goals agent whether or not the plan runs it.
        let goals = self.unplanned("goal_list", "").is_none();
        let lines: Vec<String> = listed(&text)
            .iter()
            .filter(|a| goals || a.agent != "goals")
            .map(|a| {
                format!(
                    "{} ({}): {} tokens today, {}, {}",
                    a.agent,
                    a.class,
                    a.used,
                    quota_words(a.quota),
                    a.state
                )
            })
            .collect();
        self.record(id, request, "agent_list()", "ran");
        Reply::ok(lines.join("\n"))
    }

    /// `agent_quota_set`: a lowering runs; a raise, or a vague line's
    /// reading, asks on the card.
    fn agent_quota_set(
        &mut self,
        id: u64,
        request: &str,
        agent: &str,
        tokens: u32,
        decision: Decision,
    ) -> Reply {
        let text = match self.quota_list() {
            Ok(text) => text,
            Err(why) => return Reply::err(why),
        };
        let Some(now) = listed(&text)
            .iter()
            .find(|a| a.agent == agent)
            .map(|a| a.quota)
        else {
            return Reply::err(format!("{agent} is not an agent"));
        };
        let raise = now.is_some_and(|now| tokens > now);
        let runs = decision.tier == Tier::Run && decision.why != Why::TakenAs;
        if runs && !raise {
            let how = How {
                form: Form::Call,
                tier: Tier::Run,
                consent: String::from("asked"),
            };
            return self.quota_set(id, request, agent, tokens, now, how);
        }
        let call = call_text(
            "agent_quota_set",
            &[CallArg::Text(agent), CallArg::Int(i64::from(tokens))],
        )
        .unwrap_or_default();
        // The card shows the call itself: its ONCE names it. A lowering asks
        // only for a vague line's reading, or one steered by a read.
        let (verb, why) = match raise {
            true => ("Raise", "a raise of an agent's quota always asks"),
            false => ("Lower", "the request did not plainly name this change"),
        };
        let question = format!("{verb} {agent} from {} with {call}?", quota_words(now));
        let asked = Asked {
            call: &call,
            note: format!(
                "{agent} may use {tokens} tokens a day; undo puts back {}",
                quota_words(now)
            ),
            question,
            why,
        };
        let raise = Raise {
            agent: String::from(agent),
            tokens,
            from: now,
        };
        self.card_ask(id, request, asked, |pending| pending.quota = Some(raise))
    }

    /// Sets `agent`'s tokens a day, logged with the quota it replaced as its
    /// undo; `from` is the quota read before, which an answer llm gave too late
    /// is logged with once llm is seen to hold the new one.
    fn quota_set(
        &mut self,
        id: u64,
        request: &str,
        agent: &str,
        tokens: u32,
        from: Option<u32>,
        how: How,
    ) -> Reply {
        let Some(name) = Name::new(agent) else {
            return Reply::err(format!("{agent} is not an agent"));
        };
        let before = match self.set_quota(agent, Some(tokens)) {
            Ok(before) => before,
            // llm may have taken it after the call gave up: read what holds.
            Err(why) => match self.quota_of(agent) {
                Ok(Some(held)) if held == Some(tokens) => from,
                _ => return Reply::err(format!("Not set: {why}")),
            },
        };
        let unsaved = self.saved_note(agent, Some(tokens));
        let call = call_text(
            "agent_quota_set",
            &[CallArg::Text(agent), CallArg::Int(i64::from(tokens))],
        )
        .unwrap_or_default();
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: how.form,
            of: None,
            tier: Some(how.tier),
            pack: None,
            consent: how.consent,
            state: State::Done,
            request: String::from(request),
            script: call,
            outcome: String::from("ran"),
            changes: alloc::vec![Change {
                action: String::from("agent_quota_set"),
                owner: String::from("llm"),
                res: format!("agent {agent}"),
                before: quota_word(before),
                after: quota_word(Some(tokens)),
                inverse: Some(Inverse::Quota {
                    agent: name,
                    tokens: before,
                }),
            }],
        });
        self.save_log_marking(id);
        Reply::ok(format!(
            "{agent} may use {tokens} tokens a day (was {}){unsaved}. undo",
            quota_words(before)
        ))
    }

    /// Saves `agent`'s quota for llm's restarts: nothing to say, or that it
    /// holds only until then.
    fn saved_note(&mut self, agent: &str, tokens: Option<u32>) -> String {
        match self.save_quota(agent, tokens) {
            Ok(()) => String::new(),
            Err(why) => format!("; it holds until llm restarts, since it was not saved ({why})"),
        }
    }

    /// llm's `quota-set`: the quota it replaced.
    fn set_quota(&self, agent: &str, tokens: Option<u32>) -> Result<Option<u32>, String> {
        let said = self
            .host
            .agent_quota(&format!("quota-set {agent} {}", quota_word(tokens)))?;
        match said.trim() {
            "none" => Ok(None),
            n => n
                .parse()
                .map(Some)
                .map_err(|_| format!("llm answered {n:?}")),
        }
    }

    /// The undo of an `agent_quota_set`: `agent`'s quota back to `tokens`,
    /// and the redo, the quota that undo replaced.
    /// Only while llm still holds what the change left (`after`), unless
    /// `anyway`: a quota moved since (llm's restart) asks first.
    pub(crate) fn revert_quota(
        &mut self,
        agent: &str,
        tokens: Option<u32>,
        after: &str,
        anyway: bool,
    ) -> Result<(String, Inverse), Refused> {
        let name =
            Name::new(agent).ok_or_else(|| Refused::Failed(format!("{agent} is not an agent")))?;
        let held = self.quota_of(agent).map_err(Refused::Failed)?;
        let Some(held) = held else {
            return Err(Refused::Failed(format!("{agent} is not an agent")));
        };
        if !anyway && quota_word(held) != after {
            return Err(Refused::Moved(quota_words(held)));
        }
        let before = self.set_quota(agent, tokens).map_err(Refused::Failed)?;
        let unsaved = self.saved_note(agent, tokens);
        let text = format!("{agent} has {} again{unsaved}", quota_words(tokens));
        Ok((
            text,
            Inverse::Quota {
                agent: name,
                tokens: before,
            },
        ))
    }

    /// `agent`'s quota as llm holds it now: `None` if llm knows no such agent.
    fn quota_of(&self, agent: &str) -> Result<Option<Option<u32>>, String> {
        let text = self.quota_list()?;
        Ok(listed(&text)
            .iter()
            .find(|a| a.agent == agent)
            .map(|a| a.quota))
    }

    /// `show` for a raise's ask.
    pub(crate) fn show_quota_ask(&mut self, pending: Pending) -> Reply {
        let id = pending.id;
        let shown = crate::script::shown(id, &pending.checked);
        self.pending = Some(pending);
        Reply {
            ok: true,
            text: format!("quota ask {id}: answer it on its card, Allow or Deny\n{shown}"),
            confirm: Some(id),
            more: false,
        }
    }

    /// The answer to a raise's ask: an Allow whose ONCE checks sets it.
    pub(crate) fn answer_quota(&mut self, pending: Pending, text: &str) -> Reply {
        let Some(raise) = pending.quota.clone() else {
            return Reply::err("nothing to confirm");
        };
        if let Err(reply) = self.allowed(&pending, text) {
            return reply;
        }
        let how = How {
            consent: String::from("yes"),
            ..pending.how.clone()
        };
        let reply = self.quota_set(
            pending.id,
            &pending.request,
            &raise.agent,
            raise.tokens,
            raise.from,
            how,
        );
        self.remember(&pending, &reply.text);
        reply
    }
}
