//! Agents' answers that gave way, on ADR 0013 section 2's ladder (row F4): F3
//! carried one on only from the script slot; here it is also kept in the RAM
//! pool or the spill region when it gives way, and brought back when its job
//! runs again, if another prompt took the slot meanwhile. `agentsched::jobs`
//! says where each goes (`Jobs::park`); `local::pool` moves it.
//!
//! **Where it comes back from**, in the ADR's order: its own slot, if that still
//! holds it (the kept copy is then let go); else the pool or the spill region,
//! with `restore_slot`'s checks; else, kept nowhere or refused, it starts again
//! from its prompt. Each way the answer is the one it gets alone: greedy, and
//! restored state is bit for bit what was saved (`llmproto` `kept_tests`).
//!
//! **Forgetting really forgets.** A kept state goes, scrubbed, when its job ends
//! however it ends. An answer carries on at most [`agentsched::jobs::KEEP_MS`]
//! after it first gave way, and is let go at the next turn of llm's loop
//! ([`slot_held`]), so nothing is kept [`agentsched::jobs::KEPT_MS`] (10
//! minutes, a forgotten memory's time to come back).

use super::Backends;
use crate::agent::{now, question};
use crate::local::Local;
use agentsched::Place;
use agentsched::jobs::Park;
use llmproto::chat;
use llmproto::local::Partway;
use user::{println, sys};

/// Gives the pool what llm holds for it, and looks for the spill region. The
/// pool is the `granted` MiB the kernel's plan line gives llm beside its engine
/// (`pool_mib=`; with none, 0, and every answer that gives way spills), never
/// more: a test boot's `agent_pool_mib` (`test` here) can only lower it. So a
/// snapshot's pages are always ones llm's quota holds, and a refused one
/// (MEM_COMMIT's NoMemory, a failed `try_reserve`) spills instead: the heap is
/// never pushed past the quota, which would end llm.
pub(super) fn set_up(backends: &mut Backends, granted: u64, test: Option<u64>) {
    let mib = test.map_or(granted, |test| test.min(granted));
    let Some(Ok(local)) = &mut backends.local else {
        backends.jobs.set_pool_bytes(0);
        backends.jobs.set_spill(false);
        return;
    };
    let bytes = mib.min(infer::kvstore::MAX_POOL_BYTES >> 20) << 20;
    let spills = local.set_pool(bytes);
    // What an llm before this one left in the region is zeroed on idle turns.
    if local.unscrubbed() > 0 {
        println!(
            "agent: {} spill files a run before this one left are zeroed on idle turns",
            local.unscrubbed()
        );
    }
    backends.jobs.set_pool_bytes(bytes);
    backends.jobs.set_spill(spills);
    let region = match spills {
        true => "the spill region found",
        false => "no spill region",
    };
    println!(
        "agent: a pool of {} MiB for answers that give way; {region}",
        bytes >> 20
    );
}

/// Job `ticket`'s answer that gave way, ready to carry on in the script slot:
/// still there, or brought back from where it was kept. `None` when it starts
/// again from its prompt (said when it had made tokens), as one kept
/// [`agentsched::jobs::KEEP_MS`] does from anywhere, its slot too. Moving it
/// back is not the job's model work (`Jobs::off_model`).
pub(super) fn resume(
    backends: &mut Backends,
    ticket: u64,
    badge: u64,
    text: &str,
) -> Option<Partway> {
    let partway = backends.partways.remove(&ticket)?;
    let kept = backends.jobs.unkeep(ticket);
    let expired = backends.jobs.expired(ticket, now().ms);
    let Some(Ok(local)) = &mut backends.local else {
        return None;
    };
    let began = sys::time_ns();
    let failures = local.scrub_failures();
    let back = carry_on(local, ticket, badge, text, &partway, kept, expired);
    // A kept copy is let go, scrubbed, however it carries on: brought back
    // (the store let it go as it read it), from its slot, or not at all.
    if kept.is_some() {
        let_go(local, ticket);
    }
    said_scrubs(local, ticket, failures);
    backends.jobs.off_model(ms_since(began));
    if back {
        return Some(partway);
    }
    if expired {
        println!(
            "agent: job {ticket}'s answer was kept its 7 minutes; it starts again from its prompt"
        );
    } else if partway.made() > 0 {
        println!(
            "agent: an ask that gave way at token {} started again from its prompt: its slot was taken",
            partway.made()
        );
    }
    None
}

/// Whether `partway` is in the script slot to carry on: still there, or brought
/// back from `kept`. Never when `expired`.
fn carry_on(
    local: &mut Local,
    ticket: u64,
    badge: u64,
    text: &str,
    partway: &Partway,
    kept: Option<Place>,
    expired: bool,
) -> bool {
    if expired {
        return false;
    }
    let request = chat::ask(question(text));
    if local.holds(partway, &request) {
        return true;
    }
    let Some(place) = kept else {
        return false;
    };
    let began = sys::time_ns();
    match local.bring_back(badge, ticket, &request) {
        Ok(_) if local.holds(partway, &request) => {
            println!(
                "agent: job {ticket}'s answer came back from {} at token {} in {} ms",
                words(place),
                partway.made(),
                ms_since(began)
            );
            return true;
        }
        Ok(_) => println!(
            "agent: job {ticket}'s answer kept in {} was not there",
            words(place)
        ),
        Err(why) => println!(
            "agent: job {ticket}'s answer kept in {} was refused ({why:?})",
            words(place)
        ),
    }
    false
}

/// Keeps job `ticket`'s answer that gave way: the script slot still holds it,
/// and a copy goes as far up the ladder as fits, making room first. Its age
/// starts as it first gives way. One stopped in its prompt has nothing to carry
/// on, so no copy is made. Moving it is not the job's model work.
pub(super) fn keep(backends: &mut Backends, ticket: u64, badge: u64, partway: Partway) {
    let at = now().ms;
    backends.jobs.gave_way(ticket, at);
    let made = partway.made();
    backends.partways.insert(ticket, partway);
    let Some(Ok(local)) = &mut backends.local else {
        return;
    };
    if made == 0 {
        return;
    }
    let began = sys::time_ns();
    let bytes = local.slot_bytes();
    loop {
        match backends.jobs.park(ticket, bytes) {
            Park::Demote { ticket: other, to } => {
                let to = match local.demote(other, to) {
                    Ok(()) => to,
                    Err(why) => {
                        println!(
                            "agent: job {other}'s answer was not moved to {} ({why:?})",
                            words(to)
                        );
                        Place::Cold
                    }
                };
                // Only the pool's bytes are counted: a spill's need not be.
                backends.jobs.kept(other, to, 0, at);
                println!(
                    "agent: job {other}'s answer left the pool for {}",
                    words(to)
                );
            }
            Park::To(to @ (Place::Ram | Place::Spill)) => {
                if let Some(to) = keep_at(local, badge, ticket, to, bytes) {
                    backends.jobs.kept(ticket, to, bytes, at);
                    println!(
                        "agent: job {ticket}'s answer is kept in {} ({bytes} bytes) in {} ms",
                        words(to),
                        ms_since(began)
                    );
                }
                break;
            }
            Park::To(_) => break,
        }
    }
    backends.jobs.off_model(ms_since(began));
}

/// Keeps the script slot's state at `to`, or spills it if the pool cannot take
/// it: where it went. A snapshot under `BIG_BYTES` would come from the heap's
/// `brk`, whose refusal past the quota ends llm, so only one of its own mapping
/// (MEM_COMMIT, whose refusal is an error) goes to the pool.
fn keep_at(local: &mut Local, badge: u64, ticket: u64, to: Place, bytes: u64) -> Option<Place> {
    let small = bytes < SMALLEST_POOLED;
    let mut to = match to {
        Place::Ram if small && local.spills() => Place::Spill,
        Place::Ram if small => return None,
        to => to,
    };
    loop {
        match local.keep(badge, ticket, to) {
            Ok(()) => return Some(to),
            // The pool's memory was refused: the state spills.
            Err(why) if to == Place::Ram && local.spills() => {
                println!("agent: job {ticket}'s answer did not fit the pool ({why:?}); it spills");
                to = Place::Spill;
            }
            Err(why) => {
                println!(
                    "agent: job {ticket}'s answer was not kept in {} ({why:?})",
                    words(to)
                );
                return None;
            }
        }
    }
}

/// The smallest state the pool takes: its keys and values are then
/// `BIG_BYTES` or more (a file is its header, 4 bytes a token of at most
/// `CONTEXT_CAP`, then its keys and values), their own MEM_COMMIT mapping.
const SMALLEST_POOLED: u64 =
    kabi::heap::BIG_BYTES as u64 + 4 * kabi::model::CONTEXT_CAP as u64 + 4096;

/// Lets job `ticket`'s kept state go, scrubbed, and says so if its zeros fail.
fn let_go(local: &mut Local, ticket: u64) {
    let failures = local.scrub_failures();
    local.let_go(ticket);
    said_scrubs(local, ticket, failures);
}

/// Says each zeroing that failed since `failures`, job `ticket`'s or a named
/// file's: it stays named and is zeroed again on idle turns.
fn said_scrubs(local: &Local, ticket: u64, failures: u64) {
    let failed = local.scrub_failures().saturating_sub(failures);
    if failed > 0 {
        println!(
            "agent: job {ticket}'s spill file could not be scrubbed ({failed} failed; {} left to zero)",
            local.unscrubbed()
        );
    }
}

/// Bytes of named files zeroed on each turn of llm's loop: about 16 calls of
/// `KV_IO_BYTES`, tens of milliseconds, so the person's request is not held.
const TIDY_BYTES: u64 = 8 << 20;

fn ms_since(began: u64) -> u64 {
    sys::time_ns().saturating_sub(began) / 1_000_000
}

/// At every turn of llm's loop, before the script slot is warmed: lets go,
/// scrubbed, the states whose jobs ended or that were kept too long, and any
/// the store holds for a job no longer kept; drops the answers whose jobs no
/// longer wait or that are past 10 minutes; and says whether the slot holds an
/// answer kept nowhere else, which warming it would lose.
pub(super) fn slot_held(backends: &mut Backends) -> bool {
    let at = now().ms;
    let gone = backends.jobs.let_go(at);
    if let Some(Ok(local)) = &mut backends.local {
        for (ticket, _) in &gone {
            let_go(local, *ticket);
        }
        for ticket in local.kept_states() {
            if backends.jobs.kept_at(ticket).is_none() {
                let_go(local, ticket);
            }
        }
        let failures = local.scrub_failures();
        local.tidy(TIDY_BYTES);
        if local.scrub_failures() > failures {
            println!(
                "agent: a spill file named in the table could not be scrubbed; it is tried again"
            );
        }
    }
    let jobs = &backends.jobs;
    backends.partways.retain(|ticket, _| {
        let expired = jobs.expired(*ticket, at);
        if expired && jobs.waits(*ticket) {
            println!(
                "agent: job {ticket}'s answer was kept its 7 minutes; it starts again from its prompt"
            );
        }
        jobs.waits(*ticket) && !expired
    });
    backends
        .partways
        .keys()
        .any(|ticket| jobs.kept_at(*ticket).is_none())
}

fn words(place: Place) -> &'static str {
    match place {
        Place::Ram => "the pool",
        Place::Spill => "the spill region",
        Place::Slot => "its slot",
        Place::Cold => "nowhere",
    }
}
