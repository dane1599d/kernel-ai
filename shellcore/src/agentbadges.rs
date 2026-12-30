//! The roster's packaged agents across a shell restart and a reboot (agents
//! plan P4a, r229's follow-up; P4c-1).
//!
//! The roster is the shell's. `/system/state/agents` (`kai-agents 1`,
//! [`agentid::badgefile`]) keeps the next badge and each packaged agent's
//! badge, name and package SHA-256, never its manifest.
//!
//! - **Saved before it is minted.** [`Shell::install_agent`] writes the file
//!   with the new agent and the badge after its own first, and mints nothing
//!   when that write fails: a gap, never a repeat. A retire writes it again
//!   ([`Shell::forget_badge`]).
//! - **Read at start.** [`Shell::with_saved_badges`] resumes minting at the
//!   file's `next`, and keeps its agents for [`Shell::reconcile_agents`]
//!   (`agentrestore`), which gives each its badge back only once `pkg` shows
//!   it installed with the same SHA-256. No agent installs before then.
//! - **A file out of shape** is kept as `agents.refused`, a fresh one is
//!   written, and the shell starts with the built-in agents: no packaged
//!   agent installs this run, and reconcile removes every installed one, as
//!   no badge for it is known. A file that could not be read is not written
//!   over, and nothing is installed or reconciled this run.

use crate::Shell;
use agentid::badgefile::{self, Saved};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The file's name in audits and the start's unread list.
pub(crate) const AGENTS: &str = "agents file";
/// Why an install is refused after a start that could not resume.
const NOT_THIS_RUN: &str = "no agent is installed until the shell restarts: the agents file \
     on disk was refused or could not be read at start, so the next badge is not known";
/// Why an install is refused before the start's reconcile is done.
const NOT_YET: &str = "no agent is installed until the roster is checked against pkg";

/// What the shell keeps beside the roster for the file.
#[derive(Debug, Default)]
pub(crate) struct Badges {
    /// The saved agents the start's reconcile has still to check, `None` once
    /// it has (or when there is nothing it may do).
    pub(crate) pending: Option<Vec<Saved>>,
    /// Each live packaged agent's package SHA-256, by badge.
    pub(crate) shas: Vec<(u32, [u8; 32])>,
    /// Saved agents `pkg` installs that were not given their badge back this
    /// run, for want of an answer: the file keeps them for the next start,
    /// and their names stay taken.
    pub(crate) kept: Vec<Saved>,
    /// `pkg`'s last refusal to list its agents, audited once.
    pub(crate) list_refused: Option<String>,
    /// The file as the roster is now was not written: written again by
    /// [`Shell::retry_badges`], so a retired agent's line does not wait on
    /// disk for the next start to give its badge back.
    pub(crate) unsaved: bool,
    /// Retired badges llm has not yet said `ok` to retiring: told again by
    /// [`Shell::retry_badges`].
    pub(crate) untold: Vec<u32>,
    /// Agents removed from the roster whose package `pkg` has not removed:
    /// asked again by [`Shell::retry_badges`] (P4c-3).
    pub(crate) unremoved: Vec<String>,
    /// llm's last refusal of each retire it has not taken, audited once
    /// until it changes (r242).
    pub(crate) untold_said: Vec<(u32, String)>,
}

impl Shell {
    /// What `/system/state/agents` holds, resumed from.
    pub(crate) fn with_saved_badges(mut self) -> Self {
        let read = self.host.agents_read();
        let Some(text) = self.read_at_start(AGENTS, read) else {
            // No file: nothing saved, and what `pkg` installs has no badge.
            if !self.unread.contains(&AGENTS) {
                self.badges.pending = Some(Vec::new());
            }
            return self;
        };
        let why = match badgefile::parse(&text) {
            Ok(file) => {
                self.roster.resume_at(file.next);
                self.badges.pending = Some(file.agents);
                return self;
            }
            Err(why) => why,
        };
        self.unread.push(AGENTS);
        self.badges.pending = Some(Vec::new());
        let fresh = badgefile::format(&badgefile::File {
            next: agentid::FIRST_PACKAGED,
            agents: Vec::new(),
        });
        let kept = self
            .host
            .agents_set_aside(&text)
            .and_then(|name| self.host.agents_write(&fresh).map(|()| name));
        match kept {
            Ok(name) => self.host.audit(&format!(
                "the agents file on disk was refused ({why}); it is kept as {name}, and \
                 no agent is installed until the shell restarts"
            )),
            Err(not) => self.host.audit(&format!(
                "the agents file on disk was refused ({why}) and could not be kept aside \
                 ({not}); no agent is installed this run"
            )),
        }
        self
    }

    /// Installs `manifest`'s agent, whose package's SHA-256 is `sha`, on the
    /// roster under the next badge, once the file holds it and a next past it.
    pub fn install_agent(
        &mut self,
        manifest: kaiagent::Manifest,
        sha: [u8; 32],
    ) -> Result<agentid::AgentId, String> {
        self.may_install_agent(&manifest)?;
        let badge = self.roster.next_badge();
        let after = badge
            .checked_add(1)
            .ok_or_else(|| String::from("no badge is left to mint"))?;
        let mut file = self.badge_file();
        file.next = after;
        file.agents.push(Saved {
            badge,
            name: manifest.id.clone(),
            sha,
        });
        self.host
            .agents_write(&badgefile::format(&file))
            .map_err(|why| format!("the next badge could not be saved: {why}"))?;
        let name = manifest.id.clone();
        let id = self
            .roster
            .install(manifest)
            .map_err(|why| format!("the roster: {why}"))?;
        self.badges.shas.push((id.badge(), sha));
        // An older remove of its name, still asked of pkg, is not this
        // install's to take away (r250).
        self.badges.unremoved.retain(|n| *n != name);
        Ok(id)
    }

    /// Why [`Shell::install_agent`] would refuse `manifest` now, if it would:
    /// asked before the file is written, since a refusal after it would leave
    /// a file the next start refuses (r238), and before an install's card.
    pub(crate) fn may_install_agent(&self, manifest: &kaiagent::Manifest) -> Result<(), String> {
        if self.unread.contains(&AGENTS) {
            return Err(String::from(NOT_THIS_RUN));
        }
        if self.badges.pending.is_some() {
            return Err(String::from(NOT_YET));
        }
        if let Some(kept) = self.badges.kept.iter().find(|k| k.name == manifest.id) {
            return Err(format!(
                "{} is installed and keeps badge {} until the shell restarts",
                kept.name, kept.badge
            ));
        }
        // The kept ones hold places in the file too, which holds no more
        // than the roster may (rc82).
        let live = self
            .roster
            .iter()
            .filter(|a| a.manifest().is_some())
            .count();
        if live + self.badges.kept.len() >= agentid::MAX_PACKAGED {
            return Err(format!("the roster: {}", agentid::InstallError::Full));
        }
        self.roster
            .may_install(manifest)
            .map_err(|why| format!("the roster: {why}"))
    }

    /// Drops retired agent `badge` from the file, and tells llm it is
    /// retired. What fails is tried again ([`Shell::retry_badges`]).
    pub(crate) fn forget_badge(&mut self, badge: u32) {
        self.badges.shas.retain(|(b, _)| *b != badge);
        self.save_badges();
        self.badges.untold.push(badge);
        self.tell_retired();
    }

    /// What a retire left undone, tried again: the file written as the
    /// roster is now, and llm told of each retired badge.
    pub fn retry_badges(&mut self) {
        if self.badges.unsaved {
            self.save_badges();
        }
        self.tell_retired();
        self.retry_removes();
    }

    /// llm's `agent-retire` for each badge it has not said `ok` to.
    pub(crate) fn tell_retired(&mut self) {
        let untold = core::mem::take(&mut self.badges.untold);
        self.badges.untold_said.retain(|(b, _)| untold.contains(b));
        for badge in untold {
            let told = self.host.agent_llm(&format!("agent-retire {badge}"));
            if told.as_deref() != Ok("ok") {
                let said = format!("{told:?}");
                let before = self.badges.untold_said.iter().find(|(b, _)| *b == badge);
                if before.is_none_or(|(_, last)| *last != said) {
                    self.host.audit(&format!(
                        "agents: llm has not taken badge {badge}'s retire yet: {said}"
                    ));
                }
                self.badges.untold_said.retain(|(b, _)| *b != badge);
                self.badges.untold_said.push((badge, said));
                self.badges.untold.push(badge);
            }
        }
    }

    /// Writes the file as the roster is now, unless it may not be written
    /// this run or the start's reconcile has still to read it.
    pub(crate) fn save_badges(&mut self) {
        if self.unread.contains(&AGENTS) || self.badges.pending.is_some() {
            return;
        }
        let text = badgefile::format(&self.badge_file());
        let saved = self.host.agents_write(&text);
        // Audited once, not at every retry (r242).
        if let Err(why) = &saved
            && !self.badges.unsaved
        {
            self.host
                .audit(&format!("the agents file could not be saved: {why}"));
        }
        self.badges.unsaved = saved.is_err();
    }

    /// The file for the roster as it is now.
    fn badge_file(&self) -> badgefile::File {
        let mut agents: Vec<Saved> = self
            .roster
            .iter()
            .filter(|agent| agent.manifest().is_some())
            .filter_map(|agent| {
                let badge = agent.id().badge();
                let (_, sha) = self.badges.shas.iter().find(|(b, _)| *b == badge)?;
                Some(Saved {
                    badge,
                    name: String::from(agent.name().as_str()),
                    sha: *sha,
                })
            })
            .collect();
        agents.extend(self.badges.kept.iter().cloned());
        agents.sort_by_key(|saved| saved.badge);
        badgefile::File {
            next: self.roster.next_badge(),
            agents,
        }
    }
}
