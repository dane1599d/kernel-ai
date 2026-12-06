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
        "00:00.000 --> 00:00.000\nx", // end not after start
        "00:02.000 --> 00:01.000\nx", // end before start
        "00:60.000 --> 01:01.000\nx", // minutes past 59
        "00:00.000 --> 00:61.000\nx", // seconds past 59
        "00:00:60.000 --> 00:01:00.000\nx",
        "00:00.000 --> 60:00:00.00\nx", // milliseconds not three digits
        "00:00.00 --> 00:01.000\nx",
        "00:00.0000 --> 00:01.000\nx",
        "0:00.000 --> 00:01.000\nx", // minutes not two digits
        "00:0.000 --> 00:01.000\nx",
        "1:00:00.000 --> 2:00:00.000\nx", // hours of one digit
        "00:00.000-->00:01.000\nx",       // no space around the arrow
        "00:00.000 -->00:01.000\nx",
        "00:00.000 -> 00:01.000\nx",
        "00:00.000 --- 00:01.000\nx",
        "00:00.000 --> \nx",
        "--> 00:01.000\nx",
        "-->\nx",
        "00:00,000 --> 00:01,000\nx",
        "00:00.000 --> 9999999999:00:00.000\nx", // ten digits of hours
        "00:00.000 --> ::\nx",
        "garbage\nmore garbage\nx",
        "id\nnot a timing\nx",
    ];
    for b in bad {
        let (n, skipped) = cues(b);
        assert_eq!((n, skipped), (0, 1), "{b:?}");
    }
    // The good one after a bad one is still read.
    let (n, skipped) = cues(&format!("00:02.000 --> 00:01.000\nbad\n\n{CUE}"));
    assert_eq!((n, skipped), (1, 1));
    // Large but fine.
    let t = parse("WEBVTT\n\n999999999:59:59.999 --> 999999999:59:59.999\nx\n\n999999999:00:00.000 --> 999999999:59:59.999\ny\n").unwrap();
    assert_eq!((t.cues.len(), t.skipped), (1, 1));
    assert_eq!(
        t.cues[0].end,
        ((999_999_999u64 * 60 + 59) * 60 + 59) * 1000 + 999
    );
}

#[test]
fn nesting_past_the_cap_is_refused() {
    let file = |text: &str| format!("WEBVTT\n\n00:00.000 --> 00:01.000\n{text}\n");
    let d = Limits::default().max_depth;
    let open = |n: usize| "<i>".repeat(n);
    assert!(kaivtt::parse(file(&open(d)).as_bytes()).is_ok());
    assert_eq!(
        kaivtt::parse(file(&open(d + 1)).as_bytes()),
        Err(Error::TooDeep)
    );
    // Whatever the caller asks, the cap is 256.
    let wide = Limits {
        max_depth: usize::MAX,
        ..Limits::default()
    };
    assert!(Track::parse(file(&open(256)).as_bytes(), &wide).is_ok());
    assert_eq!(
        Track::parse(file(&open(257)).as_bytes(), &wide),
        Err(Error::TooDeep)
    );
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
        ..Limits::default()
    };
    let parse = |t: &str| Track::parse(t.as_bytes(), &limits);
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
    assert!(parse("WEBVTT\n\n00:00.000 --> 00:01.000\n0123456789\n").is_ok());
    assert_eq!(
        parse("WEBVTT\n\n00:00.000 --> 00:01.000\n01234567890\n"),
        Err(Error::TooBig("cue text"))
    );
    assert_eq!(
        parse("WEBVTT\n\n00:00.000 --> 00:01.000\n12345\n12345\n"),
        Err(Error::TooBig("cue text"))
    );
    assert_eq!(
        parse("WEBVTT\n\n01234567890\n00:00.000 --> 00:01.000\nx\n"),
        Err(Error::TooBig("cue id"))
    );
    assert_eq!(
        parse("WEBVTT\n\nSTYLE\n012345678901234567890\n"),
        Err(Error::TooBig("block"))
    );
    assert_eq!(
        parse("WEBVTT\n0123456789012345678\n01234\n\n"),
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
}

#[test]
fn odd_blocks() {
    // A cue's id may not hold the arrow; it starts its own block.
    let t = parse("WEBVTT\n\nid --> id\n00:00.000 --> 00:01.000\nx\n").unwrap();
    assert_eq!(t.cues.len(), 0);
    assert_eq!(t.skipped, 1);
    // Only blank lines, and lines that are only spaces.
    let t = parse("WEBVTT\n\n\n\n   \n\n").unwrap();
    assert_eq!((t.cues.len(), t.skipped), (0, 1));
    // STYLE with a timing line inside is not a style.
    let t = parse("WEBVTT\n\nSTYLE\n00:00.000 --> 00:01.000\nx\n").unwrap();
    assert_eq!((t.styles.len(), t.cues.len()), (0, 1));
    // REGION and STYLE words only count alone.
    let t = parse("WEBVTT\n\nREGIONS\nid:x\n\nSTYLE x\ny\n").unwrap();
    assert_eq!((t.regions.len(), t.styles.len(), t.skipped), (0, 0, 2));
    // A huge setting list.
    let many = " a:b".repeat(10_000);
    let t = parse(&format!("WEBVTT\n\n00:00.000 --> 00:01.000{many}\nx\n")).unwrap();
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
            for c in &t.cues {
                assert!(c.start < c.end);
            }
        }
    }
    assert!(oks > 15_000 && cues > 500, "{oks} {cues}");
}
