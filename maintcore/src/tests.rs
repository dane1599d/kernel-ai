//! The `maint` agent's rules: a crash loop proposes once, a cooldown holds it,
//! a fault proposes, bad names and floods are bounded, and nothing is an action.

use super::*;
use alloc::string::ToString;
use alloc::vec::Vec;

const MIN: u64 = 60_000;

fn restart(service: &str, at_ms: u64) -> Signal {
    Signal::Restart {
        service: service.to_string(),
        at_ms,
    }
}

#[test]
fn three_restarts_in_ten_minutes_propose_a_look_once() {
    let mut watch = Watch::new();
    assert_eq!(watch.observe(restart("llm", 0)), None);
    assert_eq!(watch.observe(restart("llm", 2 * MIN)), None);
    let proposal = watch
        .observe(restart("llm", 4 * MIN))
        .expect("a crash loop");
    assert_eq!(proposal.why, Why::CrashLoop);
    assert_eq!(proposal.read, ":fault llm");
    assert_eq!(
        proposal.line,
        "llm restarted 3 times in 10 minutes. Look at why with :fault llm?"
    );
    // The loop goes on, and the cooldown holds the next proposal back for an hour.
    for at in 5..60 {
        assert_eq!(watch.observe(restart("llm", at * MIN)), None, "{at}");
    }
    assert!(watch.observe(restart("llm", 65 * MIN)).is_some());
}

#[test]
fn restarts_spread_out_are_no_loop() {
    let mut watch = Watch::new();
    for at in 0..20 {
        assert_eq!(watch.observe(restart("fs", at * 6 * MIN)), None, "{at}");
    }
}

#[test]
fn a_fault_proposes_once_per_cooldown_and_services_are_apart() {
    let mut watch = Watch::new();
    let fault = |service: &str, at_ms| Signal::Fault {
        service: service.to_string(),
        at_ms,
    };
    let p = watch.observe(fault("desktop", 0)).unwrap();
    assert_eq!(p.why, Why::Fault);
    assert_eq!(watch.observe(fault("desktop", MIN)), None);
    assert!(watch.observe(fault("shell", MIN)).is_some());
}

#[test]
fn a_name_out_of_shape_is_not_watched() {
    let mut watch = Watch::new();
    let long = "x".repeat(MAX_NAME + 1);
    for bad in [
        "",
        "LLM",
        "llm service",
        "llm\n:fault shell",
        "llm;rm",
        long.as_str(),
    ] {
        for at in 0..5 {
            assert_eq!(watch.observe(restart(bad, at)), None, "{bad:?}");
        }
    }
    assert_eq!(watch.watched(), 0);
}

#[test]
fn a_clock_that_goes_back_never_widens_the_window() {
    let mut watch = Watch::new();
    assert_eq!(watch.observe(restart("cc", 30 * MIN)), None);
    // An earlier time counts as the last one seen, so these are three in a row.
    assert_eq!(watch.observe(restart("cc", 0)), None);
    assert!(watch.observe(restart("cc", 1)).is_some());
}

#[test]
fn what_is_kept_is_bounded() {
    let mut watch = Watch::new();
    let names: Vec<String> = (0..MAX_SERVICES + 10)
        .map(|n| alloc::format!("svc-{n}"))
        .collect();
    for name in &names {
        watch.observe(restart(name, 0));
    }
    assert_eq!(watch.watched(), MAX_SERVICES);
    // A loop in one service keeps at most LOOP_RESTARTS times.
    for at in 0..1_000 {
        watch.observe(restart("svc-0", at));
    }
    assert!(watch.restarts["svc-0"].len() <= LOOP_RESTARTS);
}

fn listed(name: &str, pid: u64) -> (String, Option<u64>) {
    (name.to_string(), (pid != 0).then_some(pid))
}

#[test]
fn a_new_pid_in_the_listing_is_a_restart_and_three_make_a_loop() {
    let mut watch = Watch::new();
    // The first listing only records.
    assert!(
        watch
            .poll(&[listed("crasher", 7), listed("shell", 3)], 0)
            .is_empty()
    );
    assert!(
        watch
            .poll(&[listed("crasher", 7), listed("shell", 3)], 1_000)
            .is_empty()
    );
    assert!(
        watch
            .poll(&[listed("crasher", 8), listed("shell", 3)], 2_000)
            .is_empty()
    );
    assert!(
        watch
            .poll(&[listed("crasher", 9), listed("shell", 3)], 3_000)
            .is_empty()
    );
    let made = watch.poll(&[listed("crasher", 10), listed("shell", 3)], 4_000);
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].service, "crasher");
    assert_eq!(made[0].why, Why::CrashLoop);
    // The loop goes on: one proposal, then the cooldown.
    assert!(watch.poll(&[listed("crasher", 11)], 5_000).is_empty());
}

#[test]
fn a_stop_and_a_start_the_person_made_is_no_restart() {
    let mut watch = Watch::new();
    watch.poll(&[listed("crasher", 7)], 0);
    for (n, at) in [
        (0, 1_000),
        (20, 2_000),
        (0, 3_000),
        (21, 4_000),
        (0, 5_000),
        (22, 6_000),
    ] {
        assert!(watch.poll(&[listed("crasher", n)], at).is_empty(), "{at}");
    }
}

#[test]
fn a_listing_of_bad_names_and_floods_is_bounded() {
    let mut watch = Watch::new();
    let flood: Vec<_> = (0..200)
        .map(|n| listed(&alloc::format!("svc{n}"), 100 + n as u64))
        .chain([listed("BAD NAME", 1)])
        .collect();
    assert!(watch.poll(&flood, 0).is_empty());
    assert!(watch.pids.len() <= MAX_SERVICES);
    assert!(!watch.pids.contains_key("BAD NAME"));
}
