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
//! however it ends, and when it has been kept [`agentsched::jobs::KEPT_MS`] (10 minutes,
//! a forgotten memory's time to come back): [`slot_held`] lets them go at every
//! turn of llm's loop.

use super::Backends;
use crate::agent::{now, question};
use agentsched::Place;
use agentsched::jobs::Park;
use llmproto::chat;
use llmproto::local::Partway;
use user::println;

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
/// again from its prompt (said when it had made tokens).
pub(super) fn resume(
    backends: &mut Backends,
    ticket: u64,
    badge: u64,
    text: &str,
) -> Option<Partway> {
    let partway = backends.partways.remove(&ticket)?;
    let kept = backends.jobs.unkeep(ticket);
    let Some(Ok(local)) = &mut backends.local else {
        return None;
    };
    let request = chat::ask(question(text));
    if local.holds(&partway, &request) {
        if kept.is_some() {
            local.let_go(ticket);
        }
        return Some(partway);
    }
    if let Some(place) = kept {
        let back = local.bring_back(badge, ticket, &request);
        match back {
            Ok(_) if local.holds(&partway, &request) => {
                println!(
                    "agent: job {ticket}'s answer came back from {} at token {}",
                    words(place),
                    partway.made()
                );
                return Some(partway);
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
    }
    if partway.made() > 0 {
        println!(
            "agent: an ask that gave way at token {} started again from its prompt: its slot was taken",
            partway.made()
        );
    }
    None
}

/// Keeps job `ticket`'s answer that gave way: the script slot still holds it,
/// and a copy goes as far up the ladder as fits, making room first.
pub(super) fn keep(backends: &mut Backends, ticket: u64, badge: u64, partway: Partway) {
    backends.partways.insert(ticket, partway);
    let Some(Ok(local)) = &mut backends.local else {
        return;
    };
    let bytes = local.slot_bytes();
    let at = now().ms;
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
                let mut to = to;
                let kept = loop {
                    match local.keep(badge, ticket, to) {
                        Ok(()) => break Some(to),
                        // The pool's memory was refused: the state spills.
                        Err(why) if to == Place::Ram && local.spills() => {
                            println!(
                                "agent: job {ticket}'s answer did not fit the pool ({why:?}); it spills"
                            );
                            to = Place::Spill;
                        }
                        Err(why) => {
                            println!(
                                "agent: job {ticket}'s answer was not kept in {} ({why:?})",
                                words(to)
                            );
                            break None;
                        }
                    }
                };
                if let Some(to) = kept {
                    backends.jobs.kept(ticket, to, bytes, at);
                    println!(
                        "agent: job {ticket}'s answer is kept in {} ({bytes} bytes)",
                        words(to)
                    );
                }
                return;
            }
            Park::To(_) => return,
        }
    }
}

/// At every turn of llm's loop, before the script slot is warmed: lets go,
/// scrubbed, the states whose jobs ended or that were kept too long, and says
/// whether the slot holds an answer kept nowhere else, which warming it would
/// lose.
pub(super) fn slot_held(backends: &mut Backends) -> bool {
    for (ticket, _) in backends.jobs.let_go(now().ms) {
        backends.partways.remove(&ticket);
        if let Some(Ok(local)) = &mut backends.local
            && !local.let_go(ticket)
        {
            println!("agent: job {ticket}'s spill file could not be scrubbed");
        }
    }
    let jobs = &backends.jobs;
    backends
        .partways
        .retain(|ticket, _| jobs.job(*ticket).is_some_and(|job| job.queued.is_some()));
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
