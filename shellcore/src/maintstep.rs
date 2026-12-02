//! What the `maint` agent may ask the shell (ADR 0013 section 7, row X1): to read
//! the supervisor's list of services, and to post a line for the panel (that
//! goes through [`crate::goalqueue`]'s `agent-step post`, which takes `maint`'s
//! badge too). It reads and proposes; it has no step that changes anything.

use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;

/// What any other agent is told.
pub const MAINT_ONLY: &str = "only the maint agent reads the services";

impl Shell {
    /// `agent-step services`, for `maint`'s badge only: `None` for any other
    /// step. The reply is the supervisor's own list, `ok name=pid ...` or
    /// `name=stopped` (a service between restarts is `name=0`).
    pub(crate) fn maint_step(&mut self, caller: &agentid::Caller, text: &str) -> Option<Reply> {
        if text != "services" {
            return None;
        }
        if caller.name().as_str() != "maint" {
            return Some(Reply::err(MAINT_ONLY));
        }
        Some(match self.host.services() {
            Err(why) => Reply::err(why),
            Ok(services) => {
                let mut list = String::new();
                for service in services {
                    if service.stopped {
                        list.push_str(&format!(" {}=stopped", service.name));
                    } else {
                        list.push_str(&format!(" {}={}", service.name, service.pid));
                    }
                }
                Reply::ok(format!("services{list}"))
            }
        })
    }
}
