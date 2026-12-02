//! Restarts as the supervisor's `services` listing shows them: a service whose
//! pid is not the one the last listing gave was restarted since. The listing is
//! the only thing read; a service a person stopped (no pid) and started again
//! is not a restart.

use super::{Proposal, Signal, Watch, is_service_name};
use alloc::string::String;
use alloc::vec::Vec;

/// One service in a listing: its pid, or `None` while it is stopped or not yet
/// started.
pub type Listed = (String, Option<u64>);

impl Watch {
    /// Takes one listing in at `at_ms`: the proposals it makes, at most one per
    /// service. The first listing only records the pids. A pid is kept for the
    /// services the listing names, at most [`super::MAX_SERVICES`].
    pub fn poll(&mut self, listing: &[Listed], at_ms: u64) -> Vec<Proposal> {
        let mut proposals = Vec::new();
        let mut now = alloc::collections::BTreeMap::new();
        for (name, pid) in listing {
            let Some(pid) = pid.filter(|pid| *pid != 0) else {
                continue;
            };
            if !is_service_name(name) || now.len() >= super::MAX_SERVICES {
                continue;
            }
            let restarted = self.pids.get(name).is_some_and(|before| *before != pid);
            if restarted {
                let signal = Signal::Restart {
                    service: name.clone(),
                    at_ms,
                };
                proposals.extend(self.observe(signal));
            }
            now.insert(name.clone(), pid);
        }
        self.pids = now;
        proposals
    }
}
