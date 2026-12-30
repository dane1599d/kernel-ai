//! The per-call transaction and checkpoint undo (ADR 0003 section 4), and S03-1's
//! measure: over 1,000 calls with 10% injected candidate faults, no effect is
//! performed twice or by the version whose reply was not sent, and every own write
//! that commits is the checkpoint's version's.

extern crate std;

use super::fake::{Bug, INJECT, Spec};
use super::{call, host_with, kernel, ledger};
use crate::state::split;
use crate::undo::first_id;
use crate::{Instance, Reason};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::sync::atomic::Ordering;
use std::collections::BTreeSet;
use std::sync::{Mutex, MutexGuard};

/// Every test here runs alone: [`INJECT`] is global, and versions `a` and `b`
/// trap on `kadd` while any test has it set, so a test that never sets it would
/// still see another's (a CI flake of `the_storage_survives...`).
static INJECTING: Mutex<()> = Mutex::new(());

fn alone() -> MutexGuard<'static, ()> {
    INJECTING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

const A: Spec = Spec {
    bug: Bug::Injected,
    ..Spec::new("a", 1)
};
const B: Spec = Spec {
    bug: Bug::Injected,
    ..Spec::new("b", 1)
};

fn stored(kernel: &crate::local::Kernel, key: &str) -> Option<String> {
    let (_, storage) = split(&ledger(kernel).checkpoint).unwrap();
    storage
        .get(key)
        .map(|value| String::from_utf8(value.clone()).unwrap())
}

/// A reply's result, effect lines and undo entry.
fn parts(reply: &str) -> (String, Vec<String>, Option<u64>) {
    let mut lines = reply.lines();
    assert_eq!(lines.next(), Some("kai-reply 1"), "{reply}");
    let result = lines.next().unwrap().to_string();
    let (mut effects, mut undo) = (Vec::new(), None);
    for line in lines {
        if let Some(effect) = line.strip_prefix("effect ") {
            effects.push(effect.to_string());
        } else if let Some(id) = line.strip_prefix("undo ") {
            undo = Some(id.parse().unwrap());
        } else {
            panic!("unexpected line {line:?} in {reply:?}");
        }
    }
    (result, effects, undo)
}

#[test]
fn a_call_commits_its_writes_with_the_checkpoint_and_sends_its_effects() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    let (result, effects, undo) = parts(&call(&mut host, "kadd"));
    assert_eq!(result, "result \"a 1\"");
    assert_eq!(effects, ["1 notify(\"a 1\")"]);
    assert_eq!(undo, Some(first_id(0)));
    assert_eq!(stored(&kernel, "count").as_deref(), Some("1"));
    // The next call reads what the last one wrote, and its first ticket follows.
    assert!(call(&mut host, "kget").starts_with("kai-reply 1\nresult \"1 by a seed "));
    let (_, effects, _) = parts(&call(&mut host, "kadd"));
    assert_eq!(effects, ["2 notify(\"a 2\")"]);
    // A call that queues too many effects is the version's fault: nothing commits.
    let checkpoints = ledger(&kernel).counters.checkpoints;
    let spam = call(&mut host, "kspam");
    assert!(
        spam.starts_with("err counter failed: abi: it queued 9 effects"),
        "{spam}"
    );
    assert_eq!(ledger(&kernel).counters.checkpoints, checkpoints);
    assert_eq!(stored(&kernel, "count").as_deref(), Some("2"));
}

#[test]
fn the_storage_survives_a_restart_with_the_checkpoint() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    call(&mut host, "kadd");
    drop(host);
    let mut host = host_with(&kernel, 11, "version=a probation_calls=3 probation_ms=0");
    assert!(call(&mut host, "kget").starts_with("kai-reply 1\nresult \"2 by a seed "));
    assert_eq!(ledger(&kernel).counters.restores, 2);
}

#[test]
fn undo_restores_the_state_before_a_call_unless_it_changed_since() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    let (_, _, first) = parts(&call(&mut host, "kadd"));
    let (_, _, second) = parts(&call(&mut host, "kadd"));
    let (first, second) = (first.unwrap(), second.unwrap());
    // The state moved on since the first call: undoing it asks first.
    assert_eq!(
        call(&mut host, &std::format!("kai-undo 1\nid {first}\n")),
        std::format!("kai-reply 1\nchanged {first}\n")
    );
    let undone = call(&mut host, &std::format!("kai-undo 1\nid {second}\n"));
    assert_eq!(
        undone,
        std::format!("kai-reply 1\nundone {second}\nundo {}\n", second + 1)
    );
    assert_eq!(stored(&kernel, "count").as_deref(), Some("1"));
    assert!(call(&mut host, "get").starts_with("ok 1 "));
    // Undoing the undo redoes.
    call(&mut host, &std::format!("kai-undo 1\nid {}\n", second + 1));
    assert_eq!(stored(&kernel, "count").as_deref(), Some("2"));
    // With force, a changed state is undone anyway.
    let forced = call(&mut host, &std::format!("kai-undo 1\nid {first}\nforce\n"));
    assert!(forced.starts_with(&std::format!("kai-reply 1\nundone {first}\n")));
    assert_eq!(stored(&kernel, "count"), None);
    assert!(call(&mut host, "get").starts_with("ok 0 "));
    assert!(call(&mut host, "kai-undo 1\nid 99\n").starts_with("kai-reply 1\nrefused no undo 99"));
    assert!(call(&mut host, "kai-undo 1\nid\n").starts_with("kai-reply 1\nrefused "));
}

#[test]
fn a_committed_swap_clears_the_undo_history() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=1 probation_ms=0");
    let first = parts(&call(&mut host, "kadd")).2.unwrap();
    let undo = std::format!("kai-undo 1\nid {first}\n");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    // Probation: an undo waits.
    assert!(call(&mut host, &undo).contains("refused an undo waits"));
    call(&mut host, "kadd");
    assert_eq!(ledger(&kernel).active(), Some("b"));
    let gone = call(&mut host, &undo);
    assert!(
        gone.contains(&std::format!("refused no undo {first}: only the last")),
        "{gone}"
    );
}

#[test]
fn on_probation_the_standby_writes_and_the_replying_version_performs() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let (result, effects, _) = parts(&call(&mut host, "kadd"));
    assert_eq!(result, "result \"b 2\"");
    assert_eq!(effects, ["2 notify(\"b 2\")"]);
    assert_eq!(stored(&kernel, "by").as_deref(), Some("a"));
    INJECT.store(true, Ordering::SeqCst);
    let reply = call(&mut host, "kadd");
    INJECT.store(false, Ordering::SeqCst);
    let (result, effects, _) = parts(&reply);
    assert_eq!(result, "result \"a 3\"");
    assert_eq!(effects, ["3 notify(\"a 3\")"]);
    assert_eq!(ledger(&kernel).is_bad("b"), Some(Reason::Trap));
}

#[test]
fn s03_1_effects_are_performed_once_by_the_replying_version_over_1000_calls() {
    let _guard = alone();
    const CALLS: u64 = 1000;
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    let mut tickets = BTreeSet::new();
    let (mut injected, mut twice, mut wrong_version, mut wrong_writer, mut swaps) = (0, 0, 0, 0, 0);
    for n in 0..CALLS {
        let before = ledger(&kernel);
        let standby = before.active().unwrap().to_string();
        let candidate = match before.candidate() {
            Some(candidate) => candidate.to_string(),
            None => {
                let other = if standby == "a" { "b" } else { "a" };
                let reply = call(&mut host, &std::format!("ctl swap {other} force"));
                assert!(reply.starts_with("ok probation"), "{reply}");
                swaps += 1;
                other.to_string()
            }
        };
        let inject = n % 10 == 0;
        injected += u64::from(inject);
        INJECT.store(inject, Ordering::SeqCst);
        let reply = call(&mut host, "kadd");
        INJECT.store(false, Ordering::SeqCst);
        let (result, effects, _) = parts(&reply);
        let replied = if inject { &standby } else { &candidate };
        if !result.starts_with(&std::format!("result \"{replied} ")) {
            wrong_version += 1;
        }
        for effect in &effects {
            let (ticket, what) = effect.split_once(' ').unwrap();
            if !tickets.insert(ticket.parse::<u64>().unwrap()) {
                twice += 1;
            }
            if !what.starts_with(&std::format!("notify(\"{replied} ")) {
                wrong_version += 1;
            }
        }
        if effects.len() != 1 {
            twice += 1;
        }
        // The writes that committed are the standby's, the checkpoint's version.
        if stored(&kernel, "by").as_deref() != Some(standby.as_str()) {
            wrong_writer += 1;
        }
    }
    let ledger = ledger(&kernel);
    std::println!(
        "S03-1 effects: {CALLS} calls, {swaps} swaps, {injected} injected candidate faults \
         ({} trap rollbacks): {twice} effects performed twice or missing, {wrong_version} from \
         the version whose reply was not sent, {wrong_writer} own writes not from the \
         checkpoint's version",
        ledger.counters.by_reason[Reason::Trap as usize]
    );
    assert_eq!(injected, CALLS / 10);
    assert_eq!(ledger.counters.by_reason[Reason::Trap as usize], injected);
    assert_eq!((twice, wrong_version, wrong_writer), (0, 0, 0));
    assert_eq!(tickets.len() as u64, CALLS);
    assert_eq!(tickets.last().copied(), Some(CALLS));
    assert_eq!(stored(&kernel, "count"), Some(CALLS.to_string()));
}

/// What `serve_with` made of a call that is not a request, as text.
fn ui_call(host: &mut super::TestHost, request: &[u8]) -> Option<(String, String)> {
    host.serve_with(|instance| instance.handle(request))
        .unwrap()
        .map(|(reply, performed)| (String::from_utf8(reply).unwrap(), performed.effect_lines()))
}

#[test]
fn a_call_that_is_not_a_request_commits_like_one_but_leaves_no_undo_entry() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    let checkpoints = ledger(&kernel).counters.checkpoints;
    let (_, lines) = ui_call(&mut host, b"kadd").unwrap();
    assert_eq!(lines, "effect 1 notify(\"a 1\")\n");
    assert_eq!(stored(&kernel, "count").as_deref(), Some("1"));
    assert_eq!(ledger(&kernel).counters.checkpoints, checkpoints + 1);
    // The ticket runs on into the next call, and the first undo entry is that
    // call's: the window's edit took none.
    let (_, effects, undo) = parts(&call(&mut host, "kadd"));
    assert_eq!(effects, ["2 notify(\"a 2\")"]);
    assert_eq!(undo, Some(first_id(0)));
    let (_, lines) = ui_call(&mut host, b"kadd").unwrap();
    assert_eq!(lines, "effect 3 notify(\"a 3\")\n");
    // And the call after sees what the window's call wrote.
    assert!(call(&mut host, "kget").starts_with("kai-reply 1\nresult \"3 by a seed "));
}

#[test]
fn a_call_that_changes_nothing_sends_no_checkpoint() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    let checkpoints = ledger(&kernel).counters.checkpoints;
    let (reply, lines) = ui_call(&mut host, b"get").unwrap();
    assert_eq!(reply, "ok 0 schema 1");
    assert_eq!(lines, "");
    assert_eq!(ledger(&kernel).counters.checkpoints, checkpoints);
}

#[test]
fn a_faulting_or_overspending_call_keeps_nothing_and_the_version_reloads() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    ui_call(&mut host, b"kadd").unwrap();
    let checkpoints = ledger(&kernel).counters.checkpoints;
    assert_eq!(ui_call(&mut host, b"poison"), None);
    assert_eq!(ui_call(&mut host, b"kspam"), None);
    assert_eq!(ledger(&kernel).counters.checkpoints, checkpoints);
    assert_eq!(stored(&kernel, "count").as_deref(), Some("1"));
    // The version is back from its checkpoint and serves again.
    assert!(call(&mut host, "get").starts_with("ok 1 "));
    // Both were reported as faults, and each reloaded the version in place.
    let ledger = ledger(&kernel);
    assert_eq!((ledger.counters.faults, ledger.counters.restarts), (2, 2));
}

/// Faults on calls that are not requests count toward the restarts as a
/// request's do: the fourth within a minute is an `Exit`, which comphost's
/// `serve_shown` ends on, since the host is left between modes.
#[test]
fn a_call_that_is_not_a_request_faulting_four_times_in_a_minute_ends_the_host() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    for _ in 0..3 {
        assert_eq!(ui_call(&mut host, b"poison"), None);
    }
    let exit = host
        .serve_with(|instance| instance.handle(b"poison"))
        .unwrap_err();
    assert_eq!(exit.code, crate::host::EXIT_RESTARTS);
}

#[test]
fn during_probation_a_read_on_the_candidate_commits_nothing() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let checkpoints = ledger(&kernel).counters.checkpoints;
    let (reply, lines) = ui_call(&mut host, b"get").unwrap();
    assert!(reply.starts_with("ok 1 schema 1"), "{reply}");
    assert_eq!(lines, "");
    assert_eq!(ledger(&kernel).counters.checkpoints, checkpoints);
}

/// Audit item 23: a candidate that faults on a call that is not a request
/// (window input, an event) during probation is rolled back and reported,
/// never left running to be committed by the idle rule.
#[test]
fn during_probation_a_candidates_fault_on_window_input_rolls_it_back() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let rollbacks = ledger(&kernel).counters.rollbacks;
    assert_eq!(ui_call(&mut host, b"poison"), None);
    assert_eq!(
        ledger(&kernel).counters.rollbacks,
        rollbacks + 1,
        "reported"
    );
    // Probation is over: a serves again, and b is recorded as a version that
    // failed, so swapping to it again is refused without force.
    assert!(call(&mut host, "get").starts_with("ok 1 "));
    assert!(!call(&mut host, "ctl swap b").starts_with("ok probation b"));
    assert_eq!(ledger(&kernel).counters.refused_bad, 1);
}

/// #1175's review: during probation, window input is one call on the
/// candidate like any other: its writes are kept (with the standby's
/// checkpoint), its effects go out, and it stays on probation.
#[test]
fn during_probation_window_input_is_kept_and_its_effects_go_out() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let rollbacks = ledger(&kernel).counters.rollbacks;
    let (reply, lines) = ui_call(&mut host, b"kadd").expect("served");
    assert!(reply.contains("result \"b 2\""), "{reply}");
    assert_eq!(lines, "effect 2 notify(\"b 2\")\n", "its effect goes out");
    assert_eq!(
        stored(&kernel, "count").as_deref(),
        Some("2"),
        "its write is kept"
    );
    assert_eq!(stored(&kernel, "by").as_deref(), Some("b"));
    assert_eq!(
        ledger(&kernel).counters.rollbacks,
        rollbacks,
        "not rolled back"
    );
    assert!(call(&mut host, "ctl status").contains("probation"));
}

/// Tickets run on across window input and requests during probation, so no
/// two calls share one (a reply is never taken for another call's).
#[test]
fn during_probation_tickets_rise_across_window_input_and_requests() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=9 probation_ms=0");
    let (_, first, _) = parts(&call(&mut host, "kadd"));
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let (_, one) = ui_call(&mut host, b"kadd").unwrap();
    let (_, two) = ui_call(&mut host, b"kadd").unwrap();
    let (_, three, _) = parts(&call(&mut host, "kadd"));
    let ticket = |line: &str| -> u64 {
        line.trim_start_matches("effect ")
            .split(' ')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    };
    let tickets = [
        ticket(&first[0]),
        ticket(one.trim()),
        ticket(two.trim()),
        ticket(&three[0]),
    ];
    assert!(tickets.windows(2).all(|w| w[0] < w[1]), "{tickets:?}");
}

/// A candidate whose window input queues too many effects is out of bounds:
/// it is rolled back, and nothing that call did is kept.
#[test]
fn during_probation_an_overspending_window_call_rolls_the_candidate_back() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let rollbacks = ledger(&kernel).counters.rollbacks;
    assert_eq!(ui_call(&mut host, b"kspam"), None);
    assert_eq!(ledger(&kernel).counters.rollbacks, rollbacks + 1);
    assert_eq!(
        stored(&kernel, "count").as_deref(),
        Some("1"),
        "nothing kept"
    );
}

/// After a rollback the standby serves from storage that holds what the
/// person did in the candidate's window.
#[test]
fn after_a_rollback_the_standby_sees_the_candidates_window_writes() {
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    ui_call(&mut host, b"kadd").expect("kept");
    assert_eq!(ui_call(&mut host, b"poison"), None, "rolled back");
    // a serves again, and reads the count b's window call wrote.
    assert!(
        call(&mut host, "kget").starts_with("kai-reply 1\nresult \"2 by b "),
        "{}",
        call(&mut host, "kget")
    );
}

/// #1175's follow-up: a fault in the standby's own export while it commits
/// a window call's writes is the standby's: it is reloaded and probation
/// goes on, the candidate not blamed, and nothing of that call is kept.
#[test]
fn during_probation_a_standby_export_fault_reloads_the_standby_and_keeps_probation() {
    use super::fake::INJECT_EXPORT;
    use core::sync::atomic::Ordering;
    let _guard = alone();
    let kernel = kernel(&[A, B]);
    let mut host = host_with(&kernel, 10, "version=a probation_calls=3 probation_ms=0");
    call(&mut host, "kadd");
    assert!(call(&mut host, "ctl swap b").starts_with("ok probation b"));
    let rollbacks = ledger(&kernel).counters.rollbacks;
    INJECT_EXPORT.store(true, Ordering::SeqCst);
    let served = ui_call(&mut host, b"kadd");
    INJECT_EXPORT.store(false, Ordering::SeqCst);
    assert_eq!(served, None);
    assert_eq!(
        ledger(&kernel).counters.rollbacks,
        rollbacks,
        "b is not blamed"
    );
    assert_eq!(
        stored(&kernel, "count").as_deref(),
        Some("1"),
        "nothing kept"
    );
    assert!(call(&mut host, "ctl status").contains("probation"));
}

/// H8-16: ids restart with each host process, so an id kept from before a
/// restart named whatever change the new host gave that number, and undid it
/// without asking. Each instance numbers from its own base now: the old id is
/// refused, and the new host's own ids work as before.
#[test]
fn an_undo_id_from_before_a_restart_is_refused_and_undoes_nothing() {
    let _guard = alone();
    let kernel = kernel(&[A]);
    let settings = "version=a probation_calls=3 probation_ms=0";
    let mut host = host_with(&kernel, 10, settings);
    let (_, _, a1) = parts(&call(&mut host, "kadd"));
    let (_, _, a2) = parts(&call(&mut host, "kadd"));
    let (a1, a2) = (a1.unwrap(), a2.unwrap());
    drop(host);
    // The skeptic's sequence: B, then an undo of B, so the new host's latest
    // entry is that undo, whose state is the one now.
    let mut again = host_with(&kernel, 11, settings);
    let (_, _, b) = parts(&call(&mut again, "kadd"));
    let b = b.unwrap();
    assert!(b != a1 && b != a2, "{a1} {a2} {b}");
    let undone = call(&mut again, &std::format!("kai-undo 1\nid {b}\n"));
    let redo: u64 = undone
        .rsplit("undo ")
        .next()
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(redo != a1 && redo != a2, "{a1} {a2} {redo}");
    assert_eq!(stored(&kernel, "count").as_deref(), Some("2"));
    // Each old id is refused as from before the restart, with or without
    // force, and the state stays as it is.
    for old in [a1, a2] {
        for force in ["", "force\n"] {
            let reply = call(&mut again, &std::format!("kai-undo 1\nid {old}\n{force}"));
            assert_eq!(
                reply,
                std::format!("kai-reply 1\nrefused no undo {old}: {}\n", crate::RESTARTED)
            );
        }
    }
    assert_eq!(stored(&kernel, "count").as_deref(), Some("2"));
    // The new host's own id still undoes: the undo of B, redoing it.
    let redone = call(&mut again, &std::format!("kai-undo 1\nid {redo}\n"));
    assert!(
        redone.starts_with(&std::format!("kai-reply 1\nundone {redo}\n")),
        "{redone}"
    );
    assert_eq!(stored(&kernel, "count").as_deref(), Some("3"));
}
