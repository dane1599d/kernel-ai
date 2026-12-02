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
    assert_eq!(proposal.read, "ps");
    assert_eq!(
        proposal.line,
        "llm restarted 3 times in 10 minutes. See whether it is running with ps?"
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

fn seen(name: &str, restarts: &[u64]) -> Seen {
    Seen {
        name: name.to_string(),
        gave_up: false,
        stopped: false,
        restarts: restarts.to_vec(),
    }
}

#[test]
fn three_restarts_in_the_supervisors_record_make_one_proposal_however_often_it_is_read() {
    let mut watch = Watch::new();
    assert!(watch.poll(&[seen("crasher", &[])]).is_empty());
    assert!(watch.poll(&[seen("crasher", &[1_000, 1_050])]).is_empty());
    // The same two again, and a third: counted once each.
    let made = watch.poll(&[seen("crasher", &[1_000, 1_050, 1_150])]);
    assert_eq!(made.len(), 1);
    assert_eq!(
        (made[0].service.as_str(), made[0].why),
        ("crasher", Why::CrashLoop)
    );
    assert_eq!(made[0].read, "ps");
    assert!(made[0].line.ends_with("with ps?"), "{}", made[0].line);
    // The loop goes on: the cooldown holds the next.
    assert!(
        watch
            .poll(&[seen("crasher", &[1_050, 1_150, 1_350, 1_750])])
            .is_empty()
    );
}

#[test]
fn a_service_stopped_by_the_person_has_no_restart_to_count() {
    let mut watch = Watch::new();
    // A restart the person asks for is not in the record's list.
    for _ in 0..10 {
        assert!(watch.poll(&[seen("crasher", &[])]).is_empty());
    }
}

#[test]
fn the_default_backoff_is_seen_whether_it_is_read_every_half_second_or_every_ten_seconds() {
    // A service that crashes at start, restarted by the supervisor's own policy:
    // gaps of 50, 100, 200, 400, 800, 1600 ms and on. Every restart is in the
    // record's list, so no poll cadence loses one.
    for poll_ms in [500u64, 10_000] {
        let mut record = supervise::Record::new("crasher");
        let mut at = 0u64;
        let mut watch = Watch::new();
        let mut proposals = 0;
        let mut next_poll = 0u64;
        let mut now = 0u64;
        for _ in 0..12 {
            // The service ran 100 ms and crashed: a quick failure.
            now = at + 100;
            if let supervise::Decision::RestartAfterMs(wait) =
                record.on_exit(&supervise::POLICY, now, 100)
            {
                at = now + wait;
            }
            while next_poll <= now {
                proposals += poll_record(&mut watch, &record);
                next_poll += poll_ms;
            }
        }
        proposals += poll_record(&mut watch, &record);
        assert_eq!(proposals, 1, "polled every {poll_ms} ms, at {now}");
    }
}

/// The record as `service-records` carries it to `maint`, and the proposals it makes.
fn poll_record(watch: &mut Watch, record: &supervise::Record) -> usize {
    let text = supervise::health_listing(core::slice::from_ref(record));
    let health = supervise::parse_health(&text).expect("a listing");
    let seen: Vec<Seen> = health
        .into_iter()
        .map(|h| Seen {
            name: h.name,
            gave_up: h.gave_up,
            stopped: h.stopped,
            restarts: h.restarts,
        })
        .collect();
    watch.poll(&seen).len()
}

#[test]
fn a_service_the_supervisor_gave_up_on_is_proposed_once() {
    let mut watch = Watch::new();
    let mut gone = seen("crasher", &[]);
    gone.gave_up = true;
    let made = watch.poll(core::slice::from_ref(&gone));
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].why, Why::GaveUp);
    assert!(watch.poll(core::slice::from_ref(&gone)).is_empty());
    // Stopped by the person afterwards: nothing to say.
    let mut stopped = seen("notes", &[]);
    stopped.gave_up = true;
    stopped.stopped = true;
    assert!(watch.poll(&[stopped]).is_empty());
}

#[test]
fn a_proposal_that_could_not_be_posted_is_made_again_at_the_next_sighting() {
    let mut watch = Watch::new();
    assert_eq!(watch.poll(&[seen("crasher", &[10, 20, 30])]).len(), 1);
    watch.unpropose("crasher");
    assert_eq!(watch.poll(&[seen("crasher", &[10, 20, 30, 40])]).len(), 1);
}

#[test]
fn a_flood_of_services_and_bad_names_is_bounded() {
    let mut watch = Watch::new();
    let flood: Vec<Seen> = (0..200)
        .map(|n| seen(&alloc::format!("svc{n}"), &[100 + n as u64]))
        .chain([seen("BAD NAME", &[1, 2, 3])])
        .collect();
    assert!(watch.poll(&flood).is_empty());
    assert!(watch.last_restart.len() <= MAX_SERVICES);
    assert!(!watch.last_restart.contains_key("BAD NAME"));
}
