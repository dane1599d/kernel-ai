//! A packaged agent's badge across a shell restart (agents plan P4a, r229's
//! follow-up).
//!
//! The roster is the shell's, so a shell that restarted would mint from the
//! first packaged badge again, and give a new agent a badge this boot already
//! gave. llm (its `highest`) and the kernel (a badge bound to another line)
//! would refuse it, so the install would fail; the shell must not try.
//!
//! - **Saved before it is minted.** [`Shell::install_agent`] writes the badge
//!   after the one it is about to mint to `/system/state/agents`
//!   (`kai-agents 1`, [`agentid::badgefile`]) first, and mints nothing when
//!   that write fails. A number the file passes but no install took is never
//!   handed out: a gap, never a repeat.
//! - **Resumed at start.** [`Shell::with_saved_badges`] reads the file, and
//!   the roster mints from the number it holds on.
//! - **A file out of shape** is kept as `agents.refused`, a fresh one is
//!   written for the next start, and no packaged agent is installed this run:
//!   the number the shell would resume from is not known. A file that could
//!   not be read is not written over, and installs nothing either. The shell
//!   starts in both, with the built-in agents.

use crate::Shell;
use agentid::badgefile;
use alloc::format;
use alloc::string::String;

/// The file's name in audits and the start's unread list.
pub(crate) const AGENTS: &str = "agents file";
/// Why an install is refused after a start that could not resume.
const NOT_THIS_RUN: &str = "no agent is installed until the shell restarts: the agents file \
     on disk was refused or could not be read at start, so the next badge is not known";

impl Shell {
    /// The next badge `/system/state/agents` holds, resumed from.
    pub(crate) fn with_saved_badges(mut self) -> Self {
        let read = self.host.agents_read();
        let Some(text) = self.read_at_start(AGENTS, read) else {
            return self;
        };
        let why = match badgefile::parse(&text) {
            Ok(next) => {
                self.roster.resume_at(next);
                return self;
            }
            Err(why) => why,
        };
        self.unread.push(AGENTS);
        let fresh = badgefile::format(agentid::FIRST_PACKAGED);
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

    /// Installs `manifest`'s agent on the roster under the next badge, once
    /// the file says the next one is past it.
    pub fn install_agent(
        &mut self,
        manifest: kaiagent::Manifest,
    ) -> Result<agentid::AgentId, String> {
        if self.unread.contains(&AGENTS) {
            return Err(String::from(NOT_THIS_RUN));
        }
        let after = self
            .roster
            .next_badge()
            .checked_add(1)
            .ok_or_else(|| String::from("no badge is left to mint"))?;
        self.host
            .agents_write(&badgefile::format(after))
            .map_err(|why| format!("the next badge could not be saved: {why}"))?;
        self.roster
            .install(manifest)
            .map_err(|why| format!("the roster: {why}"))
    }
}
