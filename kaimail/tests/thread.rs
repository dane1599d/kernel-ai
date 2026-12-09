//! Threading as JWZ's algorithm does it: parents from References and
//! In-Reply-To, empty containers for missing parents and their pruning,
//! grouping by base subject, and a stable order by date.

use kaimail::Limits;
use kaimail::header::{message_id, msg_ids, parse_block};
use kaimail::thread::{Mail, Report, ThreadLimits, Threads, base_subject, thread};

/// A message: its ID, the IDs it refers to (as a References value), its
/// subject and its date.
fn mail<'a>(id: &'a str, refs: &'a str, subject: &'a str, date: i64) -> Mail<'a> {
    Mail {
        message_id: id,
        in_reply_to: "",
        references: refs,
        subject,
        date,
    }
}

fn run(mails: &[Mail<'_>]) -> Threads {
    thread(mails, &ThreadLimits::default()).unwrap()
}

/// Each node as `depth label`: the message's subject and date, or `-` for an
/// empty container.
fn outline(mails: &[Mail<'_>], t: &Threads) -> Vec<String> {
    t.walk()
        .map(|(depth, n)| {
            let label = match n.message() {
                Some(i) => format!("{}@{}", mails[i].subject, mails[i].date),
                None => "-".into(),
            };
            format!("{depth} {label}")
        })
        .collect()
}

/// Every order of `items`.
fn orders<T: Copy>(items: &[T]) -> Vec<Vec<T>> {
    if items.len() < 2 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..items.len() {
        let mut rest = items.to_vec();
        let first = rest.remove(i);
        for mut order in orders(&rest) {
            order.insert(0, first);
            out.push(order);
        }
    }
    out
}

fn ids<'a>(mails: &[Mail<'a>]) -> Vec<&'a str> {
    mails.iter().map(|m| m.message_id).collect()
}

/// Each node as `label` at the top or `label in parent`, sorted: the
/// threads' shape, whatever order siblings at one moment are in.
fn shape(mails: &[Mail<'_>], t: &Threads) -> Vec<String> {
    let mut path: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for (depth, n) in t.walk() {
        let label = match n.message() {
            Some(i) => format!("{}@{}", mails[i].subject, mails[i].date),
            None => "-".into(),
        };
        path.truncate(depth);
        out.push(match path.last() {
            Some(parent) => format!("{label} in {parent}"),
            None => label.clone(),
        });
        path.push(label);
    }
    out.sort();
    out
}

#[test]
fn message_ids_are_read_from_their_brackets() {
    assert_eq!(message_id("<a@b>"), Some("a@b"));
    assert_eq!(message_id("  <a@b> (comment) <c@d>"), Some("a@b"));
    assert_eq!(
        message_id("a@b"),
        Some("a@b"),
        "bare, as some software writes it"
    );
    for bad in [
        "",
        "   ",
        "<>",
        "no-at-sign",
        "a b@c",
        "<a b@c>",
        "<a@b",
        "a@b>",
    ] {
        assert_eq!(message_id(bad), None, "{bad:?}");
    }
    let (ids, cut) = msg_ids("<1@x> junk <2@x>(c)<bad id> <3@x>\t<4@x", 10);
    assert_eq!((ids, cut), (vec!["1@x", "2@x", "3@x"], 0));
    let (ids, cut) = msg_ids("<1@x> <2@x> <3@x> <4@x>", 2);
    assert_eq!((ids, cut), (vec!["3@x", "4@x"], 2), "the nearest are kept");
    assert_eq!(msg_ids("<<a@x>> <b@x>", 10).0, ["a@x", "b@x"]);
}

#[test]
fn replies_hang_under_what_they_reply_to() {
    let mails = [
        mail("<a@x>", "", "Plan", 10),
        mail("<c@x>", "<a@x> <b@x>", "Re: Plan", 30),
        mail("<b@x>", "<a@x>", "Re: Plan", 20),
        mail("<d@x>", "<a@x>", "Re: Plan", 25),
        mail("<z@x>", "", "Other", 5),
    ];
    let t = run(&mails);
    assert_eq!(
        outline(&mails, &t),
        [
            "0 Other@5",
            "0 Plan@10",
            "1 Re: Plan@20",
            "2 Re: Plan@30",
            "1 Re: Plan@25"
        ]
    );
    assert_eq!(t.report(), Report::default());
}

#[test]
fn in_reply_to_is_used_only_when_references_has_no_id() {
    let mut a = mail("<a@x>", "", "A", 1);
    let mut b = mail("<b@x>", "", "B", 2);
    b.in_reply_to = "<a@x> (sent by a@x)";
    let mut c = mail("<c@x>", "<a@x>", "C", 3);
    c.in_reply_to = "<b@x>";
    a.in_reply_to = "";
    let mails = [a, b, c];
    // C's References names its parent; its In-Reply-To is not added on.
    assert_eq!(outline(&mails, &run(&mails)), ["0 A@1", "1 B@2", "1 C@3"]);
    // Added on, it would put Z's thread under A's.
    let z = mail("<z@x>", "", "Z", 4);
    let mut d = mail("<d@x>", "<a@x>", "D", 5);
    d.in_reply_to = "<z@x>";
    let mails = [a, z, d];
    assert_eq!(outline(&mails, &run(&mails)), ["0 A@1", "1 D@5", "0 Z@4"]);
    // A References with no ID in it counts as none.
    let mut e = mail("<e@x>", "junk <not an id>", "E", 6);
    e.in_reply_to = "<b@x>";
    let mails = [a, b, e];
    assert_eq!(outline(&mails, &run(&mails)), ["0 A@1", "1 B@2", "2 E@6"]);
}

#[test]
fn in_reply_to_is_not_used_when_every_reference_was_cut() {
    let lim = ThreadLimits {
        max_references: 0,
        ..ThreadLimits::default()
    };
    let a = mail("<a@x>", "", "A", 1);
    let z = mail("<z@x>", "", "Z", 2);
    // D's References had an ID, so its In-Reply-To stands in for nothing.
    let mut d = mail("<d@x>", "<a@x>", "D", 3);
    d.in_reply_to = "<z@x>";
    // E's had none, so its In-Reply-To is still used.
    let mut e = mail("<e@x>", "", "E", 4);
    e.in_reply_to = "<a@x>";
    for mails in orders(&[a, z, d, e]) {
        let t = thread(&mails, &lim).unwrap();
        assert_eq!(
            outline(&mails, &t),
            ["0 A@1", "1 E@4", "0 Z@2", "0 D@3"],
            "{:?}",
            ids(&mails)
        );
        assert_eq!(t.report().references_cut, 1);
    }
}

#[test]
fn a_missing_parent_holds_its_replies_together() {
    let mails = [
        mail("<b@x>", "<gone@x>", "Q", 2),
        mail("<c@x>", "<gone@x>", "W", 1),
    ];
    assert_eq!(outline(&mails, &run(&mails)), ["0 -", "1 W@1", "1 Q@2"]);
    // A missing parent of one reply goes, and the reply is at the top.
    let mails = [mail("<b@x>", "<gone@x>", "Q", 2)];
    assert_eq!(outline(&mails, &run(&mails)), ["0 Q@2"]);
    // A missing middle goes, and its child moves up to where it was.
    let mails = [
        mail("<a@x>", "", "A", 1),
        mail("<c@x>", "<a@x> <gone@x>", "C", 3),
        mail("<d@x>", "<a@x>", "D", 2),
    ];
    assert_eq!(outline(&mails, &run(&mails)), ["0 A@1", "1 D@2", "1 C@3"]);
}

#[test]
fn a_message_s_own_references_set_its_parent() {
    // c's references say b's parent is a; b's own say x.
    let mails = [
        mail("<x@x>", "", "X", 1),
        mail("<a@x>", "", "A", 2),
        mail("<c@x>", "<a@x> <b@x>", "C", 4),
        mail("<b@x>", "<x@x>", "B", 3),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        ["0 X@1", "1 B@3", "2 C@4", "0 A@2"]
    );
}

#[test]
fn base_subjects_strip_every_reply_and_list_mark() {
    let cases = [
        ("Hello", "Hello", false),
        ("Re: Hello", "Hello", true),
        ("RE:Hello", "Hello", true),
        ("Re: Re: Re: [list] Fwd: Hello", "Hello", true),
        ("[list] Re: Hello", "Hello", true),
        ("Re[2]: Hello", "Hello", true),
        ("Re(3) : Hello", "Hello", true),
        ("AW: SV: WG: Fw: FWD: Hello", "Hello", true),
        ("Hello (fwd)", "Hello", true),
        ("  Hello   there  ", "Hello there", false),
        ("Re: [a][b]   Fwd:Re:  x   y ", "x y", true),
        ("Regarding: Hello", "Regarding: Hello", false),
        ("Re Hello", "Re Hello", false),
        ("[not closed Hello", "[not closed Hello", false),
        ("=?UTF-8?Q?Re=3A_Gr=C3=BC=C3=9Fe?=", "Grüße", true),
        ("Re:", "", true),
    ];
    for (raw, base, reply) in cases {
        assert_eq!(base_subject(raw), (base.to_string(), reply), "{raw:?}");
    }
}

#[test]
fn base_subjects_of_wide_characters_are_cut_between_them() {
    let cases = [
        ("日本語です", "日本語です", false),
        ("Grüße!", "Grüße!", false),
        ("Re: Grüße! (fwd)", "Grüße!", true),
        ("Fwd: 日本語 (FWD) (fwd)", "日本語", true),
        ("日(fwd)", "日", true),
        ("日fwd)", "日fwd)", false),
        ("😀d)", "😀d)", false),
        ("x\u{3000}(fwd)", "x", true),
        ("[日本] Re: 件名", "件名", true),
        ("Re[日]: x", "Re[日]: x", false),
        ("Ré: x", "Ré: x", false),
        ("Re：x", "Re：x", false),
    ];
    for (raw, base, reply) in cases {
        assert_eq!(base_subject(raw), (base.to_string(), reply), "{raw:?}");
    }
}

#[test]
fn wide_subjects_group_like_any_other() {
    let mails = [
        mail("<a@x>", "", "日本語です", 1),
        mail("<b@x>", "", "Grüße!", 2),
        mail("<c@x>", "", "Re: 日本語です", 3),
        mail("<d@x>", "", "Grüße! (fwd)", 4),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        [
            "0 日本語です@1",
            "1 Re: 日本語です@3",
            "0 Grüße!@2",
            "1 Grüße! (fwd)@4"
        ]
    );
}

#[test]
fn threads_with_one_base_subject_are_put_together() {
    // A reply with no references goes under the original.
    let mails = [
        mail("<a@x>", "", "Lunch?", 1),
        mail("<b@x>", "", "Re: lunch?", 2),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        ["0 Lunch?@1", "1 Re: lunch?@2"]
    );
    // Two replies with no original share an empty container.
    let mails = [
        mail("<a@x>", "", "Re: Lunch", 2),
        mail("<b@x>", "", "Fwd: Lunch", 1),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        ["0 -", "1 Fwd: Lunch@1", "1 Re: Lunch@2"]
    );
    // Two originals with the same subject stay apart: unrelated mail
    // ("Invoice", "Weekly digest") shares subjects.
    let mails = [mail("<a@x>", "", "Lunch", 2), mail("<b@x>", "", "Lunch", 1)];
    assert_eq!(outline(&mails, &run(&mails)), ["0 Lunch@1", "0 Lunch@2"]);
    // An empty container takes the others with its subject.
    let mails = [
        mail("<b@x>", "<gone@x>", "Re: Lunch", 3),
        mail("<c@x>", "<gone@x>", "Re: Lunch", 4),
        mail("<d@x>", "", "[team] Re: Lunch", 2),
        mail("<e@x>", "", "Re: Dinner", 1),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        [
            "0 Re: Dinner@1",
            "0 -",
            "1 [team] Re: Lunch@2",
            "1 Re: Lunch@3",
            "1 Re: Lunch@4"
        ]
    );
    // An empty base subject groups nothing.
    let mails = [mail("<a@x>", "", "Re:", 1), mail("<b@x>", "", "", 2)];
    assert_eq!(outline(&mails, &run(&mails)), ["0 Re:@1", "0 @2"]);
}

#[test]
fn a_thread_takes_one_original_of_a_subject_in_any_order() {
    // A reply with no references goes under the earliest original only, in
    // every order of the input.
    let a = mail("<a@x>", "", "Invoice", 1);
    let b = mail("<b@x>", "", "Invoice", 2);
    let r = mail("<r@x>", "", "Re: Invoice", 3);
    let s = mail("<s@x>", "", "RE: invoice", 4);
    for mails in orders(&[a, b, r, s]) {
        assert_eq!(
            outline(&mails, &run(&mails)),
            [
                "0 Invoice@1",
                "1 Re: Invoice@3",
                "1 RE: invoice@4",
                "0 Invoice@2"
            ],
            "{:?}",
            ids(&mails)
        );
    }
    // Replies under an empty container take one original, the earliest,
    // and the other stays apart.
    let r1 = mail("<r1@x>", "<gone@x>", "Re: Invoice", 3);
    let r2 = mail("<r2@x>", "<gone@x>", "Re: Invoice", 4);
    for mails in orders(&[r1, r2, a, b]) {
        assert_eq!(
            outline(&mails, &run(&mails)),
            [
                "0 -",
                "1 Invoice@1",
                "1 Re: Invoice@3",
                "1 Re: Invoice@4",
                "0 Invoice@2"
            ],
            "{:?}",
            ids(&mails)
        );
    }
}

#[test]
fn the_earliest_original_takes_the_replies_whichever_container_came_first() {
    // X's reference makes B's container before A's, in some orders before
    // A is even seen; A is still the earlier original.
    let x = mail("<x@x>", "<b@x>", "Re: Invoice", 9);
    let a = mail("<a@x>", "", "Invoice", 1);
    let b = mail("<b@x>", "", "Invoice", 2);
    let r = mail("<r@x>", "", "Re: Invoice", 3);
    for mails in orders(&[x, a, b, r]) {
        assert_eq!(
            outline(&mails, &run(&mails)),
            [
                "0 Invoice@1",
                "1 Re: Invoice@3",
                "0 Invoice@2",
                "1 Re: Invoice@9"
            ],
            "{:?}",
            ids(&mails)
        );
    }
    // Two originals at one moment: the lower Message-ID takes the reply.
    let p = mail("<p@x>", "", "Invoice", 1);
    let q = mail("<q@x>", "", "INVOICE", 1);
    let r = mail("<r@x>", "", "Re: invoice", 2);
    for mails in orders(&[q, p, r]) {
        assert_eq!(
            shape(&mails, &run(&mails)),
            ["INVOICE@1", "Invoice@1", "Re: invoice@2 in Invoice@1"],
            "{:?}",
            ids(&mails)
        );
    }
}

#[test]
fn an_empty_container_holds_an_original_when_a_child_names_no_parent() {
    // M3's references put M0, which names no parent, under the missing
    // `gone` beside M2: that thread has its original, and M1 stays apart.
    let m0 = mail("<m0@x>", "", "Invoice", 1);
    let m1 = mail("<m1@x>", "", "Invoice", 2);
    let m2 = mail("<m2@x>", "<gone@x>", "Invoice", 3);
    let m3 = mail("<m3@x>", "<gone@x> <m0@x>", "Re: Invoice", 4);
    for mails in orders(&[m0, m1, m2, m3]) {
        assert_eq!(
            outline(&mails, &run(&mails)),
            [
                "0 -",
                "1 Invoice@1",
                "2 Re: Invoice@4",
                "1 Invoice@3",
                "0 Invoice@2"
            ],
            "{:?}",
            ids(&mails)
        );
    }
}

#[test]
fn an_empty_container_is_no_original_for_its_child_s_subject_alone() {
    // M1 has no mark, but it names a parent: a reply, so A joins them.
    let m1 = mail("<m1@x>", "<gone@x>", "Invoice", 2);
    let m2 = mail("<m2@x>", "<gone@x>", "Re: Invoice", 3);
    let a = mail("<a@x>", "", "Invoice", 1);
    for mails in orders(&[m1, m2, a]) {
        assert_eq!(
            outline(&mails, &run(&mails)),
            ["0 -", "1 Invoice@1", "1 Invoice@2", "1 Re: Invoice@3"],
            "{:?}",
            ids(&mails)
        );
    }
}

#[test]
fn order_is_by_date_then_by_input_and_stable() {
    let mails = [
        mail("<a@x>", "", "T", 5),
        mail("<b@x>", "<a@x>", "b", 7),
        mail("<c@x>", "<a@x>", "c", 7),
        mail("<d@x>", "<a@x>", "d", 6),
        mail("<e@x>", "", "U", 5),
        mail("<f@x>", "", "V", -1),
    ];
    let first = outline(&mails, &run(&mails));
    assert_eq!(
        first,
        ["0 V@-1", "0 T@5", "1 d@6", "1 b@7", "1 c@7", "0 U@5"]
    );
    assert_eq!(outline(&mails, &run(&mails)), first);
}

#[test]
fn mail_reads_its_fields_from_headers() {
    let raw = b"Message-ID: <a@x>\r\nIn-Reply-To: <p@x>\r\nReferences: <o@x>\r\n <p@x>\r\nSubject: Re: hi\r\n\r\n";
    let (h, _) = parse_block(raw, &Limits::default()).unwrap();
    let m = Mail::from_headers(&h, 9);
    assert_eq!(
        m,
        Mail {
            message_id: "<a@x>",
            in_reply_to: "<p@x>",
            references: "<o@x> <p@x>",
            subject: "Re: hi",
            date: 9
        }
    );
    let none = parse_block(b"From: a@x\r\n\r\n", &Limits::default())
        .unwrap()
        .0;
    assert_eq!(Mail::from_headers(&none, 0), Mail::default());
}

#[test]
fn children_and_roots_agree_with_the_walk() {
    let mails = [
        mail("<a@x>", "", "A", 1),
        mail("<b@x>", "<a@x>", "B", 2),
        mail("<c@x>", "<a@x> <b@x>", "C", 3),
        mail("<d@x>", "", "D", 4),
    ];
    let t = run(&mails);
    let roots: Vec<_> = t.roots().map(|n| n.message()).collect();
    assert_eq!(roots, [Some(0), Some(3)]);
    let a = t.roots().next().unwrap();
    let b = a.children().next().unwrap();
    assert_eq!(b.message(), Some(1));
    assert_eq!(
        b.children().map(|n| n.message()).collect::<Vec<_>>(),
        [Some(2)]
    );
}

#[test]
fn a_later_original_joins_the_empty_container_of_its_replies_once() {
    // The empty container comes first, holding replies; the original comes
    // later with the same subject, and is taken in, once.
    let mails = [
        mail("<b@x>", "<gone@x>", "Re: Lunch", 1),
        mail("<c@x>", "<gone@x>", "Re: Lunch", 2),
        mail("<d@x>", "", "Lunch", 3),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        ["0 -", "1 Re: Lunch@1", "1 Re: Lunch@2", "1 Lunch@3"]
    );
}

#[test]
fn an_original_after_its_reply_still_takes_it() {
    let mails = [
        mail("<b@x>", "", "Re: Lunch", 1),
        mail("<a@x>", "", "Lunch", 2),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        ["0 Lunch@2", "1 Re: Lunch@1"]
    );
}

#[test]
fn many_ties_keep_their_input_order() {
    let ids: Vec<String> = (0..50).map(|i| format!("<r{i}@x>")).collect();
    let subjects: Vec<String> = (0..50).map(|i| format!("r{i}")).collect();
    let mut mails = vec![mail("<a@x>", "", "A", 0)];
    // Fifty replies at one moment, given in reverse name order.
    for i in (0..50).rev() {
        mails.push(mail(&ids[i], "<a@x>", &subjects[i], 7));
    }
    let got = outline(&mails, &run(&mails));
    let want: Vec<String> = std::iter::once("0 A@0".to_string())
        .chain((0..50).rev().map(|i| format!("1 r{i}@7")))
        .collect();
    assert_eq!(got, want);
}

#[test]
fn an_empty_container_left_with_no_children_goes() {
    // M's references put p and q between A and M; q then arrives with its
    // own parent, A, and leaves p empty and childless.
    let mails = [
        mail("<a@x>", "", "A", 1),
        mail("<m@x>", "<a@x> <p@x> <q@x>", "M", 3),
        mail("<q@x>", "<a@x>", "Q", 2),
    ];
    assert_eq!(outline(&mails, &run(&mails)), ["0 A@1", "1 Q@2", "2 M@3"]);
}

#[test]
fn an_empty_container_sorts_as_its_first_child() {
    let mails = [
        mail("<z@x>", "", "Z", 5),
        mail("<b@x>", "<gone@x>", "B", 3),
        mail("<c@x>", "<gone@x>", "C", 1),
    ];
    assert_eq!(
        outline(&mails, &run(&mails)),
        ["0 -", "1 C@1", "1 B@3", "0 Z@5"]
    );
}

#[test]
fn a_tie_goes_to_the_earlier_message_whatever_was_seen_first() {
    // B is seen first, as X's reference, so its container comes before A's;
    // A and B are at one moment, and A comes first in the input.
    let mails = [
        mail("<x@x>", "<b@x>", "X", 9),
        mail("<a@x>", "", "A", 7),
        mail("<b@x>", "", "B", 7),
    ];
    assert_eq!(outline(&mails, &run(&mails)), ["0 A@7", "0 B@7", "1 X@9"]);
}

#[test]
fn a_message_keeps_the_parent_others_gave_it_when_its_own_give_none() {
    // X's references put M under A, and M has none of its own.
    let mails = [
        mail("<a@x>", "", "A", 1),
        mail("<x@x>", "<a@x> <m@x>", "X", 3),
        mail("<m@x>", "", "M", 2),
    ];
    let t = run(&mails);
    assert_eq!(outline(&mails, &t), ["0 A@1", "1 M@2", "2 X@3"]);
    assert_eq!(t.report(), Report::default());
    // M's own would close a loop (X is its child), so it is refused, and M
    // stays where X's put it.
    let mails = [
        mail("<a@x>", "", "A", 1),
        mail("<x@x>", "<a@x> <m@x>", "X", 3),
        mail("<m@x>", "<x@x>", "M", 2),
    ];
    let t = run(&mails);
    assert_eq!(outline(&mails, &t), ["0 A@1", "1 M@2", "2 X@3"]);
    assert_eq!(t.report().loops, 1);
}
