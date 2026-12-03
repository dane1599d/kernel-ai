//! `test=maint-propose` (agents X1): the `maint` agent sees a service in a crash
//! loop and proposes, and changes nothing.
//!
//! `crasher` is a supervised service that faults every 1.5 s, so the supervisor
//! restarts it again and again, under its default restart policy: a growing
//! backoff, 50, 100, 200, 400, 800 and then 1600 ms. `maint` reads the
//! supervisor's records through the shell twice a second, finds three restarts
//! in them, and posts one line for the panel: "crasher restarted 3 times in 10
//! minutes. See whether it is running with ps?". The shell gives it to `desktop`
//! under `maint`'s name. The loop goes on past the third restart, and no second
//! proposal comes: the same service is not proposed again for an hour.
//!
//! The kernel cannot read the console, so the case watches the crasher restart
//! six times, three more than the proposal needs, which is seconds more than
//! `maint`'s half-second reads and the shell's pass need; the proposal's line is
//! then on the console for the host to check. `maint` has no step that changes
//! anything, so the case also checks that it is still running; the host forbids
//! the supervisor stopping or restarting anything on request. The case's own checks
//! are on the console (`xtask/src/cases/agent.rs`).

use crate::agent_desk_tests::wait;
use crate::display::claim;
use crate::{log, process, threads};
use alloc::vec::Vec;

/// `crasher` as a supervised service that crashes every 1.5 s under the default
/// restart policy, and `maint`: its
/// routes are `llm`'s and the shell's, which carry its badge (`agent=`), so it
/// comes after the shell.
pub const APPS: &str = "crasher after_ms=1500\n\
     maint caps=call uses=llm+shell agent=maint pages=1024 stack_pages=64 burst_ms=10000";

const CASE: &str = "maint-propose";
/// Restarts after which the case looks: the third makes the proposal, and the
/// rest are time for it to come, and for a second one not to.
const RESTARTS: usize = 6;
/// Under TCG too: each restart takes a few seconds.
const LOOP_MS: u64 = 240_000;
const POLL_MS: u64 = 100;

pub fn check() -> Result<(), &'static str> {
    wait(CASE, "desktop, crasher and maint", || {
        claim::showing()
            && !process::named("crasher").is_empty()
            && !process::named("maint").is_empty()
    })?;
    log!("{CASE}: maint and the crasher are up");
    let mut seen: Vec<u64> = Vec::new();
    let mut waited = 0;
    while seen.len() <= RESTARTS {
        for (pid, _) in process::named("crasher") {
            if !seen.contains(&pid) {
                seen.push(pid);
            }
        }
        if waited >= LOOP_MS {
            return Err("maint-propose: the crasher did not keep restarting");
        }
        threads::sleep_ms(POLL_MS);
        waited += POLL_MS;
    }
    if process::named("maint").is_empty() {
        return Err("maint-propose: maint ended");
    }
    log!("{CASE}: the crasher restarted {RESTARTS} times and maint was still running");
    log!("{CASE}: one crash loop, one proposal, and nothing changed");
    Ok(())
}
