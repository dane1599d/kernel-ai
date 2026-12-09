use kainotify::{Badge, Centre, Error, MAX_BODY, MAX_TITLE, Post};

fn post(c: &mut Centre, title: &str, body: &str) -> Result<(String, String), Error> {
    c.post(Badge::new("app").unwrap(), Post { title, body }, 0)?;
    let e = c.held().last().unwrap();
    Ok((e.title.clone(), e.body.clone()))
}

/// Both ends of every range textsafe says draws nothing, and the characters
/// just outside, which stay.
#[test]
fn what_draws_nothing_goes_at_both_ends_of_each_range() {
    let ranges: &[(u32, u32)] = &[
        (0x00AD, 0x00AD),
        (0x034F, 0x034F),
        (0x061C, 0x061C),
        (0x0600, 0x0605),
        (0x06DD, 0x06DD),
        (0x070F, 0x070F),
        (0x0890, 0x0891),
        (0x08E2, 0x08E2),
        (0x115F, 0x1160),
        (0x17B4, 0x17B5),
        (0x180B, 0x180F),
        (0x200B, 0x200F),
        (0x2028, 0x202E),
        (0x2060, 0x206F),
        (0x3164, 0x3164),
        (0xFE00, 0xFE0F),
        (0xFEFF, 0xFEFF),
        (0xFFA0, 0xFFA0),
        (0xFFF0, 0xFFFB),
        (0x13430, 0x1343F),
        (0x1BCA0, 0x1BCA3),
        (0x1D173, 0x1D17A),
        (0xE0000, 0xE0FFF),
    ];
    for &(lo, hi) in ranges {
        for cp in [lo, hi] {
            let Some(ch) = char::from_u32(cp) else {
                continue;
            };
            let mut c = Centre::new();
            let (t, b) = post(&mut c, &format!("a{ch}b"), &format!("c{ch}d")).unwrap();
            // The two line separators are breaks in a body, as the arms ahead of the list say.
            let want = if cp == 0x2028 || cp == 0x2029 {
                ("a b", "c\nd")
            } else {
                ("ab", "cd")
            };
            assert_eq!((t.as_str(), b.as_str()), want, "U+{cp:04X}");
            // A title of only that is refused.
            let mut c = Centre::new();
            assert_eq!(
                post(&mut c, &format!("{ch}{ch}"), "body"),
                Err(Error::Title),
                "U+{cp:04X}"
            );
        }
    }
    let mut c = Centre::new();
    assert_eq!(post(&mut c, "\u{200B}", ""), Err(Error::Title));
    assert_eq!(post(&mut c, "\u{3164}", ""), Err(Error::Title));
    assert_eq!(post(&mut c, "\u{E0041}\u{E0042}", ""), Err(Error::Title));
    // Tag characters after a visible title carry nothing.
    let (t, _) = post(&mut c, "Kai\u{E0073}\u{E0065}\u{E0063}", "").unwrap();
    assert_eq!(t, "Kai");
}

#[test]
fn body_line_breaks_and_tabs_survive_and_u2028_is_a_break() {
    let mut c = Centre::new();
    let (_, b) = post(
        &mut c,
        "t",
        "a\tb\u{2028}c\u{2029}d\r\ne\rf\u{85}g\u{202E}h",
    )
    .unwrap();
    assert_eq!(b, "a\tb\nc\nd\ne\nf\ng".to_string() + "h");
}

#[test]
fn a_body_keeps_few_lines() {
    let mut c = Centre::new();
    let (_, b) = post(&mut c, "t", &"\n".repeat(1000)).unwrap();
    assert!(
        b.matches('\n').count() < kainotify::MAX_LINES,
        "{}",
        b.len()
    );
    let (_, b) = post(&mut c, "t", &"x\n".repeat(1000)).unwrap();
    assert_eq!(b.lines().count(), kainotify::MAX_LINES);
}

#[test]
fn combining_marks_are_held_to_a_few_a_base_and_need_a_base() {
    let mut c = Centre::new();
    let marks = "\u{0301}".repeat(79);
    let (t, _) = post(&mut c, &format!("a{marks}b{marks}"), "").unwrap();
    assert_eq!(t.chars().count(), 2 * (1 + kainotify::MAX_MARKS));
    assert_eq!(post(&mut c, &marks, ""), Err(Error::Title));
    let (t, _) = post(&mut c, &format!("{marks}x"), "").unwrap();
    assert_eq!(t, "x");
    let (_, b) = post(&mut c, "t", &format!("e{marks}\nf{marks}")).unwrap();
    assert_eq!(b.chars().count(), 2 * (1 + kainotify::MAX_MARKS) + 1);
}

#[test]
fn input_scanned_is_bounded_whatever_is_dropped() {
    let mut c = Centre::new();
    // A megabyte of nothing, then a title: the title is past what is looked at.
    let junk = "\u{202E}".repeat(1 << 20);
    assert_eq!(post(&mut c, &format!("{junk}Real"), ""), Err(Error::Title));
    let (t, b) = post(&mut c, "ok", &format!("{junk}real")).unwrap();
    assert_eq!((t.as_str(), b.as_str()), ("ok", ""));
    // Newlines in a title are dropped and counted toward the bound too.
    assert_eq!(
        post(&mut c, &format!("{}x", "\n".repeat(1 << 20)), ""),
        Err(Error::Title)
    );
    // Up to the bound still reads.
    let (t, _) = post(&mut c, &format!("{}x", "\n".repeat(MAX_TITLE)), "").unwrap();
    assert_eq!(t, "x");
    let (_, b) = post(&mut c, "t", &"é".repeat(MAX_BODY * 2)).unwrap();
    assert_eq!(b.chars().count(), MAX_BODY);
}

#[test]
fn marks_of_other_scripts_count_and_a_break_leaves_nothing_to_attach_to() {
    // One centre a post: five posts in a window is the rate.
    let fresh = || Centre::new();
    // Hebrew, Arabic, Devanagari and Thai marks are held to the same few.
    for (base, mk) in [
        ('\u{05D0}', '\u{05B0}'),
        ('\u{0628}', '\u{064E}'),
        ('\u{0915}', '\u{0951}'),
        ('\u{0E01}', '\u{0E48}'),
    ] {
        let t = format!("{base}{}", mk.to_string().repeat(50));
        let (t, _) = post(&mut fresh(), &t, "").unwrap();
        assert_eq!(t.chars().count(), 1 + kainotify::MAX_MARKS, "{base}");
    }
    // A mark after a line break or a tab has no base, in a body.
    let (_, b) = post(&mut fresh(), "t", "a\n\u{0301}b\t\u{0301}c").unwrap();
    assert_eq!(b, "a\nb\tc");
    // In a title a break or tab is one space, never first, never two.
    let (t, _) = post(&mut fresh(), "\n\ta\t\n\u{0301}b\n", "").unwrap();
    assert_eq!(t, "a b ");
}

#[test]
fn a_dropped_character_does_not_come_between_a_cr_and_its_lf() {
    let (_, b) = post(&mut Centre::new(), "t", "a\r\u{200B}\nb\r\r\nc").unwrap();
    assert_eq!(b, "a\nb\n\nc");
}
