//! Hostile browsing: what a flood of records or packets costs, what cannot lock a
//! real device out, that querying always goes on, and that zero caps do not panic.

mod common;
use common::*;
use kaidnssd::cache::Cache;
use kaidnssd::msg::{Message, PTR};
use kaidnssd::sd::Browser;
use kaidnssd::{Error, Limits};

/// 128 instances whose names share 59 bytes, so name compares are long.
fn planted(max_cache: usize) -> Browser {
    let lim = Limits {
        max_cache,
        ..Limits::default()
    };
    let mut b = Browser::new(&n(SVC), lim).unwrap();
    let ptrs = (0..128)
        .map(|i| {
            ptr(
                SVC,
                &format!("{}{i:03}._ipp._tcp.local", "x".repeat(59)),
                4500,
            )
        })
        .collect();
    b.handle(0, &response(ptrs, vec![])).unwrap();
    b
}

fn tiny_txts(count: usize) -> Vec<u8> {
    let recs = (0..count).map(|i| {
        let owner = format!("{}{:03}._ipp._tcp.local", "x".repeat(59), i % 128);
        txt(&owner, &[&format!("{i}")], 100 + i as u32)
    });
    response(vec![], recs.collect())
}

#[test]
fn handle_costs_a_lookup_per_record_even_with_the_cache_full_of_instances() {
    let pkt = tiny_txts(741);
    assert!(pkt.len() > 9000);
    // Room for every record: no eviction at all.
    let mut b = planted(2048);
    let (w0, c0, v0) = (b.work(), b.cache().work(), b.cache().visits());
    assert!(b.handle(10, &pkt).is_ok());
    assert_eq!(b.cache().len(), 128 + 741);
    // The sets of instances (128) once, then each record looked at once a pass.
    assert!(
        b.work() - w0 <= 128 + 3 * 741 + 8,
        "{} steps",
        b.work() - w0
    );
    // Reads: the instance set once and each instance's SRV once for the hosts, not
    // a rebuild of the set for every record (which would be 741 x 128).
    assert!(
        b.cache().visits() - v0 <= 4 * 128 + 16,
        "{} visits",
        b.cache().visits() - v0
    );
    // An insert scans the few entries under its own name: about 6 here, twice.
    assert!(
        b.cache().work() - c0 <= 128 + 741 * 2 * 7,
        "{} cache steps",
        b.cache().work() - c0
    );
    // A full cache: each record that outlives the nearest to expiry takes its place
    // by the index, with no scan of the cache (it would be 741 x 200).
    let mut b = planted(200);
    let (w0, c0, v0) = (b.work(), b.cache().work(), b.cache().visits());
    assert!(b.handle(10, &pkt).is_ok());
    assert_eq!(b.cache().len(), 200);
    assert!(b.work() - w0 <= 128 + 3 * 741 + 8);
    assert!(b.cache().visits() - v0 <= 4 * 128 + 16);
    assert!(
        b.cache().work() - c0 <= 741 * 2 * 7,
        "{} cache steps",
        b.cache().work() - c0
    );
}

#[test]
fn a_full_cache_refuses_what_cannot_outlive_it_without_a_scan() {
    let mut c = Cache::new(Limits::default());
    for i in 0..2048 {
        c.insert(0, &a(&format!("h{i}.local"), [1; 4], 4500))
            .unwrap();
    }
    let w0 = c.work();
    // A thousand records of a second each: each is refused at once.
    for i in 0..1000 {
        let r = a(&format!("flood{i}.local"), [2; 4], 1);
        assert_eq!(c.insert(10, &r), Err(Error::CacheFull));
    }
    // Each refusal is counted (one step), so a scan put back would show.
    assert!(
        (1000..=2000).contains(&(c.work() - w0)),
        "{} steps",
        c.work() - w0
    );
    // Records that outlive the nearest each take its place, again without a scan.
    for i in 0..1000 {
        let r = a(&format!("longer{i}.local"), [3; 4], 4500);
        assert_eq!(c.insert(20 + i, &r), Ok(kaidnssd::cache::Insert::Stored));
    }
    assert_eq!(c.len(), 2048);
    assert!(c.work() - w0 <= 2000, "{} steps", c.work() - w0);
}

#[test]
fn sixteen_forged_records_do_not_lock_the_real_device_out() {
    let forged_a = |n: u8| a("printer.local", [10, 0, 0, n], 4500);
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &printer_reply()).unwrap();
    // 20 forged addresses, 20 forged SRVs and 20 forged TXTs in the same second.
    let forged: Vec<_> = (1..=20)
        .flat_map(|i| {
            vec![
                forged_a(i),
                srv(INST, 1000 + i as u16, "printer.local", 4500, true),
                txt(INST, &[&format!("x={i}")], 4500),
            ]
        })
        .collect();
    let _ = b.handle(100, &response(vec![], forged));
    assert!(b.instances(100).is_empty());
    assert_eq!(b.conflicts(100), [n(INST)]);
    // The real device's next announcement replaces them all.
    b.handle(
        5000,
        &response(
            vec![],
            vec![
                srv(INST, 631, "printer.local", 120, true),
                txt(INST, &["rp=ipp/print"], 4500),
                a("printer.local", [192, 168, 1, 20], 120),
            ],
        ),
    )
    .unwrap();
    assert!(b.conflicts(5000).is_empty());
    let v = b.instances(5000);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].port, 631);
    assert_eq!(v[0].addrs.len(), 2); // the real A and the earlier real AAAA
    assert_eq!(v[0].attr("rp"), Some(Some(&b"ipp/print"[..])));
}

#[test]
fn forged_new_instances_every_second_do_not_hold_the_querying_at_one_round_a_second() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let mut rounds = 0;
    for t in (0..600_000u64).step_by(1000) {
        let name = format!("Forged{}._ipp._tcp.local", (t / 1000) % 100);
        b.handle(t, &response(vec![ptr(SVC, &name, 4500)], vec![]))
            .unwrap();
        if t >= b.next_query_at(t) {
            assert!(!b.queries(t, false).is_empty());
            rounds += 1;
        }
    }
    // The PTR question doubles to 512 s (10 rounds), and the missing ones to a
    // minute (about 6 more, then one a minute).
    assert!(rounds <= 30, "{rounds} rounds in ten minutes");
}

#[test]
fn six_srvs_with_the_longest_hosts_do_not_stop_the_querying() {
    let host = |c: char| {
        let l = |n: usize| c.to_string().repeat(n);
        format!("{}.{}.{}.{}", l(63), l(63), l(63), l(61))
    };
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let srvs = "abcdef"
        .chars()
        .map(|c| srv(INST, 631, &host(c), 120, true))
        .collect();
    let reply = response(
        vec![ptr(SVC, INST, 4500)],
        [srvs, vec![txt(INST, &[], 100)]].concat(),
    );
    assert_eq!(b.handle(0, &reply), Ok(8));
    let packets = b.queries(5, false);
    // The PTR question first, then the 12 address questions of about 260 bytes each
    // in as many packets as it takes, none over 1,400 bytes.
    assert!(packets.len() >= 2);
    let mut qs = vec![];
    for p in &packets {
        assert!(p.len() <= 1400);
        qs.extend(Message::parse(p, &Limits::default()).unwrap().questions);
    }
    assert_eq!(qs[0].qtype, PTR);
    assert_eq!(qs.len(), 1 + 12);
    assert_eq!(b.next_query_at(5), 1005);
    // A question that cannot fit alone is left out, and the rest still go.
    let mut small = Browser::new(
        &n(SVC),
        Limits {
            max_packet: 100,
            ..Limits::default()
        },
    )
    .unwrap();
    small.handle(0, &reply).unwrap();
    let packets = small.queries(0, false);
    assert!(!packets.is_empty() && small.next_query_at(0) == 1000);
}

/// Whether following `next_query_at` gives something to send every time.
fn never_spins(b: &mut Browser, mut now: u64, rounds: usize) -> u64 {
    for i in 0..rounds {
        now = b.next_query_at(now).max(now);
        assert!(
            !b.queries(now, false).is_empty(),
            "round {i}: nothing to send at {now}"
        );
    }
    now
}

#[test]
fn a_wake_up_is_never_for_nothing() {
    // One PTR of a second, and nothing else.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &response(vec![ptr(SVC, INST, 1)], vec![]))
        .unwrap();
    assert!(never_spins(&mut b, 0, 30) > 1000);
    // The only printer says goodbye and goes.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &printer_reply()).unwrap();
    let t = never_spins(&mut b, 0, 3);
    b.handle(t, &response(vec![ptr(SVC, INST, 0)], vec![]))
        .unwrap();
    assert!(never_spins(&mut b, t, 40) > t + 1000);
    assert!(b.instances(t + 5000).is_empty());
    // A record that expires with an instance still there wakes for it.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &printer_reply()).unwrap();
    assert_eq!(b.queries(0, false).len(), 1);
    for t in [1000, 3000, 7000, 15_000, 31_000, 63_000] {
        b.queries(t, false);
    }
    assert_eq!(b.next_query_at(63_000), 120_000); // the SRV and addresses
    assert!(never_spins(&mut b, 63_000, 30) > 120_000);
}

/// A browser with 128 instances all on one host, every record held, and asked once.
fn complete_cache() -> Browser {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let name = |i: usize| format!("{}{i:03}._ipp._tcp.local", "x".repeat(59));
    let mut recs = vec![a("host.local", [10, 0, 0, 1], 4500)];
    for i in 0..128 {
        recs.push(srv(&name(i), 631, "host.local", 4500, true));
        recs.push(txt(&name(i), &["a=b"], 4500));
    }
    b.handle(
        0,
        &response((0..128).map(|i| ptr(SVC, &name(i), 4500)).collect(), recs),
    )
    .unwrap();
    assert!(!b.queries(0, false).is_empty() && b.pending(0).is_empty());
    b
}

#[test]
fn a_packet_into_a_complete_cache_costs_what_it_holds_and_not_a_scan_of_the_instances() {
    let mut b = complete_cache();
    let (w0, c0, v0) = (b.work(), b.cache().work(), b.cache().visits());
    b.handle(
        10,
        &response(vec![], vec![a("host.local", [10, 0, 0, 2], 4500)]),
    )
    .unwrap();
    // The instance set, the hosts of each instance's SRV, one record: no
    // rebuilding of the questions (which was about 63,000 visits).
    assert!(b.work() - w0 <= 2 * 128 + 8, "{} steps", b.work() - w0);
    assert!(
        b.cache().visits() - v0 <= 4 * 128 + 16,
        "{} visits",
        b.cache().visits() - v0
    );
    assert!(
        b.cache().work() - c0 <= 16,
        "{} cache steps",
        b.cache().work() - c0
    );
    // Asking is what costs, once per call, counted and bounded by the instances.
    let (w0, v0) = (b.work(), b.cache().visits());
    let _ = b.next_query_at(20);
    assert!(b.work() - w0 <= 128 && b.cache().visits() - v0 <= 24 * 128 + 16);
}

#[test]
fn many_instances_on_one_host_ask_once_and_rounds_go_round_in_name_order() {
    // 128 instances, none answered: SRV and TXT for each is 256 questions.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let name = |i: usize| format!("{}{i:03}._ipp._tcp.local", "x".repeat(59));
    b.handle(
        0,
        &response((0..128).map(|i| ptr(SVC, &name(i), 4500)).collect(), vec![]),
    )
    .unwrap();
    let mut asked = vec![];
    let ask = |b: &mut Browser, t: u64| -> Vec<String> {
        b.queries(t, false)
            .iter()
            .flat_map(|p| Message::parse(p, &Limits::default()).unwrap().questions)
            .filter(|q| q.qtype != PTR)
            .map(|q| format!("{}/{}", q.qtype, q.name.to_dotted()))
            .collect()
    };
    for t in [1000, 3000] {
        asked.push(ask(&mut b, t));
    }
    assert_eq!((asked[0].len(), asked[1].len()), (128, 128));
    let mut all: Vec<_> = asked.concat();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 256); // the second round began where the first ended
    // Instances that point at one host make one question for it, however many.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let srvs = (0..128)
        .map(|i| srv(&name(i), 631, "host.local", 4500, true))
        .collect();
    b.handle(
        0,
        &response((0..128).map(|i| ptr(SVC, &name(i), 4500)).collect(), srvs),
    )
    .unwrap();
    let qs = ask(&mut b, 1000);
    assert_eq!(qs.iter().filter(|q| q.ends_with("host.local")).count(), 2);
}

#[test]
fn a_restart_of_the_missing_questions_waits_a_second_after_the_last_query() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    assert_eq!(b.queries(0, false).len(), 1);
    b.handle(100, &response(vec![ptr(SVC, INST, 4500)], vec![]))
        .unwrap();
    // The PTR question is not due until 1,000, and nor are the missing ones.
    assert!(b.queries(100, false).is_empty());
    assert_eq!(b.next_query_at(100), 1000);
    assert_eq!(b.queries(1000, false).len(), 1);
}

#[test]
fn caps_of_zero_refuse_and_do_not_panic() {
    let reply = printer_reply();
    for lim in [
        Limits {
            max_per_key: 0,
            ..Limits::default()
        },
        Limits {
            max_rr_per_name: 0,
            ..Limits::default()
        },
        Limits {
            max_cache: 0,
            ..Limits::default()
        },
        Limits {
            max_instances: 0,
            ..Limits::default()
        },
        Limits {
            max_records: 0,
            ..Limits::default()
        },
        Limits {
            max_packet: 0,
            ..Limits::default()
        },
        Limits {
            max_jumps: 0,
            ..Limits::default()
        },
        Limits {
            max_ttl: 0,
            ..Limits::default()
        },
    ] {
        let mut b = Browser::new(&n(SVC), lim).unwrap();
        let _ = b.handle(0, &reply);
        let _ = b.instances(0);
        let _ = b.queries(0, true);
        let _ = b.next_query_at(0);
        let mut c = Cache::new(lim);
        // (With a TTL cap of 0 every record is a goodbye, which is not an error.)
        let r = c.insert_capped(0, &a("h.local", [1; 4], 5), 0);
        assert!(r.is_err() || lim.max_ttl == 0);
        let _ = c.insert(0, &a("h.local", [1; 4], 5));
    }
}
