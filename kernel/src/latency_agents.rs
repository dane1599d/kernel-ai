//! S13-1's foreground half (ADR 0013, "Spikes that settle it"; row F4 of
//! `docs/plans/agents-os.md`): `test=latency latency.agents=N` keeps N background
//! agents decoding while the harness types S02-2's requests, so the person's
//! typing-to-done can be read against S02-2's alone. The case acts as the
//! built-in agents `goals` and `maint`, calling llm with each one's badge as its
//! route would carry, and keeps one `ask` of each in llm the whole time: a new
//! one starts as soon as the last is taken. llm runs them in its idle turns and
//! the person's request preempts them at a quantum's end (F3), and with F4 an
//! answer that gave way is kept in the pool or spilled and comes back.
//!
//! With `latency.agent_max=N` each ask is `max=N`, so answers finish within a
//! typed run, and the case logs the tokens llm ran for the answers taken per
//! second the person was not waiting (agents' progress, which "answers" alone
//! cannot show with answers longer than the run).
//!
//! Nothing here passes or fails on the numbers: they are read against S02-2's,
//! within 10% (S13-1's bar), from the run's summary.

use crate::ipc::{self, Extra};
use crate::{hpet, log, threads};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use kabi::handle::agent::{GOALS, MAINT};

/// Each agent's badge, and the question it keeps asking: long free answers, so
/// each stays under way.
const AGENTS: [(u64, &str); kabi::model::LATENCY_MAX_AGENTS] = [
    (GOALS, "explain how an operating system schedules threads"),
    (MAINT, "explain how a disk cache keeps data safe"),
];
const CALL_MS: u64 = 10_000;
/// How often an agent asks whether its answer is in.
const TAKE_POLL_MS: u64 = 250;

static STOP: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicU64 = AtomicU64::new(0);
static ANSWERED: AtomicU64 = AtomicU64::new(0);
/// The tokens llm ran for the answers taken (`agent-take`'s `used N`).
static TOKENS: AtomicU64 = AtomicU64::new(0);
/// When the agents started, by [`hpet::nanos`].
static SINCE: AtomicU64 = AtomicU64::new(0);
/// Each ask's `max=`, 0 for none.
static MAX: AtomicU64 = AtomicU64::new(0);

/// `text` to llm on agent `i`'s route.
fn call(i: usize, text: &str) -> Option<alloc::string::String> {
    let deadline = hpet::nanos() + CALL_MS * 1_000_000;
    let extra = Extra {
        badge: AGENTS[i].0,
        ..Extra::default()
    };
    let (reply, ..) =
        ipc::call_with("llm", text.as_bytes(), i as u64, deadline, || false, extra).ok()?;
    Some(alloc::string::String::from_utf8_lossy(&reply).into_owned())
}

/// Agent `i`: asks, waits for the answer, asks again, until [`stop`].
fn run(i: usize) {
    let start = match MAX.load(Ordering::Relaxed) {
        0 => alloc::format!("agent-start ask {}", AGENTS[i].1),
        max => alloc::format!("agent-start ask max={max} {}", AGENTS[i].1),
    };
    while !STOP.load(Ordering::Relaxed) {
        let Some(ticket) =
            call(i, &start).and_then(|r| r.strip_prefix("ok ").map(alloc::string::String::from))
        else {
            threads::sleep_ms(1_000);
            continue;
        };
        STARTED.fetch_add(1, Ordering::Relaxed);
        let take = alloc::format!("agent-take {ticket}");
        loop {
            if STOP.load(Ordering::Relaxed) {
                let _ = call(i, &alloc::format!("agent-stop {ticket}"));
                return;
            }
            match call(i, &take).as_deref() {
                Some("pending") | None => threads::sleep_ms(TAKE_POLL_MS),
                Some(answer) => {
                    ANSWERED.fetch_add(1, Ordering::Relaxed);
                    TOKENS.fetch_add(used(answer), Ordering::Relaxed);
                    break;
                }
            }
        }
    }
}

/// The tokens an `agent-take` answer says llm ran for it: `used N` before
/// the answer, none when it says nothing.
fn used(answer: &str) -> u64 {
    answer
        .strip_prefix("used ")
        .and_then(|rest| rest.split(' ').next()?.parse().ok())
        .unwrap_or(0)
}

/// Starts `n` agents, each ask `max=` tokens at most if named, and waits until
/// each has a job in llm.
pub fn start(n: usize, max: Option<u32>) -> Result<(), &'static str> {
    MAX.store(max.map_or(0, u64::from), Ordering::Relaxed);
    SINCE.store(hpet::nanos(), Ordering::Relaxed);
    for i in 0..n.min(AGENTS.len()) {
        threads::spawn("latency-agent", run, i).map_err(|_| "latency: cannot start an agent")?;
    }
    let deadline = hpet::nanos() + CALL_MS * 3 * 1_000_000;
    while STARTED.load(Ordering::Relaxed) < n as u64 {
        if hpet::nanos() >= deadline {
            return Err("latency: the agents' jobs did not start");
        }
        threads::sleep_ms(50);
    }
    log!("latency: {n} agents decoding while the requests are typed");
    Ok(())
}

/// Stops the agents, each dropping its job, and logs what they got: the
/// person waited `busy_us` of the time since they started, for their requests.
pub fn stop(n: usize, busy_us: u64) {
    if n == 0 {
        return;
    }
    STOP.store(true, Ordering::Relaxed);
    log!(
        "latency: the agents started {} asks and got {} answers",
        STARTED.load(Ordering::Relaxed),
        ANSWERED.load(Ordering::Relaxed)
    );
    let ran_us = hpet::nanos().saturating_sub(SINCE.load(Ordering::Relaxed)) / 1000;
    let idle_ms = ran_us.saturating_sub(busy_us) / 1000;
    let tokens = TOKENS.load(Ordering::Relaxed);
    log!(
        "latency: the answers taken ran {tokens} agent tokens in {idle_ms} ms the person was not waiting: {} tokens per idle second",
        per_second(tokens, idle_ms)
    );
}

/// `tokens` per second of `ms`, to one decimal place.
fn per_second(tokens: u64, ms: u64) -> alloc::string::String {
    let tenths = (tokens * 10_000).checked_div(ms).unwrap_or(0);
    alloc::format!("{}.{}", tenths / 10, tenths % 10)
}
