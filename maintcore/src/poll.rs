//! The supervisor's records of the services, as `maint` reads them: each service's
//! restarts by the restart policy (with their times), and whether it gave up.
//! The policy's own count, not a pid seen to change, so a service that waits out
//! a long backoff between restarts is counted all the same, and a restart the
//! person asked for or an update made is not counted at all.

use super::{Proposal, Signal, Watch, is_service_name};
use alloc::string::String;
use alloc::vec::Vec;

/// One service as the supervisor's record shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Seen {
    pub name: String,
    /// The supervisor stopped restarting it.
    pub gave_up: bool,
    /// The person stopped it: not a failure, and not proposed about.
    pub stopped: bool,
    /// When the policy last restarted it, boot-relative ms, oldest first (the
    /// newest few: the supervisor lists no more).
    pub restarts: Vec<u64>,
}

impl Watch {
    /// Takes the supervisor's records in: the proposals they make, at most one per
    /// service. A restart time already counted is not counted again, so how
    /// often this is called does not change what it finds. At most
    /// [`super::MAX_SERVICES`] services are read.
    pub fn poll(&mut self, seen: &[Seen]) -> Vec<Proposal> {
        let mut proposals = Vec::new();
        for record in seen.iter().take(super::MAX_SERVICES) {
            if !is_service_name(&record.name) {
                continue;
            }
            let before = self.last_restart.get(&record.name).copied();
            let mut newest = before;
            for &at_ms in &record.restarts {
                if before.is_some_and(|last| at_ms <= last) {
                    continue;
                }
                newest = Some(newest.map_or(at_ms, |n| n.max(at_ms)));
                let signal = Signal::Restart {
                    service: record.name.clone(),
                    at_ms,
                };
                proposals.extend(self.observe(signal));
            }
            if let Some(newest) = newest {
                if before.is_none() && self.last_restart.len() >= super::MAX_SERVICES {
                    continue;
                }
                self.last_restart.insert(record.name.clone(), newest);
            }
            // Given up is said once, when it begins, unless a crash loop was just
            // said (the same trouble); the cooldown holds either way.
            if record.gave_up && !record.stopped {
                if self.gave_up.insert(record.name.clone()) {
                    let at_ms = newest.unwrap_or(0);
                    let signal = Signal::GaveUp {
                        service: record.name.clone(),
                        at_ms,
                    };
                    proposals.extend(self.observe(signal));
                }
            } else {
                self.gave_up.remove(&record.name);
            }
        }
        proposals
    }
}
