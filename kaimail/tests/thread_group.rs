//! Grouping by subject in every order of the input: which original a
//! thread holds, which subject an empty top has, and where a reply with no
//! references goes. Each case is threaded in every order, and every order
//! must give the same threads with every message in the same place.

use kaimail::header::message_id;
use kaimail::thread::{Mail, ThreadLimits, Threads, thread};

/// A message: its ID, the IDs it refers to (as a References value), its
/// subject and its date.
const fn mail(
    id: &'static str,
    refs: &'static str,
    subject: &'static str,
    date: i64,
) -> Mail<'static> {
    Mail {
        message_id: id,
        in_reply_to: "",
        references: refs,
        subject,
        date,
    }
}

/// `m` with an In-Reply-To value.
const fn replying(mut m: Mail<'static>, in_reply_to: &'static str) -> Mail<'static> {
    m.in_reply_to = in_reply_to;
    m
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

/// A message's name: its ID, or with none its subject and date.
fn name(m: &Mail<'_>) -> String {
    match message_id(m.message_id) {
        Some(id) => id.to_string(),
        None => format!("{}@{}", m.subject, m.date),
    }
}

/// Each thread's members, and each message's place (`name` at the top,
/// `name in parent`, `-` for an empty container), both sorted: what the
/// threads are, whatever order the input and the siblings are in.
fn result(mails: &[Mail<'_>], t: &Threads) -> (Vec<Vec<String>>, Vec<String>) {
    let mut members: Vec<Vec<String>> = Vec::new();
    let mut places = Vec::new();
    let mut path: Vec<String> = Vec::new();
    for (depth, n) in t.walk() {
        if depth == 0 {
            members.push(Vec::new());
        }
        path.truncate(depth);
        let label = n.message().map_or("-".to_string(), |i| name(&mails[i]));
        if n.message().is_some() {
            members.last_mut().unwrap().push(label.clone());
            places.push(match path.last() {
                Some(parent) => format!("{label} in {parent}"),
                None => label.clone(),
            });
        }
        path.push(label);
    }
    for m in &mut members {
        m.sort();
    }
    members.sort();
    places.sort();
    (members, places)
}

/// Threads every order of `mails`, asserts that each gives the same
/// members and the same places, and returns them.
fn every_order(mails: &[Mail<'_>], lim: &ThreadLimits) -> (Vec<Vec<String>>, Vec<String>) {
    let mut first: Option<(Vec<Vec<String>>, Vec<String>)> = None;
    for order in orders(mails) {
        let got = result(&order, &thread(&order, lim).unwrap());
        let names: Vec<String> = order.iter().map(name).collect();
        match &first {
            None => first = Some(got),
            Some(want) => {
                assert_eq!(got.0, want.0, "members, in order {names:?}");
                assert_eq!(got.1, want.1, "places, in order {names:?}");
            }
        }
    }
    first.unwrap()
}

fn same(mails: &[Mail<'_>]) -> (Vec<Vec<String>>, Vec<String>) {
    every_order(mails, &ThreadLimits::default())
}

/// The message that the one with Message-ID `id` goes under, if any.
fn parent_of(mails: &[Mail<'static>], id: &str) -> Option<Mail<'static>> {
    let t = thread(mails, &ThreadLimits::default()).unwrap();
    let mut path: Vec<Option<usize>> = Vec::new();
    let mut parent = None;
    for (depth, n) in t.walk() {
        path.truncate(depth);
        if n.message().is_some_and(|i| mails[i].message_id == id) {
            parent = path.last().copied().flatten();
        }
        path.push(n.message());
    }
    parent.map(|i| mails[i])
}

/// rc284: two originals, two replies with no references.
const TWO_ORIGINALS: [Mail<'static>; 4] = [
    mail("<a@x>", "", "Invoice", 1),
    mail("<b@x>", "", "Invoice", 2),
    mail("<r@x>", "", "Re: Invoice", 3),
    mail("<s@x>", "", "RE: invoice", 4),
];

/// rc284: X's reference makes B's container before A's.
const MADE_FIRST: [Mail<'static>; 4] = [
    mail("<x@x>", "<b@x>", "Re: Invoice", 9),
    mail("<a@x>", "", "Invoice", 1),
    mail("<b@x>", "", "Invoice", 2),
    mail("<r@x>", "", "Re: Invoice", 3),
];

/// rc284: two originals at one moment, told apart by Message-ID.
const ONE_MOMENT: [Mail<'static>; 3] = [
    mail("<p@x>", "", "Invoice", 1),
    mail("<q@x>", "", "INVOICE", 1),
    mail("<r@x>", "", "Re: invoice", 2),
];

/// rc284: M3's references put M0, which names no parent, under `gone`.
const ORIGINAL_UNDER_EMPTY: [Mail<'static>; 4] = [
    mail("<m0@x>", "", "Invoice", 1),
    mail("<m1@x>", "", "Invoice", 2),
    mail("<m2@x>", "<gone@x>", "Invoice", 3),
    mail("<m3@x>", "<gone@x> <m0@x>", "Re: Invoice", 4),
];

/// rc284: M1 has no mark but names a parent.
const NAMES_A_PARENT: [Mail<'static>; 3] = [
    mail("<m1@x>", "<gone@x>", "Invoice", 2),
    mail("<m2@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<a@x>", "", "Invoice", 1),
];

/// rc284: replies under an empty container, and two originals.
const REPLIES_UNDER_EMPTY: [Mail<'static>; 4] = [
    mail("<r1@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<r2@x>", "<gone@x>", "Re: Invoice", 4),
    mail("<a@x>", "", "Invoice", 1),
    mail("<b@x>", "", "Invoice", 2),
];

/// rc284: with `max_references: 0`, D's In-Reply-To stands in for nothing.
const CUT_REFERENCES: [Mail<'static>; 4] = [
    mail("<a@x>", "", "A", 1),
    mail("<z@x>", "", "Z", 2),
    replying(mail("<d@x>", "<a@x>", "D", 3), "<z@x>"),
    replying(mail("<e@x>", "", "E", 4), "<a@x>"),
];

/// rc287's MEDIUM: Other is the earliest child under `gone`.
const OTHER_EARLIEST: [Mail<'static>; 3] = [
    mail("<m0@x>", "", "Invoice", 1),
    mail("<m1@x>", "<gone@x>", "Other", 1),
    mail("<m2@x>", "<gone@x>", "Re: Invoice", 2),
];

/// rc287 LOW 1: A joins the empty container of M1 and M2, and R names no
/// parent.
const REPLY_AND_EMPTY_TOP: [Mail<'static>; 4] = [
    mail("<m1@x>", "<gone@x>", "Re: Invoice", 2),
    mail("<m2@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<a@x>", "", "Invoice", 1),
    mail("<r@x>", "", "Re: Invoice", 4),
];

/// rc287 LOW 1, as the reader's search found it: the original is M3, and
/// the earliest under `gone` is M2, which names a parent.
const REPLY_AND_EMPTY_TOP_2: [Mail<'static>; 4] = [
    mail("<m0@x>", "", "Re: Invoice", 2),
    mail("<m1@x>", "<gone@x>", "Re: Invoice", 2),
    mail("<m2@x>", "<gone@x>", "Invoice", 1),
    mail("<m3@x>", "", "Invoice", 2),
];

/// rc287 LOW 2: X's references put Other, which names no parent, under
/// `gone` beside C1.
const OTHER_UNDER_EMPTY: [Mail<'static>; 5] = [
    mail("<c1@x>", "<gone@x>", "Re: Invoice", 1),
    mail("<m0@x>", "", "Other", 2),
    mail("<x@x>", "<gone@x> <m0@x>", "Re: Other", 3),
    mail("<a@x>", "", "Invoice", 5),
    mail("<r@x>", "", "Re: Invoice", 6),
];

/// rc287 LOW 3: X's references put M0, which names no parent, under R.
const ORIGINAL_UNDER_REPLY: [Mail<'static>; 4] = [
    mail("<a@x>", "", "Invoice", 1),
    mail("<m0@x>", "", "Invoice", 2),
    mail("<r@x>", "", "Re: Invoice", 3),
    mail("<x@x>", "<r@x> <m0@x>", "Re: Invoice", 4),
];

/// rc287 LOW 3, two levels down: Y's references put M0 under C1, which is
/// under `gone`.
const ORIGINAL_TWO_DOWN: [Mail<'static>; 5] = [
    mail("<a@x>", "", "Invoice", 1),
    mail("<m0@x>", "", "Invoice", 2),
    mail("<c1@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<c2@x>", "<gone@x>", "Re: Invoice", 4),
    mail("<y@x>", "<gone@x> <c1@x> <m0@x>", "Re: Invoice", 5),
];

/// rc287 LOW 4: the earlier original has the later ID.
const ID_SORTS_LATER: [Mail<'static>; 3] = [
    mail("<z@x>", "", "Invoice", 1),
    mail("<a@x>", "", "Invoice", 2),
    mail("<r@x>", "", "Re: Invoice", 3),
];

/// rc287 LOW 4: M1 has no mark and no References, but its In-Reply-To
/// names a parent.
const IN_REPLY_TO_NAMES_A_PARENT: [Mail<'static>; 3] = [
    replying(mail("<m1@x>", "", "Invoice", 2), "<gone@x>"),
    mail("<m2@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<a@x>", "", "Invoice", 1),
];

/// rc287 LOW 4: M0 names no parent, but has a mark.
const MARKED_UNDER_EMPTY: [Mail<'static>; 4] = [
    mail("<m0@x>", "", "Re: Invoice", 2),
    mail("<c@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<x@x>", "<gone@x> <m0@x>", "Re: Invoice", 4),
    mail("<a@x>", "", "Invoice", 1),
];

/// rc287 LOW 5: two originals at one moment, one with no Message-ID.
const NO_ID: [Mail<'static>; 3] = [
    mail("<a@x>", "", "Invoice", 1),
    mail("", "", "Invoice", 1),
    mail("<r@x>", "", "Re: Invoice", 2),
];

/// rc291's MEDIUM: Other and Re: Invoice, with no Message-ID, are at one
/// moment under `gone`.
const NO_ID_CHILDREN: [Mail<'static>; 3] = [
    mail("<m0@x>", "", "Invoice", 1),
    mail("", "<gone@x>", "Other", 5),
    mail("", "<gone@x>", "Re: Invoice", 5),
];

/// rc291's MEDIUM, with one Message-ID used twice.
const DUPLICATE_ID_CHILDREN: [Mail<'static>; 3] = [
    mail("<m0@x>", "", "Invoice", 1),
    mail("<d@x>", "<gone@x>", "Other", 5),
    mail("<d@x>", "<gone@x>", "Re: Invoice", 5),
];

/// rc291's MEDIUM: two originals at one moment with no Message-ID, and
/// one base subject.
const NO_ID_TAGGED: [Mail<'static>; 3] = [
    mail("", "", "Invoice", 1),
    mail("", "", "[list] Invoice", 1),
    mail("<r@x>", "", "Re: Invoice", 2),
];

/// rc291 LOW 2: B and A are at one moment under `gone`.
const SAME_DATE_CHILDREN: [Mail<'static>; 3] = [
    mail("<m0@x>", "", "Invoice", 1),
    mail("<b@x>", "<gone@x>", "Other", 1),
    mail("<a@x>", "<gone@x>", "Re: Invoice", 1),
];

/// rc291 LOW 2: a branch three deep (C1, D1, E1) under `gone`, and Y's
/// references put M0, which names no parent, under C2, the next child.
const DEEP_BRANCH_FIRST: [Mail<'static>; 7] = [
    mail("<a@x>", "", "Invoice", 1),
    mail("<c1@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<d1@x>", "<gone@x> <c1@x>", "Re: Invoice", 4),
    mail("<e1@x>", "<gone@x> <c1@x> <d1@x>", "Re: Invoice", 5),
    mail("<c2@x>", "<gone@x>", "Re: Invoice", 6),
    mail("<m0@x>", "", "Invoice", 2),
    mail("<y@x>", "<gone@x> <c2@x> <m0@x>", "Re: Invoice", 7),
];

/// rc291 LOW 2: Y's references put M0, which names no parent, under D1,
/// under C1, under `gone`.
const THREE_DOWN: [Mail<'static>; 6] = [
    mail("<a@x>", "", "Invoice", 1),
    mail("<m0@x>", "", "Invoice", 2),
    mail("<c1@x>", "<gone@x>", "Re: Invoice", 3),
    mail("<c2@x>", "<gone@x>", "Re: Invoice", 4),
    mail("<d1@x>", "<gone@x> <c1@x>", "Re: Invoice", 5),
    mail("<y@x>", "<gone@x> <c1@x> <d1@x> <m0@x>", "Re: Invoice", 6),
];

#[test]
fn an_empty_top_takes_the_subject_of_its_earliest_child() {
    // Other is the earliest child under `gone`, whichever was linked first:
    // that thread is about Other, and Invoice keeps to itself.
    let (members, places) = same(&OTHER_EARLIEST);
    assert_eq!(members, [vec!["m0@x"], vec!["m1@x", "m2@x"]]);
    assert_eq!(places, ["m0@x", "m1@x in -", "m2@x in -"]);
    // B and A are at one moment: A's lower Message-ID makes `gone` about
    // Invoice, whichever was linked first, and M0 joins it.
    let (members, places) = same(&SAME_DATE_CHILDREN);
    assert_eq!(members, [vec!["a@x", "b@x", "m0@x"]]);
    assert_eq!(places, ["a@x in -", "b@x in -", "m0@x in -"]);
}

#[test]
fn a_reply_with_no_references_goes_under_the_original_not_beside_it() {
    // A goes under `gone`, and R under A, whichever top came first.
    let (members, places) = same(&REPLY_AND_EMPTY_TOP);
    assert_eq!(members, [vec!["a@x", "m1@x", "m2@x", "r@x"]]);
    assert_eq!(places, ["a@x in -", "m1@x in -", "m2@x in -", "r@x in a@x"]);
    let (members, places) = same(&REPLY_AND_EMPTY_TOP_2);
    assert_eq!(members, [vec!["m0@x", "m1@x", "m2@x", "m3@x"]]);
    assert_eq!(
        places,
        ["m0@x in m3@x", "m1@x in -", "m2@x in -", "m3@x in -"]
    );
}

#[test]
fn an_original_of_another_subject_is_none_of_this_one() {
    // `gone` is about Invoice (C1 is its earliest child). Other began a
    // conversation, but not this one: A is the Invoice original, and takes
    // R, and A's thread joins the empty container.
    let (members, places) = same(&OTHER_UNDER_EMPTY);
    assert_eq!(members, [vec!["a@x", "c1@x", "m0@x", "r@x", "x@x"]]);
    assert_eq!(
        places,
        [
            "a@x in -",
            "c1@x in -",
            "m0@x in -",
            "r@x in a@x",
            "x@x in m0@x"
        ]
    );
}

#[test]
fn an_original_anywhere_below_a_top_keeps_its_thread_apart() {
    // Under a reply: R's thread holds M0, an original, so A stays apart.
    let (members, places) = same(&ORIGINAL_UNDER_REPLY);
    assert_eq!(members, [vec!["a@x"], vec!["m0@x", "r@x", "x@x"]]);
    assert_eq!(places, ["a@x", "m0@x in r@x", "r@x", "x@x in m0@x"]);
    // Two levels below an empty container.
    let (members, places) = same(&ORIGINAL_TWO_DOWN);
    assert_eq!(members, [vec!["a@x"], vec!["c1@x", "c2@x", "m0@x", "y@x"]]);
    assert_eq!(
        places,
        [
            "a@x",
            "c1@x in -",
            "c2@x in -",
            "m0@x in c1@x",
            "y@x in m0@x"
        ]
    );
    // Three levels below an empty container.
    let (members, places) = same(&THREE_DOWN);
    assert_eq!(
        members,
        [vec!["a@x"], vec!["c1@x", "c2@x", "d1@x", "m0@x", "y@x"]]
    );
    assert_eq!(
        places,
        [
            "a@x",
            "c1@x in -",
            "c2@x in -",
            "d1@x in c1@x",
            "m0@x in d1@x",
            "y@x in m0@x"
        ]
    );
    // Under the child after a branch three deep: the walk climbs back up
    // from E1 to `gone` to reach C2.
    let (members, places) = same(&DEEP_BRANCH_FIRST);
    assert_eq!(
        members,
        [
            vec!["a@x"],
            vec!["c1@x", "c2@x", "d1@x", "e1@x", "m0@x", "y@x"]
        ]
    );
    assert_eq!(
        places,
        [
            "a@x",
            "c1@x in -",
            "c2@x in -",
            "d1@x in c1@x",
            "e1@x in d1@x",
            "m0@x in c2@x",
            "y@x in m0@x"
        ]
    );
}

#[test]
fn an_original_is_ranked_by_date_and_names_no_parent_and_has_no_mark() {
    // By date before Message-ID: Z is earlier, though its ID sorts later.
    let (members, places) = same(&ID_SORTS_LATER);
    assert_eq!(members, [vec!["a@x"], vec!["r@x", "z@x"]]);
    assert_eq!(places, ["a@x", "r@x in z@x", "z@x"]);
    // M1's In-Reply-To names a parent: a reply, so A joins it.
    let (members, places) = same(&IN_REPLY_TO_NAMES_A_PARENT);
    assert_eq!(members, [vec!["a@x", "m1@x", "m2@x"]]);
    assert_eq!(places, ["a@x in -", "m1@x in -", "m2@x in -"]);
    // M0 has a mark: a reply, so A joins it.
    let (members, places) = same(&MARKED_UNDER_EMPTY);
    assert_eq!(members, [vec!["a@x", "c@x", "m0@x", "x@x"]]);
    assert_eq!(places, ["a@x in -", "c@x in -", "m0@x in -", "x@x in m0@x"]);
}

#[test]
fn a_missing_message_id_ranks_ahead_of_every_id_at_its_date() {
    let (members, places) = same(&NO_ID);
    assert_eq!(members, [vec!["Invoice@1", "r@x"], vec!["a@x"]]);
    assert_eq!(places, ["Invoice@1", "a@x", "r@x in Invoice@1"]);
}

#[test]
fn a_tie_at_one_moment_goes_by_the_headers_not_the_input_order() {
    // Neither original has a Message-ID: the Subject as given decides.
    let (members, places) = same(&NO_ID_TAGGED);
    assert_eq!(
        members,
        [vec!["Invoice@1", "r@x"], vec!["[list] Invoice@1"]]
    );
    assert_eq!(
        places,
        ["Invoice@1", "[list] Invoice@1", "r@x in Invoice@1"]
    );
    // One Subject too: References with no ID decide, and then an
    // In-Reply-To with none.
    let plain = mail("", "", "Invoice", 1);
    let r = mail("<r@x>", "", "Re: Invoice", 2);
    let others = [
        mail("", "(none)", "Invoice", 1),
        replying(mail("", "", "Invoice", 1), "unknown"),
    ];
    for other in others {
        for order in orders(&[plain, other, r]) {
            assert_eq!(parent_of(&order, "<r@x>"), Some(plain), "{order:?}");
        }
    }
}

#[test]
fn every_case_threads_the_same_in_every_order() {
    let cut = ThreadLimits {
        max_references: 0,
        ..ThreadLimits::default()
    };
    let cases: [&[Mail<'_>]; 22] = [
        &TWO_ORIGINALS,
        &MADE_FIRST,
        &ONE_MOMENT,
        &ORIGINAL_UNDER_EMPTY,
        &NAMES_A_PARENT,
        &REPLIES_UNDER_EMPTY,
        &OTHER_EARLIEST,
        &REPLY_AND_EMPTY_TOP,
        &REPLY_AND_EMPTY_TOP_2,
        &OTHER_UNDER_EMPTY,
        &ORIGINAL_UNDER_REPLY,
        &ORIGINAL_TWO_DOWN,
        &ID_SORTS_LATER,
        &IN_REPLY_TO_NAMES_A_PARENT,
        &MARKED_UNDER_EMPTY,
        &NO_ID,
        &NO_ID_CHILDREN,
        &DUPLICATE_ID_CHILDREN,
        &NO_ID_TAGGED,
        &SAME_DATE_CHILDREN,
        &DEEP_BRANCH_FIRST,
        &THREE_DOWN,
    ];
    for mails in cases {
        same(mails);
    }
    let (members, _) = every_order(&CUT_REFERENCES, &cut);
    assert_eq!(members, [vec!["a@x", "e@x"], vec!["d@x"], vec!["z@x"]]);
}
