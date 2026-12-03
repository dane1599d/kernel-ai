//! The start's reconcile of the roster file with `pkg` (agents plan P4c-1;
//! P4 design check, findings 5, 18, 19 and 26).
//!
//! Once `pkg` answers, each agent the file saved ([`crate::agentbadges`]):
//!
//! - **installed with the same SHA-256** (`agent-list`) gets its badge back,
//!   under the manifest `pkg` reads from its verified package
//!   (`agent-manifest`, the hash matched again), never one from the file, and
//!   is run under it (`agent-run`): after a reboot nothing else runs it;
//! - **not installed, or at another SHA-256**, is retired: llm is told
//!   (`agent-retire`), and the file drops it (a crash between an install's
//!   file write and its switch).
//!
//! Each agent `pkg` installs that the file does not name is removed
//! (`agent-remove`): a crash between a remove's file write and its switch, or
//! a file refused at start. Until this is done no agent installs; a `pkg` that
//! does not answer is asked again later, and one that answers `err` for an
//! agent is taken at its word.

use crate::Shell;
use agentid::badgefile::Saved;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// An installed agent as `agent-list` gives it: its name and SHA-256.
type Listed = (String, [u8; 32]);

impl Shell {
    /// Reconciles the roster with `pkg`: true once done, false when `pkg` did
    /// not answer and it is to be tried again.
    pub fn reconcile_agents(&mut self) -> bool {
        let Some(saved) = self.badges.pending.clone() else {
            return true;
        };
        let listed = match self.host.agent_pkg("agent-list") {
            Err(_) => return false,
            Ok(Ok(text)) => listed(&text),
            Ok(Err(why)) => {
                self.host
                    .audit(&format!("agents: pkg did not list its agents: {why}"));
                return false;
            }
        };
        let mut restored = Vec::new();
        for entry in &saved {
            let installed = listed
                .iter()
                .any(|(n, sha)| *n == entry.name && *sha == entry.sha);
            let kept = match installed {
                true => match self.restore_saved(entry) {
                    Ok(kept) => kept,
                    // pkg did not answer: the whole reconcile again later.
                    Err(()) => return false,
                },
                false => Err(String::from("pkg does not install it at that sha256")),
            };
            match kept {
                Ok(()) => restored.push(entry.badge),
                Err(why) => self.retire_saved(entry, &why),
            }
        }
        for (name, _) in &listed {
            let known = saved
                .iter()
                .any(|e| e.name == *name && restored.contains(&e.badge));
            if !known {
                let said = self.host.agent_pkg(&format!("agent-remove {name}"));
                self.host.audit(&format!(
                    "agents: {name} is installed with no badge on the roster, so it is \
                     removed: {said:?}"
                ));
            }
        }
        self.badges.pending = None;
        self.save_badges();
        for badge in restored {
            self.run_restored(badge);
        }
        true
    }

    /// Saved agent `entry` back on the roster under its badge, with the
    /// manifest of the package `pkg` installs: `Err(())` when `pkg` did not
    /// answer, else whether it is back, and why not.
    fn restore_saved(&mut self, entry: &Saved) -> Result<Result<(), String>, ()> {
        let answer = self
            .host
            .agent_pkg(&format!("agent-manifest {}", entry.name))
            .map_err(|_| ())?;
        let text = match answer {
            Ok(text) => text,
            Err(why) => return Ok(Err(format!("pkg has no manifest for it: {why}"))),
        };
        let Some((head, manifest)) = text.split_once('\n') else {
            return Ok(Err(String::from("pkg's manifest answer is out of shape")));
        };
        let hex: String = entry.sha.iter().map(|b| format!("{b:02x}")).collect();
        let want = format!("{} sha256={hex} place=installed ", entry.name);
        if !head.starts_with(&want) {
            return Ok(Err(format!("pkg's package is not the saved one: {head}")));
        }
        let manifest = match kaiagent::Manifest::parse(manifest) {
            Ok(manifest) if manifest.id == entry.name => manifest,
            Ok(_) => return Ok(Err(String::from("pkg's manifest names another agent"))),
            Err(why) => return Ok(Err(format!("its manifest is refused: {why}"))),
        };
        Ok(match self.roster.restore(entry.badge, manifest) {
            Ok(_) => {
                self.badges.shas.push((entry.badge, entry.sha));
                Ok(())
            }
            Err(why) => Err(format!("the roster: {why}")),
        })
    }

    /// Saved agent `entry`, not given its badge back for `why`: llm is told
    /// it is retired, and the file drops it.
    fn retire_saved(&mut self, entry: &Saved, why: &str) {
        let told = self
            .host
            .agent_llm(&format!("agent-retire {}", entry.badge));
        self.host.audit(&format!(
            "agents: {} (badge {}) is retired at start: {why}; llm: {told:?}",
            entry.name, entry.badge
        ));
    }

    /// Runs restored agent `badge` under it: after a reboot nothing else does.
    fn run_restored(&mut self, badge: u32) {
        let Some(name) = self
            .roster
            .caller(badge)
            .ok()
            .map(|c| String::from(c.name().as_str()))
        else {
            return;
        };
        let said = self
            .host
            .agent_pkg(&format!("agent-run {name} badge={badge}"));
        if !matches!(said, Ok(Ok(_))) {
            self.host
                .audit(&format!("agents: {name} did not run at start: {said:?}"));
        }
    }
}

/// `agent-list`'s lines after `ok`: each `<name> <sha256>`; a line out of
/// shape is left out, so its agent counts as not installed.
fn listed(text: &str) -> Vec<Listed> {
    text.lines()
        .filter_map(|line| {
            let (name, hex) = line.split_once(' ')?;
            Some((String::from(name), unhex(hex)?))
        })
        .collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 || !bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut sha = [0u8; 32];
    for (at, pair) in bytes.chunks(2).enumerate() {
        sha[at] = u8::from_str_radix(core::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(sha)
}
