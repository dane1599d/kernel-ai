//! Input meant to hurt: each is handled as the spec says or refused, and
//! none panics.

use kaivtt::*;

fn parse(text: &str) -> Result<Track, Error> {
    kaivtt::parse(text.as_bytes())
}

const CUE: &str = "00:00.000 --> 00:01.000\nx\n";

#[test]
fn a_missing_or_wrong_header() {
    for bad in [
        "",
        "\n",
        "\n\nWEBVTT\n",
        "webvtt\n",
        "WEBVTT2\n",
        "WEBVTTX\n\n",
        " WEBVTT\n",
        "WEB\n",
        "00:00.000 --> 00:01.000\nx\n",
        "WEBVT\n",
        "WEBVTT\u{a0}x\n",
        "# WEBVTT\n",
        "\u{feff}\u{feff}WEBVTT\n",
    ] {
        assert_eq!(parse(bad), Err(Error::BadHeader), "{bad:?}");
    }
    for good in [
        "WEBVTT",
        "WEBVTT\n",
        "WEBVTT\r\n",
        "WEBVTT title",
        "WEBVTT\ttitle\n",
        "\u{feff}WEBVTT\n",
        "WEBVTT\rx",
    ] {
        assert!(parse(good).is_ok(), "{good:?}");
    }
}

fn cues(text: &str) -> (usize, usize) {
    let t = parse(&format!("WEBVTT\n\n{text}")).unwrap();
    (t.cues.len(), t.skipped)
}

#[test]
fn malformed_timings_are_dropped_and_counted() {
    let bad = [
        "00:60.000 --> 01:01.000\nx", // seconds past 59
        "00:00.000 --> 00:61.000\nx",
        "00:00:60.000 --> 00:01:00.000\nx",
        "00:00:00.000 --> 00:60:00.000\nx", // minutes past 59 with hours
        "00:00.000 --> 60:00:00.00\nx",     // milliseconds not three digits
        "00:00.00 --> 00:01.000\nx",
        "00:00.0000 --> 00:01.000\nx",
        "100:00.000 --> 100:01.000\nx", // hours need minutes and seconds
        "0:00.000 --> 00:01.000\nx",    // one digit first: hours, then no minutes
        "00:0.000 --> 00:01.000\nx",
        "00:00.000 -> 00:01.000\nx",
        "00:00.000 --- 00:01.000\nx",
        "00:00.000 --> \nx",
        "--> 00:01.000\nx",
        "-->\nx",
        "00:00,000 --> 00:01,000\nx",
        "00:00.000 --> 9999999999:00:00.000\nx", // ten significant digits of hours
        "00:00.000 --> ::\nx",
        "00:00.000 --> +0:00:01.000\nx",
        "garbage\nmore garbage\nx",
        "id\nnot a timing\nx",
    ];
    for b in bad {
        let (n, skipped) = cues(b);
        assert_eq!((n, skipped), (0, 1), "{b:?}");
    }
    // The spec's parser takes these.
    let good = [
        ("1:00:00.000 --> 2:00:00.000", 3_600_000, 7_200_000),
        ("00:00.000-->00:01.000", 0, 1000),
        ("00:00.000 -->00:01.000", 0, 1000),
        ("00:00.000--> 00:01.000", 0, 1000),
        ("  \t00:00.000 --> 00:01.000", 0, 1000),
        ("00:00.000\t-->\t00:01.000", 0, 1000),
        ("00:00.000 --> 00:01.000x", 0, 1000),
        (
            "0000000000000000:00:00.000 --> 0000000000000000:00:01.000",
            0,
            1000,
        ),
        ("100:00:00.000 --> 100:00:01.000", 360_000_000, 360_001_000),
    ];
    for (line, start, end) in good {
        let t = parse(&format!("WEBVTT\n\n{line}\nx\n")).unwrap();
        assert_eq!((t.cues.len(), t.skipped), (1, 0), "{line:?}");
        assert_eq!((t.cues[0].start, t.cues[0].end), (start, end), "{line:?}");
    }
    // The good one after a bad one is still read.
    let (n, skipped) = cues(&format!("00:0.000 --> 00:01.000\nbad\n\n{CUE}"));
    assert_eq!((n, skipped), (1, 1));
    // An end at or before the start is kept, as the spec has it, and never active.
    let t = parse("WEBVTT\n\n00:01.000 --> 00:01.000\na\n00:02.000 --> 00:03.000\nb\n\n00:09.000 --> 00:08.000\nc\n").unwrap();
    assert_eq!((t.cues.len(), t.skipped), (3, 0));
    assert_eq!(t.cues[1].plain(), "b");
    assert_eq!(t.active(1000).count(), 0);
    assert_eq!(t.active(2500).count(), 1);
    assert_eq!(t.active(8500).count(), 0);
    // A bad timing line ends at the next timing line, not only at a blank one.
    let t = parse("WEBVTT\n\n00:0.000 --> 00:01.000\na\n00:02.000 --> 00:03.000\nb\n").unwrap();
    assert_eq!((t.cues.len(), t.skipped), (1, 1));
    assert_eq!(t.cues[0].plain(), "b");
    // Large but fine.
    let t = parse("WEBVTT\n\n999999999:59:59.999 --> 999999999:59:59.999\nx\n").unwrap();
    assert_eq!(
        t.cues[0].end,
        ((999_999_999u64 * 60 + 59) * 60 + 59) * 1000 + 999
    );
}

#[test]
fn nesting_past_the_cap_drops_the_cue() {
    let file = |text: &str| format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{text}\n");
    let d = Limits::default().max_depth;
    let open = |n: usize| "<i>".repeat(n);
    let one = |text: String, limits: &Limits| {
        let t = Track::parse(file(&text).as_bytes(), limits).unwrap();
        (t.cues.len(), t.skipped)
    };
    let limits = Limits::default();
    assert_eq!(one(open(d), &limits), (1, 0));
    assert_eq!(one(open(d + 1), &limits), (0, 1));
    // The cue after it is still read.
    let two = format!("{}\n\n00:02.000 --> 00:03.000\nok", open(d + 1));
    let t = Track::parse(file(&two).as_bytes(), &limits).unwrap();
    assert_eq!((t.cues.len(), t.skipped), (1, 1));
    // Whatever the caller asks, the cap is 256.
    let wide = Limits {
        max_depth: usize::MAX,
        ..Limits::default()
    };
    assert_eq!(one(open(256), &wide), (1, 0));
    assert_eq!(one(open(257), &wide), (0, 1));
    // Deep and then dropped: no stack, no panic.
    let deep = format!("{}{}", open(256), "</i>".repeat(256));
    let t = Track::parse(file(&deep).as_bytes(), &wide).unwrap();
    drop(t);
}

#[test]
fn nul_and_bad_utf8() {
    let t = kaivtt::parse(b"WEBVTT\n\n00:00.000 --> 00:01.000\na\0b\n\0\n").unwrap();
    assert_eq!(t.cues[0].plain(), "a\u{fffd}b\n\u{fffd}");
    let t = kaivtt::parse(b"WEBVTT\0\n").unwrap_err();
    assert_eq!(t, Error::BadHeader);
    for bad in [
        &b"WEBVTT\n\n00:00.000 --> 00:01.000\n\xff\n"[..],
        b"WEBVTT\n\n00:00.000 --> 00:01.000\n\xc3\n",
        b"\xff\xfeW\0E\0B\0V\0T\0T\0",
        b"WEBVTT\n\xed\xa0\x80\n",
        b"WEBVTT\n\xf4\x90\x80\x80\n",
        b"WEBVTT\n\xc0\xaf\n",
    ] {
        assert_eq!(kaivtt::parse(bad), Err(Error::BadUtf8), "{bad:?}");
    }
}

#[test]
fn ceilings_on_cues_and_lengths() {
    let limits = Limits {
        max_cues: 3,
        max_cue: 10,
        max_block: 20,
        max_blocks: 2,
        max_timing: 40,
        ..Limits::default()
    };
    let parse = |t: &str| Track::parse(t.as_bytes(), &limits);
    let counts = |t: &str| parse(t).map(|t| (t.cues.len(), t.skipped));
    let cue = |n: usize| format!("00:0{n}.000 --> 00:0{n}.500\nx\n\n");
    assert!(parse(&format!("WEBVTT\n\n{}{}{}", cue(1), cue(2), cue(3))).is_ok());
    assert_eq!(
        parse(&format!(
            "WEBVTT\n\n{}{}{}{}",
            cue(1),
            cue(2),
            cue(3),
            cue(4)
        )),
        Err(Error::TooBig("cues"))
    );
    // Per cue: dropped and counted, the rest read.
    assert_eq!(
        counts("WEBVTT\n\n00:00.000 --> 00:01.000\n0123456789\n"),
        Ok((1, 0))
    );
    assert_eq!(
        counts("WEBVTT\n\n00:00.000 --> 00:01.000\n01234567890\n"),
        Ok((0, 1))
    );
    assert_eq!(
        counts("WEBVTT\n\n00:00.000 --> 00:01.000\n12345\n12345\n"),
        Ok((0, 1))
    );
    assert_eq!(
        counts("WEBVTT\n\n01234567890\n00:00.000 --> 00:01.000\nx\n"),
        Ok((0, 1))
    );
    assert_eq!(
        counts(&format!(
            "WEBVTT\n\n00:00.000 --> 00:01.000 {}\nx\n",
            "a:b ".repeat(20)
        )),
        Ok((0, 1))
    );
    assert_eq!(
        counts(&format!(
            "WEBVTT\n\n00:00.000 --> 00:01.000 {}\nx\n\n{}",
            "a:b ".repeat(20),
            cue(1)
        )),
        Ok((1, 1))
    );
    // Whole file.
    assert_eq!(
        parse("WEBVTT\n\nSTYLE\n012345678901234567890\n"),
        Err(Error::TooBig("block"))
    );
    assert_eq!(
        parse("WEBVTT\n0123456789012345678\n01234\n\n"),
        Err(Error::TooBig("header"))
    );
    assert_eq!(
        parse(&format!("WEBVTT {}\n", "x".repeat(100))),
        Err(Error::TooBig("header"))
    );
    assert_eq!(
        parse(&format!("WEBVTT {}\nabc\n", "x".repeat(18))),
        Err(Error::TooBig("header"))
    );
    assert_eq!(
        parse("WEBVTT\n\nSTYLE\na\n\nSTYLE\nb\n\nREGION\nc\n"),
        Err(Error::TooBig("blocks"))
    );
    assert_eq!(
        Track::parse(
            b"WEBVTT\n\n00:00.000 --> 00:01.000\nx\n",
            &Limits {
                max_input: 10,
                ..Limits::default()
            }
        ),
        Err(Error::TooBig("input"))
    );
    // Nodes in all the cues together.
    let few = Limits {
        max_nodes: 5,
        ..Limits::default()
    };
    let nodes = |n: usize| {
        format!(
            "WEBVTT\n\n00:00.000 --> 00:01.000\n{}\n",
            "<b>x</b>".repeat(n)
        )
    };
    assert!(Track::parse(nodes(2).as_bytes(), &few).is_ok());
    assert_eq!(
        Track::parse(nodes(3).as_bytes(), &few),
        Err(Error::TooBig("cue text nodes"))
    );
    let two_cues = format!(
        "{}\n{}",
        nodes(2),
        "00:02.000 --> 00:03.000\n<i>a</i><i>b</i>\n"
    );
    assert_eq!(
        Track::parse(two_cues.as_bytes(), &few),
        Err(Error::TooBig("cue text nodes"))
    );
}

#[test]
fn odd_blocks() {
    // A line with the arrow that is not a timing is dropped; the next arrow
    // line starts the real cue.
    let t = parse("WEBVTT\n\nid --> id\n00:00.000 --> 00:01.000\nx\n").unwrap();
    assert_eq!((t.cues.len(), t.skipped), (1, 1));
    assert_eq!(t.cues[0].id, None);
    // Only blank lines, and lines that are only spaces.
    let t = parse("WEBVTT\n\n\n\n   \n\n").unwrap();
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
    // STYLE or REGION straight before a timing line is a cue with that id.
    let t = parse(
        "WEBVTT\n\nSTYLE\n00:00.000 --> 00:01.000\nx\n\nREGION\n00:01.000 --> 00:02.000\ny\n",
    )
    .unwrap();
    assert_eq!((t.styles.len(), t.regions.len(), t.cues.len()), (0, 0, 2));
    assert_eq!(t.cues[0].id.as_deref(), Some("STYLE"));
    assert_eq!(t.cues[1].id.as_deref(), Some("REGION"));
    // A style with a timing line further in keeps the lines before it, and
    // the timing line starts a cue.
    let t = parse("WEBVTT\n\nSTYLE\na: b\nc: d\n00:00.000 --> 00:01.000\nx\n").unwrap();
    assert_eq!(t.styles, ["a: b\nc: d"]);
    assert_eq!((t.cues.len(), t.skipped), (1, 0));
    // REGION and STYLE words only count alone.
    let t = parse("WEBVTT\n\nREGIONS\nid:x\n\nSTYLE x\ny\n").unwrap();
    assert_eq!((t.regions.len(), t.styles.len(), t.skipped), (0, 0, 2));
    // A long setting list is past the timing line's ceiling: the cue is dropped.
    let many = " a:b".repeat(10_000);
    let t = parse(&format!("WEBVTT\n\n00:00.000 --> 00:01.000{many}\nx\n")).unwrap();
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
    let some = " a:b".repeat(500);
    let t = parse(&format!("WEBVTT\n\n00:00.000 --> 00:01.000{some}\nx\n")).unwrap();
    assert_eq!(t.cues[0].settings, Settings::default());
}

/// Every prefix and every damaged byte of a rich file: a track or a named
/// error, never a panic.
#[test]
fn every_prefix_and_every_damage() {
    let good = "\u{feff}WEBVTT - a title\nKind: captions\n\nREGION\nid:r\nwidth:40%\n\nSTYLE\n::cue { color: red }\n\nNOTE x\n\nintro\n00:00:01.000 --> 00:00:02.500 vertical:rl line:-1,end position:35%,center size:80% align:right region:r\n<v.loud Bob>Hi &amp; <c.a.b>bye</c> <i>x<00:01.500>y</i> &#x1F600; <ruby>漢<rt>kan</rt></ruby>\n\n2\n01:02:03.004 --> 01:02:04.000\nsecond\r\nthird\n";
    assert!(kaivtt::parse(good.as_bytes()).is_ok());
    for end in 0..=good.len() {
        if good.is_char_boundary(end) {
            let _ = kaivtt::parse(&good.as_bytes()[..end]);
        }
    }
    let swaps = b"0123456789:.<>/&;#x -\n\r\0\xff\xc3\xe2%,";
    let bytes = good.as_bytes();
    for at in 0..bytes.len() {
        for s in swaps {
            let mut damaged = bytes.to_vec();
            damaged[at] = *s;
            let _ = kaivtt::parse(&damaged);
        }
    }
}

#[test]
fn short_strings_of_the_syntax() {
    let pieces = [
        "WEBVTT",
        "00:00.000 --> 00:01.000",
        "00:02.000 --> 00:05.000 line:1",
        "\n",
        "\n\n",
        "\r\n",
        " ",
        "00:00.000",
        "00:01.000",
        "01:02:03.004",
        "-->",
        "id",
        "NOTE",
        "REGION",
        "STYLE",
        "<i>",
        "</i>",
        "<v x>",
        "<c.a>",
        "<ruby>",
        "<rt>",
        "</ruby>",
        "<00:01.000>",
        "&amp;",
        "&#x;",
        "&",
        "<",
        ">",
        "line:1",
        "align:end",
        "x:y",
        ":",
    ];
    let mut state = 0x2545_f491_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let (mut oks, mut cues) = (0, 0);
    for _ in 0..20_000 {
        let mut text = String::from("WEBVTT\n\n");
        for _ in 0..1 + next() % 24 {
            text.push_str(pieces[(next() % pieces.len() as u64) as usize]);
        }
        if let Ok(t) = kaivtt::parse(text.as_bytes()) {
            oks += 1;
            cues += t.cues.len();
        }
    }
    assert!(oks > 15_000 && cues > 500, "{oks} {cues}");
}

#[test]
fn a_dropped_cue_still_ends_the_regions_and_styles() {
    let limits = Limits {
        max_depth: 2,
        ..Limits::default()
    };
    let t = Track::parse(
        b"WEBVTT\n\nREGION\nid:a\n\n00:00.000 --> 00:01.000\n<i><i><i>x\n\nSTYLE\nlate\n\nREGION\nid:b\n\n00:01.000 --> 00:02.000\nok\n",
        &limits,
    )
    .unwrap();
    assert_eq!(t.regions, ["id:a"]);
    assert!(t.styles.is_empty());
    assert_eq!(t.cues.len(), 1);
    // The deep cue, the late style and the late region.
    assert_eq!(t.skipped, 3);
}

#[test]
fn a_deep_cue_is_dropped_even_when_the_nodes_run_out_first() {
    let limits = Limits {
        max_nodes: 4,
        max_depth: 3,
        ..Limits::default()
    };
    let file = "WEBVTT\n\n00:00.000 --> 00:01.000\n<b>x</b>\n\n\
                00:01.000 --> 00:02.000\n<i><i><i><i>deep\n\n\
                00:02.000 --> 00:03.000\n<b>y</b>\n";
    let t = Track::parse(file.as_bytes(), &limits).unwrap();
    assert_eq!((t.cues.len(), t.skipped), (2, 1));
    // The same cue within budget but not deep is fatal, not dropped.
    let flat = "WEBVTT\n\n00:00.000 --> 00:01.000\n<b>x</b>\n\n\
                00:01.000 --> 00:02.000\n<b>a</b><b>b</b><b>c</b>\n";
    assert_eq!(
        Track::parse(flat.as_bytes(), &limits),
        Err(Error::TooBig("cue text nodes"))
    );
}

#[test]
fn form_feed_is_white_space() {
    let t = parse(
        "WEBVTT\u{c}title\n\n00:00.000\u{c}-->\u{c}00:01.000\u{c}align:end\u{c}size:50%\nx\n",
    )
    .unwrap();
    assert_eq!(t.header, "title");
    assert_eq!(t.cues.len(), 1);
    let s = &t.cues[0].settings;
    assert_eq!((s.align, s.size), (Align::End, Percent(50_000)));
    let t = parse("WEBVTT\n\nREGION\u{c}\nid:r\n").unwrap();
    assert_eq!(t.regions, ["id:r"]);
}
