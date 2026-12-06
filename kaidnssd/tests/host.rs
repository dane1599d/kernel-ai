//! Query vectors byte for byte, replies resolved to instances, the cache, and goodbyes.

mod common;
use common::*;
use core::net::IpAddr;
use kaidnssd::cache::{Cache, Insert};
use kaidnssd::enc::query_packets;
use kaidnssd::msg::{IN, Message, PTR, QR, Question, RData, SRV, TC, TXT};
use kaidnssd::sd::{Browser, parse_txt};
use kaidnssd::{Error, Limits};

fn q(name: &str, qtype: u16, unicast: bool) -> Question {
    Question {
        name: n(name),
        qtype,
        class: IN,
        unicast,
    }
}

#[test]
fn a_ptr_query_for_ipp_is_the_bytes_the_rfc_shows() {
    let mut want = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    want.extend_from_slice(b"\x04_ipp\x04_tcp\x05local\x00");
    want.extend_from_slice(&[0, 12, 0, 1]);
    assert_eq!(
        query_packets(&[q(SVC, PTR, false)], &[], 1400).packets,
        vec![want.clone()]
    );
    // The QU bit is the top bit of the class.
    let at = want.len() - 2;
    want[at] = 0x80;
    assert_eq!(
        query_packets(&[q(SVC, PTR, true)], &[], 1400).packets,
        vec![want.clone()]
    );
    let m = Message::parse(&want, &Limits::default()).unwrap();
    assert!(m.questions[0].unicast && m.questions[0].class == IN && !m.is_response());
}

#[test]
fn a_known_answer_is_compressed_against_the_question() {
    let known = ptr(SVC, INST, 4500);
    let p = query_packets(&[q(SVC, PTR, false)], &[known], 1400)
        .packets
        .remove(0);
    let mut want = vec![0, 0, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0];
    want.extend_from_slice(b"\x04_ipp\x04_tcp\x05local\x00\x00\x0C\x00\x01");
    // The record: its name is a pointer to offset 12; the data is the instance
    // label and a pointer to the same service name.
    want.extend_from_slice(&[0xC0, 12, 0, 12, 0, 1, 0, 0, 0x11, 0x94, 0, 17]);
    want.extend_from_slice(b"\x0EOffice Printer\xC0\x0C");
    assert_eq!(p, want);
}

#[test]
fn every_type_survives_a_round_trip_with_its_bits() {
    let mut s = srv(INST, 631, "Printer.local", 120, true);
    s.class = IN;
    let all = vec![
        ptr(SVC, INST, 4500),
        s,
        txt(INST, &["a=b", "", "c"], 1),
        a("p.local", [10, 0, 0, 1], 0),
        aaaa("p.local", [1; 16], 7),
    ];
    let bytes = response(all.clone(), vec![]);
    let m = Message::parse(&bytes, &Limits::default()).unwrap();
    assert!(m.is_response() && m.answers == all);
    // Names that match ignoring case point at one another.
    assert!(bytes.windows(2).filter(|w| w[0] == 0xC0).count() >= 3);
    // A name that differs only in case is written as a pointer, and reads back as
    // the earlier spelling: equal, ignoring case.
    let m = Message::parse(
        &response(
            vec![a("P.local", [1; 4], 5), a("p.LOCAL", [2; 4], 5)],
            vec![],
        ),
        &Limits::default(),
    )
    .unwrap();
    assert!(m.answers[1].name.same(&n("P.local")) && m.answers[1].name != n("p.LOCAL"));
    // An empty TXT is written as one empty string and read back as one.
    let m = Message::parse(
        &response(vec![txt(INST, &[], 5)], vec![]),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(m.answers[0].data, RData::Txt(vec![]));
}

#[test]
fn a_reply_is_resolved_to_an_instance() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    assert_eq!(b.handle(0, &printer_reply()), Ok(5));
    let v = b.instances(0);
    assert_eq!(v.len(), 1);
    let i = &v[0];
    assert_eq!(
        (
            i.name.to_dotted().as_str(),
            i.host.to_dotted().as_str(),
            i.port
        ),
        (INST, "printer.local", 631)
    );
    let ips: Vec<IpAddr> = vec!["192.168.1.20".parse().unwrap(), "fe80::1".parse().unwrap()];
    assert_eq!(i.addrs, ips);
    assert_eq!(i.attr("txtvers"), Some(Some(&b"1"[..])));
    assert_eq!(i.attr("RP"), Some(Some(&b"ipp/print"[..])));
    assert_eq!(i.attr("color"), Some(None)); // a boolean attribute
    assert_eq!(i.attr("note"), Some(Some(&b""[..]))); // an empty value
    assert_eq!(i.attr("missing"), None);
    assert!(b.pending(0).is_empty() && b.conflicts(0).is_empty());
}

#[test]
fn txt_is_read_under_rfc_6763_section_6() {
    let s = |v: &[&[u8]]| v.iter().map(|x| x.to_vec()).collect::<Vec<_>>();
    let got = parse_txt(&s(&[
        b"txtvers=1",
        b"",
        b"=nokey",
        b"Flag",
        b"KEY=first",
        b"key=second",
        b"bin=\x00\xFF=x",
        b"bad\x01key=v",
        b"e=",
    ]));
    let want: Vec<(Vec<u8>, Option<Vec<u8>>)> = vec![
        (b"txtvers".to_vec(), Some(b"1".to_vec())),
        (b"Flag".to_vec(), None),
        (b"KEY".to_vec(), Some(b"first".to_vec())),
        (b"bin".to_vec(), Some(b"\x00\xFF=x".to_vec())),
        (b"e".to_vec(), Some(vec![])),
    ];
    assert_eq!(got, want);
}

#[test]
fn the_browser_asks_for_what_it_is_missing() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let ask = |b: &mut Browser, now| -> Vec<(u16, String)> {
        let ps = b.queries(now, false);
        assert_eq!(ps.len(), 1);
        let m = Message::parse(&ps[0], &Limits::default()).unwrap();
        m.questions
            .iter()
            .map(|q| (q.qtype, q.name.to_dotted()))
            .collect()
    };
    assert_eq!(ask(&mut b, 0), [(12, SVC.to_string())]);
    assert_eq!(b.next_query_at(0), 1000);
    // A PTR alone: now SRV and TXT for the instance.
    b.handle(10, &response(vec![ptr(SVC, INST, 4500)], vec![]))
        .unwrap();
    assert_eq!(b.pending(10), [n(INST)]);
    let got = ask(&mut b, 1000);
    assert_eq!(
        got,
        [(12, SVC.into()), (16, INST.into()), (33, INST.into())]
    );
    // The PTR question backs off on its own (next at 3000); the missing ones restarted
    // when the PTR came in and are next at 2000.
    assert_eq!(b.next_query_at(1000), 2000);
    // With the SRV: the host's addresses.
    b.handle(
        1100,
        &response(
            vec![],
            vec![
                srv(INST, 631, "printer.local", 120, true),
                txt(INST, &[], 4500),
            ],
        ),
    )
    .unwrap();
    let got = ask(&mut b, 3000);
    assert_eq!(
        got,
        [
            (12, SVC.into()),
            (1, "printer.local".into()),
            (28, "printer.local".into())
        ]
    );
    assert_eq!(b.next_query_at(3000), 5000);
    // With everything: only the PTR question is left, on its schedule, and it
    // lists the PTR it holds.
    b.handle(3100, &printer_reply()).unwrap();
    assert_eq!(b.next_query_at(3100), 7000);
    assert!(b.queries(3200, true).is_empty());
    let ps = b.queries(7000, true);
    let m = Message::parse(&ps[0], &Limits::default()).unwrap();
    assert_eq!(m.questions.len(), 1);
    assert!(m.questions[0].unicast);
    assert_eq!(m.answers.len(), 1);
    assert_eq!(m.answers[0].data, RData::Ptr(n(INST)));
}

#[test]
fn known_answers_that_do_not_fit_follow_in_more_packets_with_tc() {
    let known: Vec<_> = (0..40)
        .map(|i| ptr(SVC, &format!("Printer number {i}._ipp._tcp.local"), 4000))
        .collect();
    let ps = query_packets(&[q(SVC, PTR, false)], &known, 300).packets;
    assert!(ps.len() > 2);
    let mut got = vec![];
    for (i, p) in ps.iter().enumerate() {
        assert!(p.len() <= 300);
        let m = Message::parse(p, &Limits::default()).unwrap();
        assert_eq!(m.flags & TC != 0, i + 1 < ps.len(), "packet {i}");
        assert_eq!(m.questions.len(), usize::from(i == 0));
        got.extend(m.answers);
    }
    assert_eq!(got, known);
    // A known answer that cannot fit alone is left out, and so is a question; and
    // a question that does not fit beside the others starts the next packet.
    let tiny = query_packets(&[], &known[..1], 20);
    assert_eq!((tiny.packets.len(), tiny.skipped), (0, 0));
    let none = query_packets(&[q(SVC, PTR, false)], &[], 20);
    assert_eq!((none.packets.len(), none.skipped), (0, 1));
    let qs: Vec<_> = (0..6)
        .map(|i| q(&format!("host{i}.local"), 1, false))
        .collect();
    let two = query_packets(&qs, &[], 40);
    assert!(two.packets.len() >= 3 && two.skipped == 0);
    let total: usize = two
        .packets
        .iter()
        .map(|p| {
            Message::parse(p, &Limits::default())
                .unwrap()
                .questions
                .len()
        })
        .sum();
    assert_eq!(total, 6);
}

#[test]
fn records_expire_and_are_refreshed_by_their_ttl() {
    let mut c = Cache::new(Limits::default());
    let r = a("h.local", [1, 2, 3, 4], 10);
    assert_eq!(c.insert(1000, &r), Ok(Insert::Stored));
    let name = n("H.local");
    assert_eq!(
        c.get(10_999, &name, 1)
            .iter()
            .map(|x| x.1)
            .collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(c.get(1000, &name, 1)[0].1, 10);
    assert!(c.get(11_000, &name, 1).is_empty());
    // The same record again starts its TTL over; a longer wait without it expires it.
    assert_eq!(c.insert(10_000, &r), Ok(Insert::Refreshed));
    assert_eq!(c.get(19_999, &name, 1).len(), 1);
    assert_eq!((c.len(), c.expire(20_000), c.len()), (1, 1, 0));
    // A TTL is held to the cap.
    let mut big = r.clone();
    big.ttl = u32::MAX >> 1;
    c.insert(0, &big).unwrap();
    assert_eq!(c.get(0, &name, 1)[0].1, 4500);
}

#[test]
fn a_goodbye_leaves_the_record_for_one_second() {
    let mut c = Cache::new(Limits::default());
    let name = n("h.local");
    assert_eq!(
        c.insert(0, &a("h.local", [1, 2, 3, 4], 0)),
        Ok(Insert::Ignored)
    );
    c.insert(0, &a("h.local", [1, 2, 3, 4], 120)).unwrap();
    assert_eq!(
        c.insert(5000, &a("h.local", [1, 2, 3, 4], 0)),
        Ok(Insert::Goodbye)
    );
    assert_eq!(c.get(5999, &name, 1).len(), 1);
    assert!(c.get(6000, &name, 1).is_empty());
    // Through the browser: the PTR's goodbye takes the instance away a second later.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &printer_reply()).unwrap();
    b.handle(2000, &response(vec![ptr(SVC, INST, 0)], vec![]))
        .unwrap();
    assert_eq!(b.instances(2999).len(), 1);
    assert!(b.instances(3000).is_empty());
    assert_eq!(b.expire(3000), 1);
}

#[test]
fn cache_flush_drops_older_records_but_not_ones_from_the_same_second() {
    let mut c = Cache::new(Limits::default());
    let name = n("h.local");
    c.insert(0, &a("h.local", [1, 1, 1, 1], 120)).unwrap();
    c.insert(5000, &a("h.local", [2, 2, 2, 2], 120)).unwrap(); // flush: the first is over a second old
    assert_eq!(c.get(5000, &name, 1).len(), 1);
    c.insert(5500, &a("h.local", [3, 3, 3, 3], 120)).unwrap(); // the 2.2.2.2 is half a second old
    assert_eq!(c.get(5500, &name, 1).len(), 2);
    // A new address flushed by the set that replaces it, at the browser.
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &printer_reply()).unwrap();
    b.handle(
        5000,
        &response(vec![], vec![a("printer.local", [192, 168, 1, 99], 120)]),
    )
    .unwrap();
    let ips: Vec<IpAddr> = vec!["192.168.1.99".parse().unwrap(), "fe80::1".parse().unwrap()];
    assert_eq!(b.instances(5000)[0].addrs, ips);
}

#[test]
fn known_answers_are_only_those_with_more_than_half_their_ttl() {
    let mut c = Cache::new(Limits::default());
    c.insert(0, &ptr(SVC, INST, 100)).unwrap();
    let qn = q(SVC, PTR, false);
    assert_eq!(c.known_answers(49_000, &qn)[0].ttl, 51);
    assert!(c.known_answers(50_000, &qn).is_empty());
    assert!(c.known_answers(0, &q(SVC, SRV, false)).is_empty());
}

#[test]
fn what_is_not_for_the_browser_is_left_out() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    let stranger = response(
        vec![
            ptr("_http._tcp.local", "Web._http._tcp.local", 100),
            ptr(SVC, "Not Deep Enough.local", 100),
        ],
        vec![
            srv("Other._ipp._tcp.local", 1, "x.local", 100, true), // no PTR for it
            a("unrelated.local", [9, 9, 9, 9], 100),
            txt("Other._ipp._tcp.local", &["a=b"], 100),
        ],
    );
    assert_eq!(b.handle(0, &stranger), Ok(0));
    // A query, and a response with an error, are not taken either.
    let mut query = printer_reply();
    query[2] = 0x04;
    assert_eq!(b.handle(0, &query), Ok(0));
    let mut err = printer_reply();
    err[3] = 3;
    assert_eq!(b.handle(0, &err), Ok(0));
    assert_eq!(b.cache().len(), 0);
    assert_eq!(
        Message::parse(&query, &Limits::default()).unwrap().flags & QR,
        0
    );
    assert!(b.handle(0, &printer_reply()).is_ok());
    assert_eq!(b.cache().len(), 5);
    let _ = TXT;
}

#[test]
fn a_subtype_is_browsed_by_its_own_ptr_and_resolved_under_the_base_type() {
    let sub = "_universal._sub._ipp._tcp.local";
    let mut b = Browser::new(&n(sub), Limits::default()).unwrap();
    // The PTR is at the subtype name; the instance, its SRV and TXT at the base.
    let reply = response(
        vec![ptr(sub, INST, 4500)],
        vec![
            srv(INST, 631, "printer.local", 120, true),
            a("printer.local", [10, 0, 0, 5], 120),
        ],
    );
    assert_eq!(b.handle(0, &reply), Ok(3));
    let v = b.instances(0);
    assert_eq!((v.len(), v[0].port), (1, 631));
    let m = Message::parse(&b.queries(0, false)[0], &Limits::default()).unwrap();
    assert_eq!(m.questions[0].name.to_dotted(), sub);
    // The base type's own PTRs are not this browser's.
    let mut other = Browser::new(&n(sub), Limits::default()).unwrap();
    assert_eq!(
        other.handle(0, &response(vec![ptr(SVC, INST, 4500)], vec![])),
        Ok(0)
    );
}

#[test]
fn an_srv_target_may_be_a_pointer_and_the_two_empty_txt_forms_are_one() {
    // Two answers: an A for printer.local at offset 12, then an SRV whose target
    // is a pointer to that name.
    let owner = raw_name(&[b"printer", b"local"]);
    let a_rr = raw_rr(&owner, 1, 60, &[1, 2, 3, 4]);
    let srv = raw_rr(&raw_name(&[b"x"]), 33, 60, &[0, 1, 0, 2, 2, 119, 0xC0, 12]);
    let m = Message::parse(
        &[header(0x8400, 0, 2, 0, 0), a_rr, srv].concat(),
        &Limits::default(),
    )
    .unwrap();
    assert_eq!(
        m.answers[1].data,
        RData::Srv {
            priority: 1,
            weight: 2,
            port: 631,
            target: n("printer.local")
        }
    );
    let t = |rdata: &[u8]| {
        Message::parse(
            &one_answer(&raw_rr(&raw_name(&[b"x"]), 16, 60, rdata)),
            &Limits::default(),
        )
        .unwrap()
        .answers
        .remove(0)
        .data
    };
    assert_eq!(t(&[]), t(&[0]));
    assert_eq!(t(&[]), RData::Txt(vec![]));
    assert_eq!(t(&[0, 0]), RData::Txt(vec![vec![], vec![]]));
}

#[test]
fn the_ptr_question_backs_off_on_its_own_and_missing_ones_start_when_something_is_missing() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    for t in [0, 1000, 3000, 7000] {
        assert_eq!(b.queries(t, false).len(), 1);
    }
    assert_eq!(b.next_query_at(7000), 15_000);
    // Nothing is due between.
    assert!(b.queries(8000, false).is_empty());
    b.handle(7100, &response(vec![ptr(SVC, INST, 4500)], vec![]))
        .unwrap();
    assert_eq!(b.next_query_at(7100), 8000); // a second after the query at 7000
    let ps = b.queries(8000, false);
    let m = Message::parse(&ps[0], &Limits::default()).unwrap();
    assert_eq!(
        m.questions.iter().map(|q| q.qtype).collect::<Vec<_>>(),
        [TXT, SRV]
    ); // no PTR, and in name and type order
    assert_eq!(b.next_query_at(8000), 9000);
    // Unanswered, they back off (2 s, 4 s) and the PTR question is unmoved.
    b.queries(9000, false);
    assert_eq!(b.next_query_at(9000), 11_000);
    // What is already known changes nothing.
    b.handle(9100, &response(vec![ptr(SVC, INST, 4500)], vec![]))
        .unwrap();
    assert_eq!(b.next_query_at(9100), 11_000);
}

#[test]
fn an_srv_that_expires_and_is_learned_again_does_not_start_the_backoff_over() {
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(0, &printer_reply()).unwrap();
    for t in [0, 1000, 3000, 7000] {
        b.queries(t, false);
    }
    // With nothing missing it wakes for the earlier of the PTR question and the
    // first expiry (the SRV at 120 s).
    assert_eq!(b.next_query_at(7000), 15_000);
    assert!(b.instances(121_000).is_empty());
    let ps = b.queries(121_000, false);
    let m = Message::parse(&ps[0], &Limits::default()).unwrap();
    assert!(m.questions.iter().any(|q| q.qtype == SRV));
    // The printer answers; the next query is far off, not a second away.
    b.handle(
        121_100,
        &response(
            vec![],
            vec![
                srv(INST, 631, "printer.local", 120, true),
                a("printer.local", [192, 168, 1, 20], 120),
                aaaa("printer.local", [1; 16], 120),
            ],
        ),
    )
    .unwrap();
    assert!(
        b.next_query_at(121_100) > 125_000,
        "{}",
        b.next_query_at(121_100)
    );
}

#[test]
fn a_full_cache_drops_the_entry_nearest_expiry_for_one_that_outlives_it() {
    let mut c = Cache::new(Limits {
        max_cache: 3,
        ..Limits::default()
    });
    for (i, ttl) in [(1u8, 50), (2, 20), (3, 80)] {
        c.insert(0, &a(&format!("h{i}.local"), [i; 4], ttl))
            .unwrap();
    }
    // 60 s outlives the 20 s entry: it goes. 10 s outlives nothing: refused.
    assert_eq!(
        c.insert(1000, &a("h4.local", [4; 4], 60)),
        Ok(Insert::Stored)
    );
    assert!(c.get(1000, &n("h2.local"), 1).is_empty());
    assert_eq!(
        c.insert(1000, &a("h5.local", [5; 4], 10)),
        Err(Error::CacheFull)
    );
    assert_eq!(c.len(), 3);
    // Entries of one key that have expired are swept before the key is refused.
    let mut c = Cache::new(Limits {
        max_per_key: 2,
        ..Limits::default()
    });
    c.insert(0, &a("h.local", [1; 4], 5)).unwrap();
    c.insert(0, &a("h.local", [2; 4], 5)).unwrap();
    assert_eq!(c.insert(6000, &a("h.local", [3; 4], 5)), Ok(Insert::Stored));
    assert_eq!(c.len(), 1);
}

#[test]
fn a_clock_that_goes_backwards_does_not_panic() {
    let mut c = Cache::new(Limits::default());
    c.insert(10_000, &ptr(SVC, INST, 100)).unwrap();
    assert_eq!(c.known_answers(0, &q(SVC, PTR, false)).len(), 1);
    assert_eq!(c.get(0, &n(SVC), PTR).len(), 1);
    c.insert(5, &ptr(SVC, INST, 0)).unwrap();
    c.expire(0);
    let mut b = Browser::new(&n(SVC), Limits::default()).unwrap();
    b.handle(10_000, &printer_reply()).unwrap();
    assert_eq!(b.instances(0).len(), 1);
    b.queries(0, false);
}
