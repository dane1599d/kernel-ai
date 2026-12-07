//! Files that lie: each is a named error or a refused entry.

use kaiplaylist::*;

fn l() -> Limits {
    Limits::default()
}

fn m3u(src: &[u8]) -> Result<Playlist, Error> {
    read_m3u(src, "base", Encoding::Utf8, &l())
}

fn pls(src: &str) -> Result<Playlist, Error> {
    read_pls(src.as_bytes(), "base", Encoding::Utf8, &l())
}

fn cue(src: &str) -> Result<CueSheet, Error> {
    read_cue(src.as_bytes(), "base", Encoding::Utf8, &l())
}

const T: &str = "FILE a.wav WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n";

#[test]
fn paths_that_escape_or_lie() {
    let cases: &[(&[u8], Refusal)] = &[
        (b"../x.mp3", Refusal::Escapes),
        (b"a/../b.mp3", Refusal::Escapes),
        (b"a/b/..", Refusal::Escapes),
        (b"./../x", Refusal::Escapes),
        (b"/etc/passwd", Refusal::Absolute),
        (b"//server/share", Refusal::Absolute),
        (b"C:\\Music\\a.mp3", Refusal::DriveLetter),
        (b"c:/Music/a.mp3", Refusal::DriveLetter),
        (b"z:a.mp3", Refusal::DriveLetter),
        (b"a\\b.mp3", Refusal::Backslash),
        (b"..\\x", Refusal::Backslash),
        (b"\\\\server\\share", Refusal::Backslash),
        (b"a\0b.mp3", Refusal::Control),
        (b"a\x1bb.mp3", Refusal::Control),
        (b"file:///etc/passwd", Refusal::Scheme),
        (b"FILE:x", Refusal::Scheme),
        (b"javascript:alert(1)", Refusal::Scheme),
        (b"JavaScript:alert(1)", Refusal::Scheme),
        (b"data:text/plain,x", Refusal::Scheme),
        (b"ftp://h/x", Refusal::Scheme),
        (b"AC:DC/x.mp3", Refusal::Scheme),
        (b"http:/x", Refusal::Host),
        (b"http:x", Refusal::Host),
        (b"http://", Refusal::Host),
        (b"https:///x", Refusal::Host),
        (b"http://?q", Refusal::Host),
        (b"http://h\\x", Refusal::Backslash),
        (b"http://h/\x07", Refusal::Control),
        (b"http://user@host/x", Refusal::Host),
        (b"https://user:pw@host/x", Refusal::Host),
        (b"http://@host/x", Refusal::Host),
        (b"http://host@/x", Refusal::Host),
        (b"http://a@b@c/x", Refusal::Host),
        (b".", Refusal::Empty),
        (b"./", Refusal::Empty),
        (b"././.", Refusal::Empty),
    ];
    for (line, why) in cases {
        // Between two good lines, which are kept.
        let mut src = b"one.mp3\n".to_vec();
        src.extend(*line);
        src.extend(b"\ntwo.mp3\n");
        let p = m3u(&src).unwrap();
        assert_eq!(p.entries.len(), 2, "{line:?}");
        assert_eq!(p.refused, [Refused { line: 2, why: *why }], "{line:?}");
    }
}

#[test]
fn percent_escapes_are_names() {
    let p = m3u(b"%2e%2e/x\n..%2fx\n").unwrap();
    assert_eq!(p.entries.len(), 2);
    assert_eq!(
        p.entries[0].location,
        Location::Local("base/%2e%2e/x".into())
    );
}

#[test]
fn paths_too_long() {
    let long = "a".repeat(4097);
    let p = m3u(long.as_bytes()).unwrap();
    assert_eq!(p.refused[0].why, Refusal::TooLong);
    // Long once resolved against the folder.
    let base = "b".repeat(4000);
    let name = "c".repeat(200);
    let p = read_m3u(name.as_bytes(), &base, Encoding::Utf8, &l()).unwrap();
    assert_eq!(p.refused[0].why, Refusal::TooLong);
    // A URL too.
    let url = format!("http://h/{}", "a".repeat(5000));
    assert_eq!(
        m3u(url.as_bytes()).unwrap().refused[0].why,
        Refusal::TooLong
    );
}

#[test]
fn the_folder_is_held_to_the_same() {
    for (base, why) in [
        ("../x", Refusal::Escapes),
        ("a/../..", Refusal::Escapes),
        ("a\0b", Refusal::Control),
        ("a\\b", Refusal::Backslash),
    ] {
        let want = Err(Error::Path(why));
        assert_eq!(
            read_m3u(b"a", base, Encoding::Utf8, &l()).map(|_| ()),
            want,
            "{base}"
        );
        assert_eq!(
            read_pls(b"[playlist]", base, Encoding::Utf8, &l()).map(|_| ()),
            want
        );
        assert_eq!(read_cue(b"", base, Encoding::Utf8, &l()).map(|_| ()), want);
    }
    let long = "d".repeat(4097);
    assert_eq!(
        read_m3u(b"a", &long, Encoding::Utf8, &l()).map(|_| ()),
        Err(Error::Path(Refusal::TooLong))
    );
}

#[test]
fn hls_and_unknown_encodings() {
    for src in [
        "#EXTM3U\n#EXT-X-VERSION:3\na.ts\n",
        "#EXTM3U\n#ext-x-targetduration:10\n",
        "a.mp3\n#EXT-X-ENDLIST\n",
    ] {
        assert_eq!(m3u(src.as_bytes()).map(|_| ()), Err(Error::Hls), "{src:?}");
    }
    assert_eq!(
        m3u(b"#EXTM3U\n#EXTENC:EBCDIC\na\n").map(|_| ()),
        Err(Error::Encoding(2))
    );
    // Not the second line: a comment, whatever it says.
    assert!(m3u(b"#EXTM3U\n#EXTINF:1,x\n#EXTENC:EBCDIC\na\n").is_ok());
}

#[test]
fn bad_utf8_is_named_with_its_line() {
    let bad = b"good.mp3\nbad\xff.mp3\n";
    assert_eq!(m3u(bad).map(|_| ()), Err(Error::BadUtf8(2)));
    assert_eq!(m3u(b"\xc3\x28\n").map(|_| ()), Err(Error::BadUtf8(1)));
    assert_eq!(
        m3u(b"#EXTINF:1,t\xe9\na\n").map(|_| ()),
        Err(Error::BadUtf8(1))
    );
    assert_eq!(
        read_pls(b"[playlist]\nFile1=a\xff\n", "", Encoding::Utf8, &l()).map(|_| ()),
        Err(Error::BadUtf8(2))
    );
    assert_eq!(
        read_cue(b"TITLE \"a\xff\"\n", "", Encoding::Utf8, &l()).map(|_| ()),
        Err(Error::BadUtf8(1))
    );
    // The same bytes are fine as Latin-1.
    assert!(read_m3u(bad, "", Encoding::Latin1, &l()).is_ok());
    // Overlong, surrogate and truncated forms.
    for b in [
        &b"\xc0\xaf"[..],
        b"\xed\xa0\x80",
        b"\xe2\x82",
        b"\xf8\x88\x80\x80\x80",
    ] {
        assert_eq!(m3u(b).map(|_| ()), Err(Error::BadUtf8(1)), "{b:?}");
    }
}

#[test]
fn ceilings() {
    let tight = |f: &dyn Fn(&mut Limits)| {
        let mut x = l();
        f(&mut x);
        x
    };
    let rd = |src: &[u8], x: &Limits| read_m3u(src, "", Encoding::Utf8, x).map(|_| ());
    assert_eq!(
        rd(b"a\nb\n", &tight(&|x| x.max_input = 3)),
        Err(Error::TooBig(Ceiling::Input))
    );
    assert_eq!(
        rd(b"a\nb\nc\n", &tight(&|x| x.max_lines = 2)),
        Err(Error::TooBig(Ceiling::Lines))
    );
    assert_eq!(rd(b"a\nb\n", &tight(&|x| x.max_lines = 2)), Ok(()));
    assert_eq!(
        rd(b"abcdef\n", &tight(&|x| x.max_line = 5)),
        Err(Error::TooBig(Ceiling::Line))
    );
    // Comments are lines too.
    assert_eq!(
        rd(b"#\n#\n#\n", &tight(&|x| x.max_lines = 2)),
        Err(Error::TooBig(Ceiling::Lines))
    );
    // Refused entries count as entries.
    assert_eq!(
        rd(b"../a\n../b\n", &tight(&|x| x.max_entries = 1)),
        Err(Error::TooBig(Ceiling::Entries))
    );
    assert_eq!(rd(b"a\n../b\n", &tight(&|x| x.max_entries = 2)), Ok(()));
    assert_eq!(
        rd(b"abc\ndef\n", &tight(&|x| x.max_output = 5)),
        Err(Error::TooBig(Ceiling::Output))
    );
    // A line of CRs is a lot of lines.
    assert_eq!(
        rd(&[b'\r'; 10], &tight(&|x| x.max_lines = 4)),
        Err(Error::TooBig(Ceiling::Lines))
    );
    // A long title is dropped, not an error.
    let src = format!("#EXTINF:1,{}\na\n", "t".repeat(2000));
    assert_eq!(m3u(src.as_bytes()).unwrap().entries[0].title, None);
    // The others.
    let x = tight(&|x| x.max_input = 5);
    assert_eq!(
        read_pls(b"[playlist]\n", "", Encoding::Utf8, &x).map(|_| ()),
        Err(Error::TooBig(Ceiling::Input))
    );
    assert_eq!(
        read_cue(b"REM 1234567", "", Encoding::Utf8, &x).map(|_| ()),
        Err(Error::TooBig(Ceiling::Input))
    );
    let x = tight(&|x| x.max_entries = 2);
    assert_eq!(
        read_cue(
            format!("{T}TRACK 02 AUDIO\nINDEX 01 00:01:00\n").as_bytes(),
            "",
            Encoding::Utf8,
            &x
        )
        .map(|_| ()),
        Err(Error::TooBig(Ceiling::Entries))
    );
    assert_eq!(
        read_pls(
            b"[playlist]\nFile1=a\nFile2=b\nFile3=c\n",
            "",
            Encoding::Utf8,
            &x
        )
        .map(|_| ()),
        Err(Error::Index(4))
    );
}

#[test]
fn pls_indices() {
    use Error::*;
    let h = "[playlist]\n";
    let cases: &[(&str, Error)] = &[
        ("File1=a\nFile3=c\n", Missing(2)),
        ("File2=b\n", Missing(1)),
        ("File1=a\nTitle2=t\n", Missing(2)),
        ("File1=a\nLength3=4\n", Missing(2)),
        ("File1=a\nFile1=b\n", Duplicate(3)),
        ("File1=a\nfile1=b\n", Duplicate(3)),
        ("File1=a\nTitle1=x\nTitle1=y\n", Duplicate(4)),
        ("File1=a\nLength1=1\nLength1=2\n", Duplicate(4)),
        ("File0=a\n", Index(2)),
        ("File=a\n", Index(2)),
        ("FileX=a\n", Index(2)),
        ("File-1=a\n", Index(2)),
        ("File+1=a\n", Index(2)),
        ("File99999999999=a\n", Index(2)),
        ("File4294967296=a\n", Index(2)),
        ("File20001=a\n", Index(2)),
        ("Title0=t\n", Index(2)),
        (
            "File1=a\nNumberOfEntries=2\n",
            Count {
                declared: 2,
                found: 1,
            },
        ),
        (
            "File1=a\nFile2=b\nNumberOfEntries=1\n",
            Count {
                declared: 1,
                found: 2,
            },
        ),
        (
            "NumberOfEntries=1\n",
            Count {
                declared: 1,
                found: 0,
            },
        ),
        (
            "NumberOfEntries=18446744073709551615\nFile1=a\n",
            Count {
                declared: u64::MAX,
                found: 1,
            },
        ),
        ("NumberOfEntries=x\n", Syntax(2)),
        ("NumberOfEntries=-1\n", Syntax(2)),
        ("NumberOfEntries=1\nNumberOfEntries=1\n", Duplicate(3)),
        ("File1\n", Syntax(2)),
        ("File1=a\n[other]\n", Syntax(3)),
    ];
    for (body, want) in cases {
        assert_eq!(
            pls(&format!("{h}{body}")).map(|_| ()),
            Err(*want),
            "{body:?}"
        );
    }
    for src in ["", "\n\n", "File1=a\n", "[other]\nFile1=a\n", "[playlist\n"] {
        assert_eq!(pls(src).map(|_| ()), Err(NotPls), "{src:?}");
    }
    // The header alone is an empty list, which a count of 0 agrees with.
    assert_eq!(
        pls("[playlist]\nNumberOfEntries=0\n")
            .unwrap()
            .entries
            .len(),
        0
    );
    // A bad path is refused and counted.
    let p = pls("[playlist]\nFile1=../x\nFile2=ok\nNumberOfEntries=2\n").unwrap();
    assert_eq!((p.entries.len(), p.refused.len()), (1, 1));
}

#[test]
fn cue_structure() {
    use Error::*;
    let cases: &[(&str, Error)] = &[
        ("INDEX 01 00:00:00\n", IndexBeforeTrack(1)),
        ("FILE a WAVE\nINDEX 01 00:00:00\n", IndexBeforeTrack(2)),
        ("TRACK 01 AUDIO\n", TrackBeforeFile(1)),
        ("FILE a WAVE\nTRACK 00 AUDIO\n", TrackNumber(2)),
        ("FILE a WAVE\nTRACK 100 AUDIO\n", TrackNumber(2)),
        ("FILE a WAVE\nTRACK x AUDIO\n", TrackNumber(2)),
        ("FILE a WAVE\nTRACK -1 AUDIO\n", TrackNumber(2)),
        ("FILE a WAVE\nTRACK 256 AUDIO\n", TrackNumber(2)),
        ("FILE a WAVE\nTRACK\n", TrackNumber(2)),
        (&format!("{T}TRACK 01 AUDIO\n"), TrackOrder(4)),
        (
            &format!("{T}TRACK 03 AUDIO\nINDEX 01 00:02:00\nTRACK 02 AUDIO\n"),
            TrackOrder(6),
        ),
        (
            "FILE a WAVE\nTRACK 05 AUDIO\nINDEX 01 00:00:00\nTRACK 04 AUDIO\n",
            TrackOrder(4),
        ),
        ("FILE a WAVE\nTRACK 01 AUDIO\n", NoIndex(1)),
        (
            "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 00 00:00:00\n",
            NoIndex(1),
        ),
        (&format!("{T}INDEX 01 00:01:00\n"), Duplicate(4)),
        (
            "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 00 00:01:00\nINDEX 00 00:01:00\n",
            Duplicate(4),
        ),
        (
            "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nINDEX 01 00:00:00\n",
            Duplicate(4),
        ),
    ];
    for (src, want) in cases {
        assert_eq!(cue(src).map(|_| ()), Err(*want), "{src:?}");
    }
    // Sub-indexes are read for their form and then set aside.
    let c = cue(&format!("{T}INDEX 02 00:30:00\nINDEX 02 00:00:00\n")).unwrap();
    assert_eq!(c.files[0].tracks[0].start_frames, 0);
}

#[test]
fn cue_times() {
    use Error::*;
    let tr = |t: &str| format!("FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 {t}\n");
    let cases: &[(&str, Error)] = &[
        ("00:60:00", Time(3)),
        ("00:99:00", Time(3)),
        ("00:00:75", Frame(3)),
        ("00:00:99", Frame(3)),
    ];
    for (t, want) in cases {
        assert_eq!(cue(&tr(t)).map(|_| ()), Err(*want), "{t}");
    }
    assert!(cue(&tr("00:59:74")).is_ok());
    for t in [
        "",
        "0:0",
        "00:00",
        "00:00:00:00",
        "aa:00:00",
        "00:-1:00",
        "00: 1:00",
        "0000000:00:00",
        "00:000:00",
        "00:00:000",
        "+1:00:00",
        "00::00",
    ] {
        assert_eq!(cue(&tr(t)).map(|_| ()), Err(Syntax(3)), "{t:?}");
    }
    assert_eq!(cue(&tr("")).map(|_| ()), Err(Syntax(3)));
}

#[test]
fn cue_times_that_go_backwards() {
    use Error::*;
    // Next track before the last.
    let src = format!("{T}TRACK 02 AUDIO\nINDEX 01 00:00:00\n");
    assert_eq!(cue(&src).map(|_| ()), Ok(()), "equal is not backwards");
    let src = format!("{T}TRACK 02 AUDIO\nINDEX 01 03:00:00\nTRACK 03 AUDIO\nINDEX 01 02:59:74\n");
    assert_eq!(cue(&src).map(|_| ()), Err(Backwards(7)));
    // A pregap before the previous track's start, in the same file.
    let src = format!("{T}TRACK 02 AUDIO\nINDEX 01 03:00:00\nTRACK 03 AUDIO\nINDEX 00 02:59:74\n");
    assert_eq!(cue(&src).map(|_| ()), Err(Backwards(7)));
    // At it, or after it, is fine; another file starts again.
    let src = format!(
        "{T}TRACK 02 AUDIO\nINDEX 01 03:00:00\nTRACK 03 AUDIO\nINDEX 00 03:00:00\nINDEX 01 03:01:00\n"
    );
    assert!(cue(&src).is_ok());
    let src = format!(
        "{T}TRACK 02 AUDIO\nINDEX 01 03:00:00\nFILE b WAVE\nTRACK 03 AUDIO\nINDEX 00 00:00:00\nINDEX 01 00:02:00\n"
    );
    assert!(cue(&src).is_ok());
    // The pregap after the start, either order.
    let src = "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 00 00:02:00\nINDEX 01 00:01:00\n";
    assert_eq!(cue(src).map(|_| ()), Err(Backwards(4)));
    let src = "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:01:00\nINDEX 00 00:02:00\n";
    assert_eq!(cue(src).map(|_| ()), Err(Backwards(4)));
    // A new file starts the clock again.
    let src = format!(
        "{T}TRACK 02 AUDIO\nINDEX 01 05:00:00\nFILE b WAVE\nTRACK 03 AUDIO\nINDEX 01 00:00:00\n"
    );
    assert!(cue(&src).is_ok());
}

#[test]
fn cue_files_and_lines() {
    use Error::*;
    assert_eq!(
        cue("FILE \"../x.wav\" WAVE\n").map(|_| ()),
        Err(Path(Refusal::Escapes))
    );
    assert_eq!(
        cue("FILE /abs.wav WAVE\n").map(|_| ()),
        Err(Path(Refusal::Absolute))
    );
    assert_eq!(
        cue("FILE file:///x WAVE\n").map(|_| ()),
        Err(Path(Refusal::Scheme))
    );
    assert_eq!(
        cue("FILE \"a\\b.wav\" WAVE\n").map(|_| ()),
        Err(Path(Refusal::Backslash))
    );
    assert_eq!(
        cue("FILE \"\" WAVE\n").map(|_| ()),
        Err(Path(Refusal::Empty))
    );
    assert_eq!(cue("FILE\n").map(|_| ()), Err(Path(Refusal::Empty)));
    assert_eq!(cue("FILE \"a.wav WAVE\n").map(|_| ()), Err(Syntax(1)));
    assert_eq!(cue("TITLE \"open\n").map(|_| ()), Err(Syntax(1)));
    // INDEX forms.
    for bad in [
        "INDEX\n",
        "INDEX 01\n",
        "INDEX 1x 00:00:00\n",
        "INDEX 001 00:00:00\n",
        "INDEX 01 00:00:00 x\n",
    ] {
        let src = format!("FILE a WAVE\nTRACK 01 AUDIO\n{bad}");
        assert_eq!(cue(&src).map(|_| ()), Err(Syntax(3)), "{bad:?}");
    }
    // A title with a control character is dropped; the rest reads.
    let c = cue("TITLE \"a\u{7}b\"\nPERFORMER x\n").unwrap();
    assert_eq!((c.title, c.performer.as_deref()), (None, Some("x")));
    // Unknown commands and a bare command word do no harm.
    assert!(cue("CATALOG 123\nCDTEXTFILE x\nFLAGS DCP\nGARBAGE\n\n  \nREM\nREM DATE\n").is_ok());
}

#[test]
fn cue_samples_cannot_overflow() {
    // 999,999 minutes is 4.5e9 frames; at a rate near u32::MAX it passes u64.
    let c = cue("FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 999999:59:74\n").unwrap();
    let big = Media {
        sample_rate: u32::MAX,
        frames: u64::MAX,
    };
    assert_eq!(c.spans(&[big]).map(|_| ()), Err(Error::Overflow));
    let ok = Media {
        sample_rate: 192_000,
        frames: u64::MAX,
    };
    assert_eq!(
        c.spans(&[ok]).unwrap()[0].start,
        999_999 * 60 * 75 * 192_000 / 75 + (59 * 75 + 74) * 192_000 / 75
    );
    // The pregap and the next track are checked too.
    let c =
        cue("FILE a WAVE\nTRACK 01 AUDIO\nINDEX 00 999999:00:00\nINDEX 01 999999:00:01\n").unwrap();
    let edge = Media {
        sample_rate: u32::MAX,
        frames: u64::MAX,
    };
    assert_eq!(c.spans(&[edge]).map(|_| ()), Err(Error::Overflow));
    let c = cue(
        "FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 999999:00:00\n",
    )
    .unwrap();
    assert_eq!(c.spans(&[edge]).map(|_| ()), Err(Error::Overflow));
}

#[test]
fn cue_tracks_past_the_audio() {
    let c =
        cue("FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 01:00:00\n")
            .unwrap();
    let m = |frames| Media {
        sample_rate: 75,
        frames,
    };
    // Exactly at the end is an empty track, not past it.
    let s = c.spans(&[m(4500)]).unwrap();
    assert_eq!((s[1].start, s[1].end), (4500, 4500));
    assert_eq!(c.spans(&[m(4499)]).map(|_| ()), Err(Error::PastEnd(2)));
    assert_eq!(c.spans(&[m(0)]).map(|_| ()), Err(Error::PastEnd(2)));
    // The second of two is past, the first is not.
    let c = cue("FILE a WAVE\nTRACK 01 AUDIO\nINDEX 01 10:00:00\n").unwrap();
    assert_eq!(c.spans(&[m(100)]).map(|_| ()), Err(Error::PastEnd(1)));
    // Media that does not match the files.
    assert_eq!(c.spans(&[]).map(|_| ()), Err(Error::Media));
    assert_eq!(c.spans(&[m(1 << 40), m(1)]).map(|_| ()), Err(Error::Media));
    assert_eq!(
        c.spans(&[Media {
            sample_rate: 0,
            frames: 1 << 40
        }])
        .map(|_| ()),
        Err(Error::Media)
    );
    // No tracks, no spans.
    assert!(
        cue("FILE a WAVE\n")
            .unwrap()
            .spans(&[m(1)])
            .unwrap()
            .is_empty()
    );
    assert!(cue("TITLE x\n").unwrap().spans(&[]).unwrap().is_empty());
}

#[test]
fn the_writer_refuses_what_reading_would_not_give_back() {
    let e = |loc: Location, title: Option<&str>| Entry {
        location: loc,
        title: title.map(String::from),
        duration_ms: Some(1500),
    };
    let w = |x: Entry| write_m3u8(&[x], &l());
    let lo = |s: &str| Location::Local(s.into());
    assert_eq!(w(e(lo("../x"), None)), Err(Error::Path(Refusal::Escapes)));
    assert_eq!(w(e(lo("/x"), None)), Err(Error::Path(Refusal::Absolute)));
    assert_eq!(w(e(lo("a\nb"), None)), Err(Error::Path(Refusal::Control)));
    assert_eq!(w(e(lo("a/./b"), None)), Err(Error::Path(Refusal::Unclean)));
    assert_eq!(w(e(lo("a//b"), None)), Err(Error::Path(Refusal::Unclean)));
    assert_eq!(
        w(e(lo("http://h/x"), None)),
        Err(Error::Path(Refusal::Unclean))
    );
    assert_eq!(
        w(e(Location::Remote("a/b".into()), None)),
        Err(Error::Path(Refusal::Unclean))
    );
    assert_eq!(
        w(e(Location::Remote("file:///x".into()), None)),
        Err(Error::Path(Refusal::Scheme))
    );
    for p in [" a", "a ", "\ta", "a\t"] {
        assert_eq!(
            w(e(lo(p), None)),
            Err(Error::Path(Refusal::Unclean)),
            "{p:?}"
        );
    }
    assert_eq!(
        w(e(Location::Remote(" http://h/x".into()), None)),
        Err(Error::Path(Refusal::Unclean))
    );
    // An `@` after the host is part of the path and is fine.
    let at = Location::Remote("http://h/a@b".into());
    let back = |s: &str| read_m3u(s.as_bytes(), "", Encoding::Utf8, &l()).unwrap();
    assert_eq!(
        back(&w(e(at.clone(), None)).unwrap()).entries[0].location,
        at
    );
    // A name that starts with `#` would be a comment: written as `./#x`, and
    // read back as `#x`.
    let hash = w(e(lo("#x/y.mp3"), Some("t"))).unwrap();
    assert_eq!(hash, "#EXTM3U\n#EXTINF:1,t\n./#x/y.mp3\n");
    let p = back(&hash);
    assert_eq!(p.entries.len(), 1);
    assert_eq!(p.entries[0].location, lo("#x/y.mp3"));
    assert_eq!(p.entries[0].title.as_deref(), Some("t"));
    assert_eq!(w(e(lo("a"), Some("two\nlines"))), Err(Error::Title));
    assert_eq!(w(e(lo("a"), Some("  padded "))), Err(Error::Title));
    assert_eq!(w(e(lo("a"), Some(""))), Err(Error::Title));
    assert_eq!(w(e(lo("a"), Some(&"t".repeat(2000)))), Err(Error::Title));
    let tight = Limits {
        max_entries: 1,
        ..l()
    };
    assert_eq!(
        write_m3u8(&[e(lo("a"), None), e(lo("b"), None)], &tight),
        Err(Error::TooBig(Ceiling::Entries))
    );
    let tight = Limits {
        max_output: 40,
        ..l()
    };
    assert_eq!(
        write_m3u8(&[e(lo("a"), None), e(lo("b"), None)], &tight),
        Err(Error::TooBig(Ceiling::Output))
    );
    // The whole second is what is written.
    assert_eq!(
        w(e(lo("a"), Some("t"))).unwrap(),
        "#EXTM3U\n#EXTINF:1,t\na\n"
    );
}

#[test]
fn damage_to_every_byte() {
    let m = "\u{feff}#EXTM3U\n#EXTENC:UTF-8\n#EXTINF:215,Artist - Café\none.mp3\r\n#EXTINF:-1,x\nhttp://h/s\n../x\n".to_string();
    let p =
        "[playlist]\nFile1=one.mp3\nTitle1=One\nLength1=61\nFile2=http://h/s\nNumberOfEntries=2\n"
            .to_string();
    let c = format!(
        "REM DATE 1999\nTITLE \"A\"\n{T}TITLE \"x\"\nTRACK 02 AUDIO\nINDEX 00 00:59:00\nINDEX 01 01:00:00\n"
    );
    let rate = Media {
        sample_rate: 44100,
        frames: 44100 * 600,
    };
    for (kind, good) in [(0, m), (1, p), (2, c)] {
        let good = good.into_bytes();
        let run = |b: &[u8]| match kind {
            0 => drop(read_m3u(b, "d", Encoding::Utf8, &l())),
            1 => drop(read_pls(b, "d", Encoding::Utf8, &l())),
            _ => {
                if let Ok(c) = read_cue(b, "d", Encoding::Utf8, &l()) {
                    let media = vec![rate; c.files.len()];
                    drop(c.spans(&media));
                }
            }
        };
        for n in 0..=good.len() {
            run(&good[..n]);
        }
        for at in 0..good.len() {
            for how in [
                0x00u8, 0xff, 0x80, b'\n', b'\r', b'"', b'=', b':', b'.', b'/', b'[', b'9',
            ] {
                let mut b = good.clone();
                b[at] = how;
                run(&b);
            }
        }
    }
}

#[test]
fn spans_on_a_sheet_built_by_hand() {
    let t = |number, pregap_frames, start_frames| CueTrack {
        number,
        title: None,
        performer: None,
        pregap_frames,
        start_frames,
    };
    let sheet = |tracks| CueSheet {
        files: vec![CueFile {
            location: Location::Local("a".into()),
            tracks,
        }],
        ..CueSheet::default()
    };
    let m = [Media {
        sample_rate: 75,
        frames: 10_000,
    }];
    // In order, and equal starts, are fine.
    assert!(
        sheet(vec![t(1, None, 0), t(2, Some(90), 100), t(3, None, 100)])
            .spans(&m)
            .is_ok()
    );
    // Starts out of order.
    assert_eq!(
        sheet(vec![t(1, None, 500), t(2, None, 400)])
            .spans(&m)
            .map(|_| ()),
        Err(Error::SpanBackwards(2))
    );
    // A pregap after its own start.
    assert_eq!(
        sheet(vec![t(1, Some(10), 5)]).spans(&m).map(|_| ()),
        Err(Error::SpanBackwards(1))
    );
    // A pregap past the end of the file (and the start is not).
    let m2 = [Media {
        sample_rate: 75,
        frames: 100,
    }];
    assert_eq!(
        sheet(vec![t(1, Some(200), 200)]).spans(&m2).map(|_| ()),
        Err(Error::PastEnd(1))
    );
    // Starts are checked per file: the second file may begin at 0.
    let two = CueSheet {
        files: vec![
            CueFile {
                location: Location::Local("a".into()),
                tracks: vec![t(1, None, 900)],
            },
            CueFile {
                location: Location::Local("b".into()),
                tracks: vec![t(2, None, 0)],
            },
        ],
        ..CueSheet::default()
    };
    let m3 = [m[0], m[0]];
    assert!(two.spans(&m3).is_ok());
}
