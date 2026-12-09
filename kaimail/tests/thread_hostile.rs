//! Mail made to break threading: reference loops, messages that refer to
//! themselves, IDs used twice, References with ten thousand IDs, missing and
//! malformed IDs, long Re: chains, wide characters at every cut of a
//! subject, random graphs, and 10^5 messages. Every message comes out
//! exactly once, nothing loops, and time and memory stay bounded.

#[path = "../../testkit/hostile.rs"]
mod hostile;

use kaimail::Error;
use kaimail::thread::{Mail, ThreadLimits, Threads, base_subject, thread};
use std::time::Instant;

fn mail<'a>(id: &'a str, refs: &'a str, subject: &'a str, date: i64) -> Mail<'a> {
    Mail {
        message_id: id,
        in_reply_to: "",
        references: refs,
        subject,
        date,
    }
}

/// Every message once, every node reached, depths that step by one.
fn check(mails: &[Mail<'_>], t: &Threads) -> Vec<(usize, Option<usize>)> {
    let walk: Vec<(usize, Option<usize>)> = t.walk().map(|(d, n)| (d, n.message())).collect();
    let mut seen = vec![false; mails.len()];
    let mut last = 0;
    for &(depth, m) in &walk {
        assert!(depth <= last + 1, "a depth that jumps");
        last = depth;
        if let Some(m) = m {
            assert!(!seen[m], "message {m} twice");
            seen[m] = true;
        } else {
            assert!(depth == 0 || walk.iter().any(|w| w.1.is_some()));
        }
    }
    assert!(seen.iter().all(|s| *s), "a message lost");
    walk
}

fn run(mails: &[Mail<'_>]) -> (Threads, Vec<(usize, Option<usize>)>) {
    let t = thread(mails, &ThreadLimits::default()).unwrap();
    let walk = check(mails, &t);
    (t, walk)
}

#[test]
fn a_reference_loop_is_not_closed() {
    // A's reference puts it under B; B's own would put B under A, which
    // would close the loop, so B stays at the top.
    let mails = [
        mail("<a@x>", "<b@x>", "A", 1),
        mail("<b@x>", "<a@x>", "B", 2),
    ];
    let (t, walk) = run(&mails);
    assert_eq!(walk, [(0, Some(1)), (1, Some(0))]);
    assert_eq!(t.report().loops, 1);
    // A longer one, through References chains.
    let mails = [
        mail("<a@x>", "<c@x> <b@x>", "A", 1),
        mail("<b@x>", "<a@x> <c@x>", "B", 2),
        mail("<c@x>", "<b@x> <a@x>", "C", 3),
    ];
    let (t, _) = run(&mails);
    assert!(t.report().loops > 0);
}

#[test]
fn a_message_that_refers_to_itself_is_its_own_top() {
    let mut m = mail("<a@x>", "<a@x>", "A", 1);
    m.in_reply_to = "<a@x>";
    let mails = [m, mail("<b@x>", "<a@x> <b@x> <a@x>", "B", 2)];
    let (t, walk) = run(&mails);
    assert_eq!(walk, [(0, Some(0)), (1, Some(1))]);
    assert!(t.report().loops >= 1);
}

#[test]
fn an_id_used_twice_threads_the_second_as_if_it_had_none() {
    let mails = [
        mail("<a@x>", "", "First", 1),
        mail("<a@x>", "", "Impostor", 2),
        mail("<r@x>", "<a@x>", "Re: First", 3),
    ];
    let (t, walk) = run(&mails);
    assert_eq!(walk, [(0, Some(0)), (1, Some(2)), (0, Some(1))]);
    assert_eq!(t.report().duplicate_ids, 1);
}

#[test]
fn ten_thousand_references_are_cut_to_the_nearest() {
    let refs: String = (0..10_000).map(|i| format!("<r{i}@x> ")).collect();
    let mails = [
        mail("<r9999@x>", "", "Parent", 1),
        mail("<c@x>", &refs, "Child", 2),
    ];
    let lim = ThreadLimits::default();
    let ((t, walk), peak) = hostile::peak_alloc(|| run(&mails));
    // The parent is the last reference, so the cut keeps it.
    assert_eq!(walk, [(0, Some(0)), (1, Some(1))]);
    assert_eq!(t.report().references_cut, 10_000 - lim.max_references);
    assert!(peak < 64 << 10, "{peak} bytes");
}

#[test]
fn missing_and_malformed_ids_still_thread() {
    let mails = [
        mail("", "", "No id", 1),
        mail("not an id", "", "Bad id", 2),
        mail("<a b@x>", "", "Space", 3),
        mail("<ok@x>", "garbage <> <<> <x y> <", "Fine", 4),
        mail("<r@x>", "", "Re: No id", 5),
    ];
    let (t, walk) = run(&mails);
    assert_eq!(t.report().missing_ids, 3);
    // The reply finds its original by subject.
    assert_eq!(
        walk,
        [
            (0, Some(0)),
            (1, Some(4)),
            (0, Some(1)),
            (0, Some(2)),
            (0, Some(3))
        ]
    );
}

#[test]
fn long_reply_chains_in_subjects_group_as_one() {
    let many = "Re: ".repeat(1_000);
    let mails = [
        mail("<a@x>", "", "Plan", 1),
        mail("<b@x>", "", "Re: Re: Re: [list] Fwd: Plan", 2),
        mail("<c@x>", "", &many, 3),
        mail("<d@x>", "", "[list] Aw: AW: plan", 4),
    ];
    let (_, walk) = run(&mails);
    assert_eq!(
        walk,
        [(0, Some(0)), (1, Some(1)), (1, Some(3)), (0, Some(2))]
    );
}

/// Characters of every UTF-8 width past one.
const WIDE: [&str; 3] = ["ü", "日", "😀"];

/// `s` with its white space collapsed to single spaces.
fn squeeze(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn wide_characters_at_every_offset_near_every_cut_of_a_subject() {
    // Between them, the templates have every cut base_subject makes: white
    // space at both ends, list tags, marks, counts, a spaced colon, (fwd)
    // tails, and runs of space inside. A wide character goes in at every
    // offset, and in place of every byte, one or two of it at a time.
    let templates = [
        "  Re: Fwd: [list] Re[2]: Re(3) : Plan  for  Q3 (fwd) (FWD)  ",
        "[a][b]AW:SV:WG:Fw:x(fwd)",
        "Re:",
        "(fwd)",
        "x (fwd)",
    ];
    let mut cases = 0;
    for t in templates {
        for w in WIDE {
            for n in 1..=2 {
                let wide = w.repeat(n);
                for at in 0..=t.len() {
                    let mut raws = vec![format!("{}{wide}{}", &t[..at], &t[at..])];
                    if at < t.len() {
                        raws.push(format!("{}{wide}{}", &t[..at], &t[at + 1..]));
                    }
                    for raw in raws {
                        let (base, _) = base_subject(&raw);
                        // What is left is a run of the subject's own text.
                        assert_eq!(base, squeeze(&base), "{raw:?}");
                        assert!(squeeze(&raw).contains(&base), "{raw:?} gave {base:?}");
                        cases += 1;
                    }
                }
            }
        }
    }
    assert!(cases > 1_000, "{cases}");
    // Inside the text, a wide character stays and the marks still go.
    let t = "Re: [list] Fwd: Plan for Q3 (fwd)";
    let body = t.find("Plan").unwrap()..t.find(" (fwd)").unwrap();
    for w in WIDE {
        for at in body.clone().skip(1) {
            let raw = format!("{}{w}{}", &t[..at], &t[at..]);
            let want = format!("{}{w}{}", &t[body.start..at], &t[at..body.end]);
            assert_eq!(base_subject(&raw), (want, true), "{raw:?}");
        }
    }
}

#[test]
fn a_long_fwd_tail_after_a_wide_character_is_cut_in_linear_work() {
    // Every (fwd) goes, and then the cut would land inside 日.
    let raw = format!("日fwd){}", " (fwd)".repeat(100_000));
    let started = Instant::now();
    let (got, peak) = hostile::peak_alloc(|| base_subject(&raw));
    assert_eq!(got, ("日fwd)".to_string(), true));
    // A copy of the subject and the base: nothing that grows with the cuts.
    assert!(peak < raw.len() + 1024, "{peak} bytes");
    assert!(started.elapsed().as_secs() < 5);
}

#[test]
fn a_chain_deeper_than_the_walk_stops_linking_there() {
    let lim = ThreadLimits {
        max_depth: 10,
        ..ThreadLimits::default()
    };
    let ids: Vec<String> = (0..30).map(|i| format!("<m{i}@x>")).collect();
    let mails: Vec<Mail<'_>> = (0..30)
        .map(|i| mail(&ids[i], if i == 0 { "" } else { &ids[i - 1] }, "", i as i64))
        .collect();
    let t = thread(&mails, &lim).unwrap();
    let walk = check(&mails, &t);
    assert!(walk.iter().all(|(d, _)| *d <= 10));
    assert!(t.report().too_deep > 0);
}

#[test]
fn placeholders_stop_at_their_cap() {
    let lim = ThreadLimits {
        max_placeholders: 5,
        ..ThreadLimits::default()
    };
    let refs: Vec<String> = (0..20).map(|i| format!("<gone{i}@x>")).collect();
    let mails: Vec<Mail<'_>> = (0..20).map(|i| mail("", &refs[i], "", i as i64)).collect();
    let t = thread(&mails, &lim).unwrap();
    check(&mails, &t);
    assert_eq!(t.report().placeholders_refused, 15);
}

#[test]
fn too_many_messages_are_refused() {
    let lim = ThreadLimits {
        max_messages: 3,
        ..ThreadLimits::default()
    };
    let mails = [Mail::default(); 4];
    assert_eq!(
        thread(&mails, &lim).err(),
        Some(Error::TooLarge("messages to thread"))
    );
    assert!(thread(&mails[..3], &lim).is_ok());
}

#[test]
fn random_graphs_keep_every_message_once() {
    let mut rng = hostile::XorShift::new(0x7EAD);
    let ids: Vec<String> = (0..40).map(|i| format!("<{i}@x>")).collect();
    let subjects = ["A", "Re: A", "B", "Fwd: B", "[l] Re: A", "", "Re:"];
    for _ in 0..2_000 {
        let n = 1 + rng.below(25);
        let refs: Vec<String> = (0..n)
            .map(|_| {
                (0..rng.below(6))
                    .map(|_| ids[rng.below(40)].clone() + " ")
                    .collect()
            })
            .collect();
        let mails: Vec<Mail<'_>> = (0..n)
            .map(|i| Mail {
                message_id: if rng.below(8) == 0 {
                    ""
                } else {
                    &ids[rng.below(40)]
                },
                in_reply_to: if rng.below(3) == 0 {
                    &ids[rng.below(40)]
                } else {
                    ""
                },
                references: &refs[i],
                subject: subjects[rng.below(subjects.len())],
                date: rng.below(5) as i64,
            })
            .collect();
        let a = thread(&mails, &ThreadLimits::default()).unwrap();
        let walk = check(&mails, &a);
        // The same input threads the same way.
        let b = thread(&mails, &ThreadLimits::default()).unwrap();
        assert_eq!(walk, check(&mails, &b));
    }
}

#[test]
fn a_hundred_thousand_messages_thread_in_bounded_time_and_memory() {
    // Threads of ten: each reply refers to every message before it.
    let n = 100_000;
    let ids: Vec<String> = (0..n).map(|i| format!("<m{i}@example.com>")).collect();
    let refs: Vec<String> = (0..n)
        .map(|i| {
            (i - i % 10..i)
                .map(|j| ids[j].as_str())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .collect();
    let subjects: Vec<String> = (0..n).map(|i| format!("Re: topic {}", i / 10)).collect();
    let mails: Vec<Mail<'_>> = (0..n)
        .map(|i| mail(&ids[i], &refs[i], &subjects[i], (n - i) as i64))
        .collect();
    let started = Instant::now();
    let (t, peak) = hostile::peak_alloc(|| thread(&mails, &ThreadLimits::default()).unwrap());
    let took = started.elapsed();
    let walk = check(&mails, &t);
    assert_eq!(t.roots().count(), n / 10);
    assert_eq!(walk.iter().map(|w| w.0).max(), Some(9));
    // Containers (24 bytes) and the ID map's nodes, a few kept arrays, and
    // the Threads themselves: well under 200 bytes a message.
    assert!(peak < n * 200, "{peak} bytes");
    assert!(took.as_secs() < 10, "{took:?}");
}

#[test]
fn a_star_of_replies_re_parents_in_one_step_each() {
    // Every message first appears as a reference with an implied parent,
    // then arrives with its own: each is moved once.
    let n = 50_000;
    let ids: Vec<String> = (0..n).map(|i| format!("<s{i}@x>")).collect();
    let refs: Vec<String> = (0..n)
        .map(|i| format!("<hub@x> {}", ids[(i + 1) % n]))
        .collect();
    let mut mails: Vec<Mail<'_>> = (0..n)
        .map(|i| mail(&ids[i], &refs[i], "", i as i64))
        .collect();
    mails.push(mail("<hub@x>", "", "Hub", -1));
    let started = Instant::now();
    let t = thread(&mails, &ThreadLimits::default()).unwrap();
    check(&mails, &t);
    assert!(started.elapsed().as_secs() < 10);
}

#[test]
fn originals_two_levels_down_in_a_hundred_thousand_are_found_in_one_walk() {
    // Each P's references put S, which names no parent, under C, which is
    // under the missing hub: one empty top over ~10^5 messages, a third of
    // them originals two levels down. That thread holds the earliest
    // original, so R, a reply with no references, joins it and A stays
    // apart.
    let n = 33_000;
    let ids = |c: char| -> Vec<String> { (0..n).map(|i| format!("<{c}{i}@x>")).collect() };
    let (cs, ss, ps) = (ids('c'), ids('s'), ids('p'));
    let refs: Vec<String> = (0..n)
        .map(|i| format!("<hub@x> {} {}", cs[i], ss[i]))
        .collect();
    let mut mails = Vec::with_capacity(3 * n + 2);
    for i in 0..n {
        mails.push(mail(&cs[i], "<hub@x>", "Re: Invoice", 10));
        mails.push(mail(&ss[i], "", "Invoice", 1));
        mails.push(mail(&ps[i], &refs[i], "Re: Invoice", 10));
    }
    mails.push(mail("<a@x>", "", "Invoice", 2));
    mails.push(mail("<r@x>", "", "Re: Invoice", 20));
    let started = Instant::now();
    let (t, peak) = hostile::peak_alloc(|| thread(&mails, &ThreadLimits::default()).unwrap());
    let took = started.elapsed();
    let walk = check(&mails, &t);
    assert_eq!(t.roots().count(), 2);
    assert!(walk.contains(&(0, Some(3 * n))), "A at the top");
    assert!(walk.contains(&(1, Some(3 * n + 1))), "R under the hub");
    assert!(peak < mails.len() * 200, "{peak} bytes");
    assert!(took.as_secs() < 10, "{took:?}");
}
