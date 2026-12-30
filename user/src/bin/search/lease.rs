//! llm's lease (S3a's `agent-start lease` and `agent-lease`) over this agent's
//! badged route: llm keys the lease on the `index` badge the kernel puts on
//! the route, never on anything this process says. Each check is timed, so the
//! lease's cost from ring 3 can be said ([`Llm::said_cost`]).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::Handle;
use searchcore::Lease;
use user::{println, sys};

/// The `index` agent's route to llm: the first of `uses=llm`.
pub const LLM: usize = 0;
/// How long one call to llm may take.
const CALL_MS: u64 = 10_000;
/// How long a lease may wait to be handed out before the text is held back
/// and the walk tries again later.
const TAKE_MS: u64 = 60_000;
/// How often a waiting lease is checked.
const WAIT_MS: u64 = 50;
/// Checks kept for the cost.
const KEPT: usize = 1024;
/// Tries of the probe's lease, a second apart, while llm comes up.
const PROBE_TRIES: u32 = 60;
/// A block of the 0.6B embedder in the guest: 32 tokens at 96 a second (S13-3).
pub const BLOCK_NS: u64 = 32 * 1_000_000_000 / 96;

pub struct Llm {
    route: Option<Handle>,
    ticket: Option<String>,
    /// How long each recent check took, in nanoseconds.
    took: Vec<u64>,
}

impl Llm {
    pub fn new() -> Self {
        Self {
            route: user::route(LLM),
            ticket: None,
            took: Vec::new(),
        }
    }

    fn call(&self, text: &str) -> Option<String> {
        let route = self.route?;
        let mut reply = alloc::vec![0u8; 512];
        let len = sys::call_route(route, text.as_bytes(), &mut reply, CALL_MS).ok()?;
        Some(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
    }

    /// `agent-lease` on the held ticket, timed: llm's word.
    fn ask(&mut self, tokens: u32) -> Option<String> {
        let ticket = self.ticket.as_ref()?;
        let text = format!("agent-lease {ticket} {tokens}");
        let began = sys::time_ns();
        let said = self.call(&text);
        if self.took.len() == KEPT {
            self.took.remove(0);
        }
        self.took.push(sys::time_ns() - began);
        said
    }

    /// The checks timed since the last call, said in one line and forgotten:
    /// the median and the most, and the median's share of a block.
    pub fn said_cost(&mut self, what: &str) {
        if self.took.is_empty() {
            return;
        }
        let mut took = core::mem::take(&mut self.took);
        took.sort_unstable();
        let median = took[took.len() / 2];
        println!(
            "search: {what}: a lease check from search takes {median} ns (median of {}, at most {} ns): {} ppm of a {} ms block",
            took.len(),
            took[took.len() - 1],
            median * 1_000_000 / BLOCK_NS,
            BLOCK_NS / 1_000_000
        );
    }
}

impl Lease for Llm {
    fn take(&mut self, tokens: u32) -> bool {
        let Some(started) = self.call(&format!("agent-start lease {tokens}")) else {
            return false;
        };
        let Some(ticket) = started.strip_prefix("ok ") else {
            println!("search: llm gave no lease: {started}");
            return false;
        };
        self.ticket = Some(String::from(ticket));
        let until = sys::time_ns() + TAKE_MS * 1_000_000;
        loop {
            match self.ask(0).as_deref() {
                Some("go") => return true,
                Some("wait") if sys::time_ns() < until => sys::sleep_ms(WAIT_MS),
                _ => {
                    self.stop();
                    return false;
                }
            }
        }
    }

    fn check(&mut self, tokens: u32) -> bool {
        self.ask(tokens).as_deref() == Some("go")
    }

    fn stop(&mut self) {
        if let Some(ticket) = self.ticket.take() {
            let _ = self.call(&format!("agent-stop {ticket}"));
        }
    }
}

/// A test boot's `test.lease_probe=<n>`: one lease of a block, `n` checks with
/// none run, timed and said, then given back. For a boot case to read the
/// lease's cost from ring 3 with no model on the disk.
pub fn probe(checks: usize) {
    let mut llm = Llm::new();
    // llm may still be coming up.
    let mut tries = 0;
    while !llm.take(32) {
        tries += 1;
        if tries == PROBE_TRIES {
            println!("search: the lease probe got no lease");
            return;
        }
        sys::sleep_ms(1_000);
    }
    llm.took.clear();
    let mut all_go = true;
    for _ in 0..checks {
        all_go &= llm.check(0);
    }
    llm.stop();
    match all_go {
        true => llm.said_cost("the lease probe"),
        false => println!("search: the lease probe's lease was taken back"),
    }
}
