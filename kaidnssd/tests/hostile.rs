//! Hostile packets: each is refused with a named error, never a panic or a loop,
//! and the work to read a name is bounded by the name.

mod common;
use common::*;
use kaidnssd::cache::Cache;
use kaidnssd::msg::{Message, PTR};
use kaidnssd::name::Name;
use kaidnssd::sd::Browser;
use kaidnssd::{Error, Limits};

fn parse(p: &[u8]) -> Result<Message, Error> {
    Message::parse(p, &Limits::default())
}

/// A packet with one question whose name is these bytes.
fn question(name: &[u8]) -> Vec<u8> {
    [header(0, 1, 0, 0, 0), name.to_vec(), vec![0, 1, 0, 1]].concat()
}

#[test]
fn pointer_loops_forward_pointers_and_pointers_into_the_header_are_refused() {
    let cases: Vec<(&str, Vec<u8>, Error)> = vec![
        ("a pointer to itself", vec![0xC0, 12], Error::BadPointer),
        (
            "labels then a pointer to their start",
            vec![1, b'a', 0xC0, 12],
            Error::BadPointer,
        ),
        (
            "two pointers at each other",
            vec![0xC0, 14, 0xC0, 12],
            Error::BadPointer,
        ),
        ("a pointer forward", vec![0xC0, 40], Error::BadPointer),
        ("a pointer to the header", vec![0xC0, 4], Error::BadPointer),
        ("a pointer to byte 0", vec![0xC0, 0], Error::BadPointer),
        ("a pointer to byte 11", vec![0xC0, 11], Error::BadPointer),
        (
            "a pointer to the biggest offset",
            vec![0xFF, 0xFF],
            Error::BadPointer,
        ),
        (
            "a pointer cut short",
            vec![1, b'a', 1, b'b', 0xC0],
            Error::Truncated,
        ),
        (
            "a reserved label type 01",
            vec![0x40, 1, 2],
            Error::BadLabel(0x40),
        ),
        (
            "a reserved label type 10",
            vec![0x80, 1],
            Error::BadLabel(0x80),
        ),
        ("the last of them", vec![0xBF, 1], Error::BadLabel(0xBF)),
        (
            "a label past the end",
            vec![9, b'a', b'b', b'c', b'd'],
            Error::Truncated,
        ),
        ("no end", vec![1, b'a', 1, b'b', 1], Error::Truncated),
    ];
    for (what, name, want) in cases {
        // No question type and class follow the name when it is cut off.
        let p = if want == Error::Truncated {
            [header(0, 1, 0, 0, 0), name].concat()
        } else {
            question(&name)
        };
        assert_eq!(parse(&p), Err(want), "{what}");
    }
}

/// Records whose owners chain: the first points at the question's name, each
/// next one at the owner before it, so the k-th owner takes k jumps.
fn chain(k: usize) -> Vec<u8> {
    let mut p = [
        header(0x8400, 1, k as u16, 0, 0),
        raw_name(&[b"a", b"local"]),
        vec![0, 1, 0, 1],
    ]
    .concat();
    let mut prev = 12u16;
    for _ in 0..k {
        let at = p.len() as u16;
        p.extend(raw_rr(&(0xC000 | prev).to_be_bytes(), 1, 60, &[1, 2, 3, 4]));
        prev = at;
    }
    p
}

#[test]
fn a_chain_of_pointers_is_cut_off_at_the_limit() {
    assert!(parse(&chain(16)).is_ok());
    let mut work = 0;
    assert_eq!(
        Message::parse_counted(&chain(17), &Limits::default(), &mut work),
        Err(Error::TooManyJumps)
    );
    // The question's name (3 steps), then record k: k pointers, the 3 steps of the
    // name they lead to and one for the record, for 16 records; and the 17th
    // record's 17 pointers, the last of which is refused.
    let steps = 3 + (1..=16).map(|k| k + 4).sum::<u64>() + 17;
    assert_eq!(work, steps);
    let wider = Limits {
        max_jumps: 32,
        ..Limits::default()
    };
    assert!(Message::parse(&chain(17), &wider).is_ok());
}

#[test]
fn the_work_to_read_a_name_is_bounded_by_the_name_not_the_pointers() {
    // A question name of 127 one-byte labels (255 bytes on the wire), then a
    // thousand records that each name it by one pointer.
    let long: Vec<&[u8]> = vec![b"x"; 127];
    let mut p = [
        header(0x8400, 1, 1000, 0, 0),
        raw_name(&long),
        vec![0, 1, 0, 1],
    ]
    .concat();
    for _ in 0..1000 {
        p.extend(raw_rr(&[0xC0, 12], 1, 60, &[1, 2, 3, 4]));
    }
    let lim = Limits {
        max_records: 2000,
        ..Limits::default()
    };
    let mut one = 0;
    let single = [&p[..12 + 255 + 4], &raw_rr(&[0xC0, 12], 1, 60, &[1; 4])[..]].concat();
    let mut s = single.clone();
    (s[6], s[7]) = (0, 1);
    Message::parse_counted(&s, &lim, &mut one).unwrap();
    let mut all = 0;
    let m = Message::parse_counted(&p, &lim, &mut all).unwrap();
    assert_eq!(m.answers.len(), 1000);
    // Each owner: 127 labels, the end, and the pointer, and a step for the header.
    let per_name = 255 + lim.max_jumps as u64;
    assert!(all <= 1000 * (per_name + 4) + per_name, "{all} steps");
    // The pointer, 127 labels and the end, and the record's own step: 130 for each
    // further record, however long the packet.
    assert_eq!((all - one) % 999, 0);
    assert_eq!((all - one) / 999, 130);
}

#[test]
fn names_are_cut_at_255_bytes_and_labels_at_63() {
    let l = |n: usize| vec![b'x'; n];
    let name = |sizes: &[usize]| -> Vec<u8> {
        let mut v: Vec<u8> = sizes
            .iter()
            .flat_map(|n| [vec![*n as u8], l(*n)].concat())
            .collect();
        v.push(0);
        v
    };
    // 1 + 64 + 64 + 64 + 62 = 255 is the longest.
    assert!(parse(&question(&name(&[63, 63, 63, 61]))).is_ok());
    assert_eq!(
        parse(&question(&name(&[63, 63, 63, 62]))),
        Err(Error::NameTooLong)
    );
    assert_eq!(
        parse(&question(&name(&[63, 63, 63, 63, 63]))),
        Err(Error::NameTooLong)
    );
    // A name made of labels and a pointer to a long name.
    let mut p = [
        header(0x8400, 1, 1, 0, 0),
        name(&[63, 63, 63, 40]),
        vec![0, 1, 0, 1],
    ]
    .concat();
    let owner = [vec![60], l(60), vec![0xC0, 12]].concat();
    p.extend(raw_rr(&owner, 1, 60, &[1, 2, 3, 4]));
    assert_eq!(parse(&p), Err(Error::NameTooLong));
    // As values.
    assert_eq!(Name::parse(&"x".repeat(64)), Err(Error::LabelTooLong));
    assert!(Name::parse(&"x".repeat(63)).is_ok());
    for bad in ["a..b", ".a", "a. .b".replace(' ', "").as_str()] {
        assert_eq!(Name::parse(bad), Err(Error::BadName), "{bad}");
    }
    let long = ["x".repeat(63).as_str(); 4].join(".");
    assert_eq!(Name::parse(&long), Err(Error::NameTooLong));
    assert_eq!(Name::from_labels(vec![vec![]]), Err(Error::LabelTooLong));
}

#[test]
fn counts_that_disagree_with_the_packet_are_refused() {
    let rr = raw_rr(&raw_name(&[b"h", b"local"]), 1, 60, &[1, 2, 3, 4]);
    // Any cut of a header.
    for n in 0..12 {
        assert_eq!(parse(&header(0, 0, 0, 0, 0)[..n]), Err(Error::Truncated));
    }
    // Counts the bytes cannot hold.
    assert_eq!(parse(&header(0, 1, 0, 0, 0)), Err(Error::CountMismatch));
    assert_eq!(
        parse(&[header(0x8400, 0, 3, 0, 0), rr.clone()].concat()),
        Err(Error::CountMismatch)
    );
    // A record short by one: its name is read, and then the bytes run out.
    assert_eq!(
        parse(&[header(0x8400, 0, 2, 0, 0), rr.clone()].concat()),
        Err(Error::Truncated)
    );
    // Counts the bytes could hold but do not: the second record is garbage.
    let p = [
        header(0x8400, 0, 2, 0, 0),
        rr.clone(),
        vec![0; rr.len() - 5],
    ]
    .concat();
    assert!(parse(&p).is_err());
    // Fewer than are there, and a stray byte.
    assert_eq!(
        parse(&[header(0x8400, 0, 1, 0, 0), rr.clone(), rr.clone()].concat()),
        Err(Error::Trailing)
    );
    assert_eq!(
        parse(&[header(0x8400, 0, 1, 0, 0), rr.clone(), vec![0]].concat()),
        Err(Error::Trailing)
    );
    assert!(parse(&[header(0x8400, 0, 1, 0, 0), rr.clone()].concat()).is_ok());
    // Counts in each section, and past the cap, before any allocation for them.
    assert_eq!(
        parse(&header(0, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF)),
        Err(Error::TooMany)
    );
    assert_eq!(parse(&header(0, 0, 0, 0, 1025)), Err(Error::TooMany));
    assert_eq!(parse(&header(0, 0, 0, 0, 1024)), Err(Error::CountMismatch));
    let two = [header(0x8400, 0, 0, 0, 2), rr.clone(), rr.clone()].concat();
    assert!(
        Message::parse(
            &two,
            &Limits {
                max_records: 2,
                ..Limits::default()
            }
        )
        .is_ok()
    );
    assert_eq!(
        Message::parse(
            &two,
            &Limits {
                max_records: 1,
                ..Limits::default()
            }
        ),
        Err(Error::TooMany)
    );
}

#[test]
fn rdata_that_does_not_fit_its_type_or_the_packet_is_refused() {
    let owner = raw_name(&[b"h", b"local"]);
    let one = |t: u16, rdata: &[u8]| parse(&one_answer(&raw_rr(&owner, t, 60, rdata)));
    // A length past the packet.
    let mut rr = raw_rr(&owner, 1, 60, &[1, 2, 3, 4]);
    let at = rr.len() - 6;
    rr[at..at + 2].copy_from_slice(&100u16.to_be_bytes());
    assert_eq!(parse(&one_answer(&rr)), Err(Error::RdataPastEnd));
    rr[at..at + 2].copy_from_slice(&5u16.to_be_bytes());
    assert_eq!(parse(&one_answer(&rr)), Err(Error::RdataPastEnd));
    // Addresses of the wrong size.
    for len in [0, 1, 3, 5, 8, 16] {
        assert_eq!(
            one(1, &vec![7; len]).err(),
            Some(Error::BadRdata),
            "A {len}"
        );
    }
    for len in [0, 4, 15, 17, 32] {
        assert_eq!(
            one(28, &vec![7; len]).err(),
            Some(Error::BadRdata),
            "AAAA {len}"
        );
    }
    // A PTR name that runs past its RDATA, and RDATA that runs past its name.
    let name = raw_name(&[b"abc"]);
    assert!(one(12, &name).is_ok());
    let mut cut = [
        one_answer(&raw_rr(&owner, 12, 60, &name[..3])),
        name[3..].to_vec(),
    ]
    .concat();
    cut[4] = 0; // no questions; still one answer
    assert_eq!(parse(&cut), Err(Error::BadRdata));
    assert_eq!(
        one(12, &[name.clone(), vec![0, 0]].concat()).err(),
        Some(Error::BadRdata)
    );
    assert_eq!(one(12, &[]).err(), Some(Error::Truncated));
    // A PTR whose name is a pointer that goes forward.
    assert_eq!(one(12, &[0xC0, 0x7F]).err(), Some(Error::BadPointer));
    // SRV: under 7 bytes, a name past the end, and the root as a target.
    assert_eq!(one(33, &[0; 6]).err(), Some(Error::BadRdata));
    let past = raw_rr(&owner, 33, 60, &[0, 0, 0, 0, 2, 119, 3, b'a', b'b']);
    let more = [one_answer(&past), vec![b'c', 0]].concat();
    assert_eq!(parse(&more), Err(Error::BadRdata));
    assert!(one(33, &[0, 0, 0, 0, 2, 119, 0]).is_ok());
    // TXT: a string past its record, and the string count.
    assert_eq!(one(16, &[5, b'a']).err(), Some(Error::TxtOverrun));
    assert_eq!(one(16, &[255, 1, 2, 3]).err(), Some(Error::TxtOverrun));
    assert_eq!(one(16, &[3, 1, 2, 3, 1]).err(), Some(Error::TxtOverrun));
    assert!(one(16, &vec![0; 256]).is_ok());
    assert_eq!(one(16, &vec![0; 257]).err(), Some(Error::TooMany));
    // Types this crate does not read are skipped by their length.
    assert!(one(99, &[1, 2, 3]).is_ok());
}

fn reply_with(srvs: Vec<kaidnssd::msg::Record>) -> Vec<u8> {
    response(vec![ptr(SVC, INST, 4500)], srvs)
}

#[test]
fn duplicate_srvs_collapse_and_conflicting_ones_leave_the_instance_unresolved() {
    let s = |port| srv(INST, port, "printer.local", 120, true);
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &reply_with(vec![s(631), s(631), s(631)]))
        .unwrap();
    assert_eq!(b.instances(0).len(), 1);
    assert_eq!(b.cache().len(), 2);
    // A different port in the same second: both stay, and neither is believed.
    b.handle(100, &reply_with(vec![s(9999)])).unwrap();
    assert!(b.instances(100).is_empty());
    assert_eq!(b.conflicts(100), [n(INST)]);
    // A different target conflicts too.
    let mut b2 = Browser::new(&n(SVC), Limits::default()).unwrap();
    b2.handle(
        0,
        &reply_with(vec![s(631), srv(INST, 631, "other.local", 120, true)]),
    )
    .unwrap();
    assert_eq!(b2.conflicts(0), [n(INST)]);
    // Two TXTs that differ.
    let mut b3 = Browser::new(&n(SVC), Limits::default()).unwrap();
    b3.handle(
        0,
        &reply_with(vec![
            s(631),
            txt(INST, &["a=1"], 100),
            txt(INST, &["a=2"], 100),
        ]),
    )
    .unwrap();
    assert!(b3.instances(0).is_empty());
    assert_eq!(b3.conflicts(0), [n(INST)]);
    // The flush of a later, single answer settles it.
    b.handle(2000, &reply_with(vec![s(631)])).unwrap();
    assert!(b.conflicts(2000).is_empty());
    assert_eq!(b.instances(2000)[0].port, 631);
}

#[test]
fn a_ptr_with_the_flush_bit_does_not_clear_the_others() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(
        0,
        &response(
            vec![
                ptr(SVC, INST, 4500),
                ptr(SVC, "Other._ipp._tcp.local", 4500),
            ],
            vec![],
        ),
    )
    .unwrap();
    let mut evil = ptr(SVC, "Evil._ipp._tcp.local", 4500);
    evil.cache_flush = true;
    let pkt = kaidnssd::msg::Message {
        flags: 0x8400,
        answers: vec![evil],
        ..Default::default()
    }
    .encode(1400)
    .unwrap();
    b.handle(5000, &pkt).unwrap();
    assert_eq!(b.pending(5000).len(), 3);
}

#[test]
fn caps_on_instances_and_cache_entries_are_held() {
    // Instances.
    let lim = Limits {
        max_instances: 3,
        ..Limits::default()
    };
    let mut b = Browser::new(&n(SVC), lim).unwrap();
    let ptrs: Vec<_> = (0..5)
        .map(|i| ptr(SVC, &format!("P{i}._ipp._tcp.local"), 100))
        .collect();
    assert_eq!(
        b.handle(0, &response(ptrs.clone(), vec![])),
        Err(Error::TooMany)
    );
    assert_eq!((b.pending(0).len(), b.refused()), (3, 2));
    // One already held may be refreshed when full; an SRV for one not held is dropped.
    assert_eq!(
        b.handle(
            10,
            &response(
                ptrs[..3].to_vec(),
                vec![srv("P4._ipp._tcp.local", 1, "h.local", 9, true)]
            )
        ),
        Ok(3)
    );
    // The cache.
    let lim = Limits {
        max_cache: 4,
        ..Limits::default()
    };
    let mut b = Browser::new(&n(SVC), lim).unwrap();
    assert_eq!(b.handle(0, &printer_reply()), Err(Error::CacheFull));
    assert_eq!((b.cache().len(), b.refused()), (4, 1));
    assert_eq!(b.handle(130_000, &printer_reply()), Err(Error::CacheFull));
    assert_eq!(b.refused(), 2);
    let mut c = Cache::new(Limits {
        max_cache: 2,
        max_per_key: 1,
        ..Limits::default()
    });
    c.insert(0, &a("h.local", [1; 4], 10)).unwrap();
    assert_eq!(
        c.insert(0, &a("h.local", [2; 4], 10)),
        Err(Error::CacheFull)
    ); // per key
    c.insert(0, &a("g.local", [1; 4], 10)).unwrap();
    assert_eq!(
        c.insert(0, &a("i.local", [1; 4], 10)),
        Err(Error::CacheFull)
    ); // total
    assert!(c.insert(10_000, &a("i.local", [1; 4], 10)).is_ok()); // the rest expired
    assert_eq!(c.len(), 1);
    // The far end of time does not overflow.
    c.insert(u64::MAX - 5, &a("j.local", [1; 4], 86_400))
        .unwrap();
    assert_eq!(c.get(u64::MAX - 5, &n("j.local"), 1).len(), 1);
    c.insert(u64::MAX, &a("j.local", [1; 4], 0)).unwrap();
}

#[test]
fn noise_never_panics_and_costs_in_proportion_to_its_length() {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let seeds = [
        printer_reply(),
        chain(10),
        question(&raw_name(&[b"a", b"local"])),
        one_answer(&raw_rr(&raw_name(&[b"h"]), 16, 9, &[2, b'a', b'b'])),
    ];
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let (mut ok, mut mutated) = (0, 0);
    for round in 0..6000u64 {
        let mut p = seeds[round as usize % seeds.len()].clone();
        let seed = p.clone();
        for _ in 0..(next() % 5) {
            let i = next() as usize % p.len();
            p[i] = next() as u8;
        }
        if next() % 4 == 0 {
            p.truncate(next() as usize % (p.len() + 1));
        }
        let mut w = 0;
        let parsed = Message::parse_counted(&p, &Limits::default(), &mut w).is_ok();
        if p != seed {
            mutated += 1;
            ok += parsed as u32;
        }
        assert!(
            w <= 30 * p.len() as u64 + 300,
            "{w} steps for {} bytes",
            p.len()
        );
        let before = b.work();
        let _ = b.handle(round * 100, &p);
        assert!(
            b.work() - before <= 3 * p.len() as u64 + 600,
            "handle took {} steps for {} bytes",
            b.work() - before,
            p.len()
        );
        let _ = b.instances(round * 100);
        if round % 500 == 0 {
            b.expire(round * 100);
        }
    }
    assert!(
        mutated > 4000 && ok > 300,
        "{ok} of {mutated} changed packets parsed"
    );
    let _ = (PTR, Name::default());
}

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
