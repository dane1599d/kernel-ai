//! SubRip read into kaivtt's cues.

use kaivtt::{Error, Kind, Limits, Node, Track, parse_srt};

fn srt(s: &str) -> Track {
    parse_srt(s.as_bytes()).unwrap()
}

fn plain(t: &Track) -> Vec<String> {
    t.cues.iter().map(|c| c.plain()).collect()
}

const TWO: &str =
    "1\n00:00:01,000 --> 00:00:03,500\nHello\nthere\n\n2\n00:01:02,500 --> 00:01:04,000\nBye\n";

#[test]
fn the_ordinary_file() {
    let t = srt(TWO);
    assert_eq!(t.cues.len(), 2);
    assert_eq!(t.skipped, 0);
    let (a, b) = (&t.cues[0], &t.cues[1]);
    assert_eq!((a.id.as_deref(), a.start, a.end), (Some("1"), 1000, 3500));
    assert_eq!(a.plain(), "Hello\nthere");
    assert_eq!(
        (b.id.as_deref(), b.start, b.end),
        (Some("2"), 62_500, 64_000)
    );
    assert_eq!(t.active(2000).count(), 1);
    assert_eq!(t.active(62_500).next().unwrap().plain(), "Bye");
    assert_eq!(t.active(3500).count(), 0, "up to, not at, the end");
    assert!(t.header.is_empty() && t.regions.is_empty() && t.styles.is_empty());
}

#[test]
fn every_line_end_and_a_byte_order_mark() {
    for eol in ["\n", "\r\n", "\r"] {
        let t = srt(&TWO.replace('\n', eol));
        assert_eq!(plain(&t), ["Hello\nthere", "Bye"], "{eol:?}");
    }
    // Mixed, and a blank line that is spaces and tabs.
    let t =
        srt("1\r00:00:01,000 --> 00:00:02,000\r\nA\n \t\r\n2\n00:00:03,000 --> 00:00:04,000\nB");
    assert_eq!(plain(&t), ["A", "B"]);
    let mut b = b"\xEF\xBB\xBF".to_vec();
    b.extend(TWO.as_bytes());
    assert_eq!(parse_srt(&b).unwrap().cues.len(), 2);
    // A BOM in the middle is text.
    let t = srt("1\n00:00:01,000 --> 00:00:02,000\nA\u{feff}B\n");
    assert_eq!(plain(&t), ["A\u{feff}B"]);
    // Nothing, and only blank lines.
    assert!(srt("").cues.is_empty());
    assert!(srt("\n\n\n").cues.is_empty());
    assert_eq!(srt("\n\n \n").skipped, 0);
}

#[test]
fn indexes_are_optional_and_ignored_when_wrong() {
    let t = srt("00:00:01,000 --> 00:00:02,000\nNo index\n");
    assert_eq!((t.cues[0].id.as_deref(), t.skipped), (None, 0));
    let t = srt(
        "abc\n00:00:01,000 --> 00:00:02,000\nWrong index\n\n7\n00:00:03,000 --> 00:00:04,000\nB\n",
    );
    assert_eq!(plain(&t), ["Wrong index", "B"]);
    assert_eq!(t.cues[0].id, None);
    assert_eq!(t.cues[1].id.as_deref(), Some("7"));
    // Out of order or repeated numbers are as they are.
    let t = srt("9\n00:00:01,000 --> 00:00:02,000\nA\n\n9\n00:00:03,000 --> 00:00:04,000\nB\n");
    assert_eq!(
        (t.cues[0].id.as_deref(), t.cues[1].id.as_deref()),
        (Some("9"), Some("9"))
    );
    // A number too long to be an index, and a minus.
    let t = srt("1234567890123456789\n00:00:01,000 --> 00:00:02,000\nA\n");
    assert_eq!(t.cues[0].id, None);
    // An index with no cue after it, and two lines before the timing.
    let t = srt("1\n\n2\n00:00:01,000 --> 00:00:02,000\nA\n");
    assert_eq!((t.cues.len(), t.skipped), (1, 1));
    let t = srt("1\nx\n00:00:01,000 --> 00:00:02,000\nA\n\n2\n00:00:03,000 --> 00:00:04,000\nB\n");
    assert_eq!(plain(&t), ["B"]);
    assert_eq!(t.skipped, 1);
}

#[test]
fn timing_lines() {
    let one = |s: &str| {
        srt(&format!("{s}\nText\n"))
            .cues
            .first()
            .map(|c| (c.start, c.end))
    };
    assert_eq!(one("00:01:02,500 --> 00:01:04,000"), Some((62_500, 64_000)));
    assert_eq!(one("00:01:02.500 --> 00:01:04.000"), Some((62_500, 64_000)));
    assert_eq!(one("00:01:02,500 --> 00:01:04.000"), Some((62_500, 64_000)));
    assert_eq!(one("0:1:2,500 --> 1:2:3,004"), Some((62_500, 3_723_004)));
    assert_eq!(one("00:00:01,000-->00:00:02,000"), Some((1000, 2000)));
    assert_eq!(
        one(" \t00:00:01,000 \t-->\t 00:00:02,000 "),
        Some((1000, 2000))
    );
    assert_eq!(
        one("00:00:01,000 --> 00:00:02,000 X1:100 X2:200 Y1:10 Y2:20"),
        Some((1000, 2000))
    );
    assert_eq!(
        one("99:59:59,999 --> 99:59:59,999"),
        Some((359_999_999, 359_999_999))
    );
    // Refused: hours past 99, minutes or seconds past 59, milliseconds not
    // one to three digits, a missing part, the wrong arrow, a sign.
    for bad in [
        "100:00:00,000 --> 100:00:01,000",
        "00:60:00,000 --> 00:61:00,000",
        "00:00:60,000 --> 00:00:61,000",
        "00:00:01, --> 00:00:02,",
        "00:00:01,0000 --> 00:00:02,0000",
        "00:00:01 --> 00:00:02",
        "00:01,000 --> 00:02,000",
        "00:00:01,000 -> 00:00:02,000",
        "00:00:01,000 ==> 00:00:02,000",
        "00:00:01,000 --> ",
        "--> 00:00:02,000",
        "-00:00:01,000 --> 00:00:02,000",
        "00:00:01,000 --> 00:00:xx,000",
        "٠٠:٠٠:٠١,٠٠٠ --> ٠٠:٠٠:٠٢,٠٠٠",
        "00:00:01;000 --> 00:00:02;000",
    ] {
        let t = srt(&format!("1\n{bad}\nText\n"));
        assert!(t.cues.is_empty(), "{bad}");
        assert_eq!(t.skipped, 1, "{bad}");
    }
    // A timing line of 4 KiB and over is dropped, not read.
    let long = format!("00:00:01,000 --> 00:00:02,000{}", " X".repeat(3000));
    let t = srt(&format!(
        "1\n{long}\nText\n\n2\n00:00:03,000 --> 00:00:04,000\nB\n"
    ));
    assert_eq!(plain(&t), ["B"]);
}

#[test]
fn one_to_three_digits_of_milliseconds_are_a_fraction_of_a_second() {
    let one = |s: &str| {
        srt(&format!("{s}\nText\n"))
            .cues
            .first()
            .map(|c| (c.start, c.end))
    };
    assert_eq!(one("00:01:02,5 --> 00:01:04,05"), Some((62_500, 64_050)));
    assert_eq!(one("00:01:02,50 --> 00:01:04.5"), Some((62_500, 64_500)));
    assert_eq!(one("00:01:02,500 --> 00:01:04,005"), Some((62_500, 64_005)));
    assert_eq!(one("00:00:01,9 --> 00:00:02,99"), Some((1900, 2990)));
    assert_eq!(one("00:00:01,0000 --> 00:00:02,000"), None);
    assert_eq!(one("00:00:01, --> 00:00:02,000"), None);
}

#[test]
fn a_cr_cr_lf_is_one_line_end() {
    let t = srt(&TWO.replace('\n', "\r\r\n"));
    assert_eq!(plain(&t), ["Hello\nthere", "Bye"]);
    assert_eq!(t.skipped, 0);
}

#[test]
fn nul_in_cue_text_is_the_replacement_character() {
    let t = srt("1\n00:00:01,000 --> 00:00:02,000\nab\0cd\n\0\n");
    assert_eq!(plain(&t), ["ab\u{fffd}cd\n\u{fffd}"]);
}

#[test]
fn an_end_before_the_start_is_kept_and_never_shows() {
    let t = srt(
        "1\n00:00:05,000 --> 00:00:02,000\nBackwards\n\n2\n00:00:03,000 --> 00:00:03,000\nEmpty span\n",
    );
    assert_eq!(t.cues.len(), 2);
    assert_eq!((t.cues[0].start, t.cues[0].end), (5000, 2000));
    for ms in [0u64, 2000, 3000, 3500, 5000, 6000, u64::MAX] {
        assert_eq!(t.active(ms).count(), 0, "{ms}");
    }
}

#[test]
fn a_cue_with_no_text_is_dropped() {
    let t = srt(
        "1\n00:00:01,000 --> 00:00:02,000\n\n2\n00:00:03,000 --> 00:00:04,000\n \t \n3\n00:00:05,000 --> 00:00:06,000\nReal\n",
    );
    assert_eq!(plain(&t), ["Real"]);
    assert_eq!(t.skipped, 2);
    // At the end of the file.
    let t = srt("1\n00:00:01,000 --> 00:00:02,000");
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
    let t = srt("1\n00:00:01,000 --> 00:00:02,000\n<i></i>\n<font color=\"red\"></font>\n");
    assert_eq!((t.cues.len(), t.skipped), (0, 1), "only tags is no text");
    let t = srt("1\n");
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
}

fn kinds(nodes: &[Node]) -> String {
    nodes
        .iter()
        .map(|n| match n {
            Node::Text(t) => t.clone(),
            Node::Element { kind, children, .. } => {
                let k = match kind {
                    Kind::Bold => 'b',
                    Kind::Italic => 'i',
                    Kind::Underline => 'u',
                    _ => '?',
                };
                format!("[{k}:{}]", kinds(children))
            }
            Node::Timestamp(_) => "@".into(),
        })
        .collect()
}

fn markup(text: &str) -> String {
    let t = srt(&format!("1\n00:00:01,000 --> 00:00:02,000\n{text}\n"));
    assert_eq!(t.cues.len(), 1, "{text:?}");
    kinds(&t.cues[0].text)
}

#[test]
fn bold_italic_and_underline_are_spans_and_the_rest_of_the_tags_go() {
    assert_eq!(markup("plain"), "plain");
    assert_eq!(markup("<b>bold</b>"), "[b:bold]");
    assert_eq!(markup("a <i>it</i> b <u>un</u> c"), "a [i:it] b [u:un] c");
    assert_eq!(markup("<B>x</B><I>y</I><U>z</U>"), "[b:x][i:y][u:z]");
    assert_eq!(markup("<b><i>both</i></b>"), "[b:[i:both]]");
    assert_eq!(markup("<b>one\ntwo</b>"), "[b:one\ntwo]");
    // A `<` and a space is not a tag; an end tag with space inside is one.
    assert_eq!(markup("< b >x</ b >"), "< b >x");
    assert_eq!(markup("<b >x</b >"), "[b:x]");
}

#[test]
fn other_tags_are_dropped_and_what_is_not_a_tag_stays() {
    assert_eq!(
        markup("<font color=\"#ff0000\">red</font> text"),
        "red text"
    );
    assert_eq!(markup("<font color=\"red\"><i>x</i></font>"), "[i:x]");
    assert_eq!(markup("a<br>b<br/>c<BR />d"), "a\nb\nc\nd");
    assert_eq!(markup("<c.yellow>x</c><v Bob>y</v><ruby>z</ruby>"), "xyz");
    assert_eq!(markup("1 < 2 and 3 > 2"), "1 < 2 and 3 > 2");
    assert_eq!(markup("<3 you"), "<3 you");
    assert_eq!(markup("<> and <"), "<> and <");
    assert_eq!(markup("a <b without end"), "a <b without end");
    assert_eq!(
        markup("<i x>italic?</i>"),
        "[i:italic?]",
        "an attribute does not stop <i> being one"
    );
    assert_eq!(markup("<b class=x>y</b >z"), "[b:y]z");
    assert_eq!(markup("<u\tid=1>y</u>"), "[u:y]");
    assert_eq!(markup("<ix>no</ix>"), "no", "ix is not i");
    assert_eq!(
        markup("a <b without end\nand 3 > 2"),
        "a <b without end\nand 3 > 2",
        "no swallowing across a line end"
    );
    assert_eq!(markup("<b <i>x</i>"), "<b [i:x]", "nor across a `<`");
    assert_eq!(
        markup("&amp; {\\an8}text"),
        "&amp; {\\an8}text",
        "nothing else is read"
    );
}

#[test]
fn tags_left_open_and_tags_that_do_not_match() {
    assert_eq!(markup("<b>open"), "[b:open]");
    assert_eq!(markup("<b><i>open"), "[b:[i:open]]");
    assert_eq!(markup("x</i>y"), "xy", "an end tag for what is not open");
    assert_eq!(markup("<b>x</i>y</b>"), "[b:xy]");
    assert_eq!(markup("<b><i>x</b>y</i>"), "[b:[i:x]]y");
    assert_eq!(markup("<i>a</i></i>b"), "[i:a]b");
    assert_eq!(markup("<b></b>text"), "[b:]text");
}

#[test]
fn a_missing_blank_line_between_cues() {
    let t = srt(
        "1\n00:00:01,000 --> 00:00:02,000\nA\n2\n00:00:03,000 --> 00:00:04,000\nB\n3\n00:00:05,000 --> 00:00:06,000\nC\n",
    );
    assert_eq!(plain(&t), ["A", "B", "C"]);
    assert_eq!(
        t.cues.iter().map(|c| c.id.as_deref()).collect::<Vec<_>>(),
        [Some("1"), Some("2"), Some("3")]
    );
    // Without indexes the text before a timing line stays with its cue.
    let t = srt("00:00:01,000 --> 00:00:02,000\nA\nline two\n00:00:03,000 --> 00:00:04,000\nB\n");
    assert_eq!(plain(&t), ["A\nline two", "B"]);
}

#[test]
fn bytes_that_are_not_utf8_are_refused_whole() {
    assert_eq!(
        parse_srt(b"1\n00:00:01,000 --> 00:00:02,000\n\xff\xfe\n"),
        Err(Error::BadUtf8)
    );
    assert_eq!(
        parse_srt(b"1\n00:00:01,000 --> 00:00:02,000\ncaf\xe9\n"),
        Err(Error::BadUtf8),
        "Latin-1"
    );
    assert_eq!(
        parse_srt(b"1\n00:00:01,000 --> 00:00:02,000\n\xe2\x82"),
        Err(Error::BadUtf8),
        "cut short"
    );
    assert_eq!(parse_srt(b"\xc0\xaf"), Err(Error::BadUtf8));
    assert!(parse_srt(b"\xff\xfe1\x00").is_err(), "UTF-16");
    assert_eq!(
        plain(&srt("1\n00:00:01,000 --> 00:00:02,000\ncafé 日本語 🎬\n")),
        ["café 日本語 🎬"]
    );
}

#[test]
fn a_hundred_thousand_cues_and_not_one_more() {
    let cue = |i: usize| format!("{i}\n00:00:00,000 --> 00:00:01,000\nx\n\n");
    let mut s = String::new();
    for i in 0..100_000 {
        s.push_str(&cue(i + 1));
    }
    let t = parse_srt(s.as_bytes()).unwrap();
    assert_eq!(t.cues.len(), 100_000);
    s.push_str(&cue(100_001));
    assert_eq!(parse_srt(s.as_bytes()), Err(Error::TooBig("cues")));
}

#[test]
fn the_ceilings_of_kaivtt_hold() {
    let lim = Limits {
        max_input: 100,
        ..Limits::default()
    };
    assert_eq!(
        Track::parse_srt(&[b'x'; 101], &lim),
        Err(Error::TooBig("input"))
    );
    assert!(Track::parse_srt(&[b'\n'; 100], &lim).is_ok());
    // A cue over its text ceiling is dropped and counted, the rest read.
    let lim = Limits {
        max_cue: 20,
        ..Limits::default()
    };
    let t = Track::parse_srt(
        b"1\n00:00:01,000 --> 00:00:02,000\nthis text is longer than twenty bytes\n\n2\n00:00:03,000 --> 00:00:04,000\nshort\n",
        &lim,
    )
    .unwrap();
    assert_eq!((plain(&t), t.skipped), (vec!["short".to_string()], 1));
    let lim = Limits {
        max_cues: 1,
        ..Limits::default()
    };
    assert_eq!(
        Track::parse_srt(TWO.as_bytes(), &lim),
        Err(Error::TooBig("cues"))
    );
    let lim = Limits {
        max_nodes: 1,
        ..Limits::default()
    };
    assert_eq!(
        Track::parse_srt(TWO.as_bytes(), &lim),
        Err(Error::TooBig("nodes"))
    );
    // Nesting is held to max_depth: further tags are dropped.
    let deep = format!(
        "1\n00:00:01,000 --> 00:00:02,000\n{}x\n",
        "<i>".repeat(10_000)
    );
    let lim = Limits {
        max_depth: 4,
        ..Limits::default()
    };
    let t = Track::parse_srt(deep.as_bytes(), &lim).unwrap();
    let mut depth = 0;
    let mut n = &t.cues[0].text;
    while let Some(Node::Element { children, .. }) = n.first() {
        depth += 1;
        n = children;
    }
    assert_eq!(depth, 4);
    assert_eq!(t.cues[0].plain(), "x");
    assert_eq!(parse_srt(deep.as_bytes()).unwrap().cues.len(), 1);
    let flood = format!(
        "1\n00:00:01,000 --> 00:00:02,000\n{}\n",
        "<b>x</b>".repeat(300_000)
    );
    let big = Limits {
        max_cue: 1 << 24,
        ..Limits::default()
    };
    assert_eq!(
        Track::parse_srt(flood.as_bytes(), &big),
        Err(Error::TooBig("nodes"))
    );
    // At the default cue ceiling it is one dropped cue.
    let t = parse_srt(flood.as_bytes()).unwrap();
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
}

#[test]
fn unclosed_tags_are_read_in_linear_time() {
    // A cue of `<a` (no `>`), and of `<a<a...<a>`. The old tag scan read to
    // the end of the cue for every `<`: at the 64 KiB default `max_cue` that
    // is only ~60 ms (memchr is fast), so the cue is raised to 1 MiB, where
    // the old scan is ~250G byte steps. Linear, it is well under a second.
    let lim = Limits {
        max_cue: 2 << 20,
        max_input: 4 << 20,
        ..Limits::default()
    };
    for n in [32_000, 512 * 1024] {
        for body in ["<a".repeat(n), format!("{}>", "<a".repeat(n))] {
            let s = format!("1\n00:00:01,000 --> 00:00:02,000\n{body}\n");
            let t0 = std::time::Instant::now();
            let t = Track::parse_srt(s.as_bytes(), &lim).unwrap();
            let took = t0.elapsed();
            assert_eq!(t.cues.len(), 1);
            assert!(took.as_secs_f64() < 1.0, "{n}: took {took:?}");
            eprintln!("{n} x <a took {took:?}");
        }
    }
}
