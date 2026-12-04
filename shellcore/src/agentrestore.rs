//! The start's reconcile of the roster file with `pkg` (agents plan P4c-1;
//! P4 design check, findings 5, 18, 19 and 26; r238).
//!
//! Once `pkg` has answered for every agent the file saved
//! ([`crate::agentbadges`]), and not before (a pass that loses `pkg` halfway
//! changes nothing and is tried again whole), each saved agent:
//!
//! - **installed with the same SHA-256** (`agent-list`) gets its badge back,
//!   under the manifest `pkg` reads from its verified package
//!   (`agent-manifest`, the hash matched again), never one from the file; llm
//!   is told of it (`agent-add`) and it is run (`agent-run`): after a reboot
//!   nothing else runs it;
//! - **not installed, or installed at another SHA-256**, is retired: llm is
//!   told (`agent-retire`), its memories go as a retire's do, and the file
//!   drops it (a crash between an install's file write and its switch);
//! - **installed, but its manifest not had** (`pkg` answered `err`, or
//!   something out of shape) is left installed and not run: the file keeps
//!   it, and the next start asks again.
//!
//! Each agent `pkg` installs that the file does not name is removed
//! (`agent-remove`), with its memories: a crash between a remove's file write
//! and its switch, or a file missing or refused at start. The person is told
//! of every agent taken off. Until this is done no agent installs.

use crate::Shell;
use agentid::badgefile::Saved;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// An installed agent as `agent-list` gives it: its name and SHA-256.
type Listed = (String, [u8; 32]);

/// What `pkg`'s answers say to do with a saved agent.
enum Found {
    Restore(kaiagent::Manifest),
    /// `pkg` does not install that package: retired, for the reason given.
    Retire(String),
    /// `pkg` installs it but its manifest was not had: kept, for why.
    Keep(String),
}

impl Shell {
    /// Reconciles the roster with `pkg`: true once done, false when `pkg` did
    /// not answer and it is to be tried again.
    pub fn reconcile_agents(&mut self) -> bool {
        let Some(saved) = self.badges.pending.clone() else {
            return true;
        };
        let (listed, unread) = match self.host.agent_pkg("agent-list") {
            Err(_) => return false,
            Ok(Ok(text)) => listed(&text),
            Ok(Err(why)) => {
                if self.badges.list_refused.as_ref() != Some(&why) {
                    self.host
                        .audit(&format!("agents: pkg did not list its agents: {why}"));
                    self.badges.list_refused = Some(why);
                }
                return false;
            }
        };
        // Every answer first, nothing changed: a retry starts clean (r238).
        let mut found = Vec::new();
        for entry in &saved {
            let installed = listed
                .iter()
                .any(|(n, sha)| *n == entry.name && *sha == entry.sha);
            found.push(match installed {
                // A line out of shape is no proof it is not installed (rc82).
                _ if unread.contains(&entry.name) => {
                    Found::Keep(String::from("pkg's list line for it is out of shape"))
                }
                true => match self.saved_manifest(entry) {
                    Ok(found) => found,
                    Err(()) => return false,
                },
                false => Found::Retire(String::from("pkg does not install that package")),
            });
        }
        let mut restored = Vec::new();
        let mut gone = Vec::new();
        for (entry, found) in saved.iter().zip(found) {
            let found = match found {
                Found::Restore(manifest) => match self.roster.restore(entry.badge, manifest) {
                    Ok(_) => {
                        self.badges.shas.push((entry.badge, entry.sha));
                        restored.push(entry.badge);
                        continue;
                    }
                    Err(why) => Found::Keep(format!("the roster: {why}")),
                },
                other => other,
            };
            match found {
                Found::Retire(why) => {
                    self.retire_saved(entry, &why);
                    gone.push((entry.name.clone(), why));
                }
                Found::Keep(why) => {
                    self.host.audit(&format!(
                        "agents: {} (badge {}) is left installed and not run this start: {why}",
                        entry.name, entry.badge
                    ));
                    self.badges.kept.push(entry.clone());
                }
                Found::Restore(_) => {}
            }
        }
        for (name, _) in &listed {
            let known = restored_or_kept(&saved, &restored, &self.badges.kept, name);
            // Only a remove `pkg` made is told as one (rc82).
            if !known && self.remove_unknown(name) && !gone.iter().any(|(n, _)| n == name) {
                gone.push((name.clone(), String::from("the roster has no badge for it")));
            }
        }
        if !gone.is_empty() {
            let named: Vec<String> = gone.iter().map(|(n, why)| format!("{n} ({why})")).collect();
            self.notices.push(format!(
                "These agents were taken off at start, with their memories: {}. \
                 Install them again to use them.",
                named.join(", ")
            ));
        }
        self.badges.pending = None;
        self.save_badges();
        for badge in restored {
            self.run_restored(badge);
        }
        true
    }

    /// What `pkg`'s manifest for saved agent `entry` says to do: `Err(())`
    /// when `pkg` did not answer.
    fn saved_manifest(&mut self, entry: &Saved) -> Result<Found, ()> {
        let answer = self
            .host
            .agent_pkg(&format!("agent-manifest {}", entry.name))
            .map_err(|_| ())?;
        let text = match answer {
            Ok(text) => text,
            Err(why) => return Ok(Found::Keep(format!("pkg has no manifest for it: {why}"))),
        };
        let Some((head, manifest)) = text.split_once('\n') else {
            return Ok(Found::Keep(String::from(
                "pkg's manifest answer is out of shape",
            )));
        };
        let hex = crate::agentinstall::hex(&entry.sha);
        let package = format!("{} sha256=", entry.name);
        if !head.starts_with(&format!("{package}{hex} place=installed ")) {
            return Ok(match head.strip_prefix(&package) {
                Some(rest) if !rest.starts_with(&hex) => {
                    Found::Retire(String::from("pkg installs another package"))
                }
                _ => Found::Keep(format!("pkg's answer is not for the saved package: {head}")),
            });
        }
        Ok(match kaiagent::Manifest::parse(manifest) {
            Ok(manifest) if manifest.id == entry.name => Found::Restore(manifest),
            Ok(_) => Found::Keep(String::from("pkg's manifest names another agent")),
            Err(why) => Found::Keep(format!("its manifest is refused: {why}")),
        })
    }

    /// Saved agent `entry`, not given its badge back for `why`: llm is told
    /// it is retired, until it says `ok` (rc82), and its memories go as a
    /// retire's do.
    fn retire_saved(&mut self, entry: &Saved, why: &str) {
        self.host.audit(&format!(
            "agents: {} (badge {}) is retired at start: {why}",
            entry.name, entry.badge
        ));
        self.badges.untold.push(entry.badge);
        self.tell_retired();
        self.trash_agents_memories(&entry.name);
    }

    /// Installed agent `name`, with no badge: removed, and its memories with
    /// it once `pkg` has. Whether `pkg` removed it.
    fn remove_unknown(&mut self, name: &str) -> bool {
        let said = self.host.agent_pkg(&format!("agent-remove {name}"));
        self.host.audit(&format!(
            "agents: {name} is installed with no badge on the roster, so it is removed: {said:?}"
        ));
        let removed = matches!(said, Ok(Ok(_)));
        if removed {
            self.trash_agents_memories(name);
        }
        removed
    }

    /// Restored agent `badge`: llm is told of it first, then it is run under
    /// it, since after a reboot nothing else does.
    fn run_restored(&mut self, badge: u32) {
        let Some(agent) = self.roster.iter().find(|a| a.id().badge() == badge) else {
            return;
        };
        let name = String::from(agent.name().as_str());
        let manifest = agent.manifest().map(kaiagent::Manifest::format);
        if let Some(manifest) = manifest {
            let told = self
                .host
                .agent_llm(&format!("agent-add {badge}\n{manifest}"));
            if told.as_deref() != Ok("ok") {
                self.host
                    .audit(&format!("agents: llm was not told of {name}: {told:?}"));
            }
        }
        let said = self
            .host
            .agent_pkg(&format!("agent-run {name} badge={badge}"));
        if !matches!(said, Ok(Ok(_))) {
            self.host
                .audit(&format!("agents: {name} did not run at start: {said:?}"));
        }
    }
}

/// Whether installed agent `name` keeps its package: restored, or kept.
fn restored_or_kept(saved: &[Saved], restored: &[u32], kept: &[Saved], name: &str) -> bool {
    kept.iter().any(|k| k.name == name)
        || saved
            .iter()
            .any(|e| e.name == name && restored.contains(&e.badge))
}

/// `agent-list`'s lines after `ok`: each `<name> <sha256>`; and the first
/// word of each line out of shape, whose saved agent is kept, not retired.
fn listed(text: &str) -> (Vec<Listed>, Vec<String>) {
    let mut listed = Vec::new();
    let mut unread = Vec::new();
    for line in text.lines().filter(|line| !line.is_empty()) {
        let (name, hex) = line.split_once(' ').unwrap_or((line, ""));
        match unhex(hex) {
            Some(sha) => listed.push((String::from(name), sha)),
            None => unread.push(String::from(name)),
        }
    }
    (listed, unread)
}

/// 64 lowercase hex digits as a SHA-256.
pub(crate) fn unhex(text: &str) -> Option<[u8; 32]> {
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
