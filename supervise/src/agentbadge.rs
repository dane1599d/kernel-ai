//! A packaged agent's badge at SPAWN (ADR 0013 section 1; row P3): what the
//! kernel checks before it stamps the badge the supervisor gives on the
//! line's routes to `llm` and the shell. The kernel runs this code on its own
//! plan copy, the one authority (ADR 0011 §12); the host tests hold it.
//!
//! - **Only the supervisor gives one**, on SPAWN, which needs SUPERVISE.
//! - **Only to a line whose own plan says `agent=pkg`.** A badge for any other
//!   line is refused, and a line with `agent=pkg` and no badge is too: it has
//!   nothing to carry.
//! - **Only a packaged agent's badge**: at least
//!   `kabi::handle::agent::FIRST_PACKAGED`, and within `u32`, as llm and the
//!   roster key them. 0 is no badge, as before ABI 1.7.
//! - **One holder per badge.** A badge is bound, for the boot, to the first
//!   line that runs with it, and never stamped for another line; the kernel
//!   runs one live process per name, so one process holds it at a time, and
//!   when it ends, the badge is free only to that line's next run.

use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::agent::FIRST_PACKAGED;

/// The most badges a boot binds; past it, a new one is refused. A roster
/// mints a new badge for each install, so it is a bound on installs a boot.
pub const MAX_BOUND: usize = 256;

/// Why the kernel refused a SPAWN's badge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// The caller does not supervise: only SPAWN gives a badge.
    NotSupervisor,
    /// The line's plan does not say `agent=pkg`.
    NotPackagedLine,
    /// The line says `agent=pkg` and the SPAWN gave no badge.
    NoBadge,
    /// Below `FIRST_PACKAGED`, or past `u32`.
    NotPackagedBadge,
    /// The badge is another line's.
    Bound(String),
    /// [`MAX_BOUND`] badges are bound already.
    Full,
}

/// The badges this boot bound, each to its line.
#[derive(Clone, Debug, Default)]
pub struct Bindings {
    bound: Vec<(u64, String)>,
}

impl Bindings {
    pub const fn new() -> Self {
        Self { bound: Vec::new() }
    }

    /// The badge the kernel stamps for a SPAWN of line `name` with `badge`
    /// (0: none) by a caller that does or does not `supervise`, on a line
    /// whose own plan says `agent=pkg` or not: `None` for no packaged badge.
    /// The kernel passes `supervises` true, as SPAWN's own gate checked
    /// SUPERVISE; it is a parameter so the host tests hold the rule.
    pub fn check(
        &self,
        name: &str,
        agent_pkg: bool,
        badge: u64,
        supervises: bool,
    ) -> Result<Option<u64>, Refused> {
        if badge == 0 {
            return match agent_pkg {
                true => Err(Refused::NoBadge),
                false => Ok(None),
            };
        }
        if !supervises {
            return Err(Refused::NotSupervisor);
        }
        if !agent_pkg {
            return Err(Refused::NotPackagedLine);
        }
        if badge < FIRST_PACKAGED || badge > u64::from(u32::MAX) {
            return Err(Refused::NotPackagedBadge);
        }
        match self.bound.iter().find(|(b, _)| *b == badge) {
            Some((_, line)) if line != name => Err(Refused::Bound(line.clone())),
            Some(_) => Ok(Some(badge)),
            None if self.bound.len() >= MAX_BOUND => Err(Refused::Full),
            None => Ok(Some(badge)),
        }
    }

    /// Line `name` now runs with `badge`, which [`Bindings::check`] passed:
    /// it is that line's for the rest of the boot. Whether it was newly
    /// bound, which [`Bindings::release`] undoes if the spawn then failed.
    pub fn bind(&mut self, badge: u64, name: &str) -> bool {
        let new = !self.bound.iter().any(|(b, _)| *b == badge);
        if new {
            self.bound.push((badge, String::from(name)));
        }
        new
    }

    /// `badge`, newly bound for a spawn that then failed, is free again: no
    /// process ever held it.
    pub fn release(&mut self, badge: u64) {
        self.bound.retain(|(b, _)| *b != badge);
    }
}
