//! Small built playlists and cue sheets read to what they say.

use kaiplaylist::*;

fn l() -> Limits {
    Limits::default()
}

fn local(s: &str) -> Location {
    Location::Local(s.into())
}

#[test]
fn plain_m3u_resolves_against_the_folder() {
    let src = b"a.mp3\r\nsub/b.flac\n./c.ogg\n\n  d//e.mp3  \n";
    let p = read_m3u(src, "music/album", Encoding::Utf8, &l()).unwrap();
    let paths: Vec<_> = p.entries.iter().map(|e| e.location.clone()).collect();
    assert_eq!(
        paths,
        [
            local("music/album/a.mp3"),
            local("music/album/sub/b.flac"),
            local("music/album/c.ogg"),
            local("music/album/d/e.mp3"),
        ]
    );
    assert!(p.refused.is_empty());
    assert!(
        p.entries
            .iter()
            .all(|e| e.title.is_none() && e.duration_ms.is_none())
    );
    // The folder may be absolute, empty or have a trailing slash.
    for (base, want) in [
        ("/home/u", "/home/u/a.mp3"),
        ("", "a.mp3"),
        ("x/", "x/a.mp3"),
        ("/", "/a.mp3"),
    ] {
        let p = read_m3u(b"a.mp3", base, Encoding::Utf8, &l()).unwrap();
        assert_eq!(p.entries[0].location, local(want), "{base}");
    }
}

#[test]
fn extended_m3u_has_titles_and_durations() {
    let src = "\u{feff}#EXTM3U\n#EXTINF:215,Artist - Song\none.mp3\n#EXTINF:-1,Live\nhttp://radio.example/stream\n\
               #EXTINF:12.5 tvg-id=\"x\",Attr\ntwo.mp3\n#EXTINF:junk,No Duration\nthree.mp3\n#EXTINF:5,\nfour.mp3\n# a comment\n#EXTINF:9,Dangling\n";
    let p = read_m3u(src.as_bytes(), "d", Encoding::Latin1, &l()).unwrap();
    // The byte order mark means UTF-8 whatever was asked.
    assert_eq!(p.encoding, Encoding::Utf8);
    let e = &p.entries;
    assert_eq!(e.len(), 5);
    assert_eq!(
        (e[0].title.as_deref(), e[0].duration_ms),
        (Some("Artist - Song"), Some(215_000))
    );
    assert_eq!(
        e[1].location,
        Location::Remote("http://radio.example/stream".into())
    );
    assert_eq!(
        (e[1].title.as_deref(), e[1].duration_ms),
        (Some("Live"), None)
    );
    assert_eq!(
        (e[2].title.as_deref(), e[2].duration_ms),
        (Some("Attr"), Some(12_500))
    );
    assert_eq!(
        (e[3].title.as_deref(), e[3].duration_ms),
        (Some("No Duration"), None)
    );
    assert_eq!(
        (e[4].title.as_deref(), e[4].duration_ms),
        (None, Some(5_000))
    );
}

#[test]
fn latin1_and_extenc() {
    // "Café" in Latin-1.
    let latin = b"#EXTM3U\n#EXTINF:1,Caf\xe9\nCaf\xe9.mp3\n";
    let p = read_m3u(latin, "", Encoding::Latin1, &l()).unwrap();
    assert_eq!(p.entries[0].title.as_deref(), Some("Café"));
    assert_eq!(p.entries[0].location, local("Café.mp3"));
    // The file says so itself, over what was asked.
    let said = b"#EXTM3U\n#EXTENC: ISO-8859-1\nCaf\xe9.mp3\n";
    let p = read_m3u(said, "", Encoding::Utf8, &l()).unwrap();
    assert_eq!(
        (p.encoding, p.entries[0].location.clone()),
        (Encoding::Latin1, local("Café.mp3"))
    );
    let utf = "#EXTM3U\n#EXTENC:UTF-8\nCafé.mp3\n";
    let p = read_m3u(utf.as_bytes(), "", Encoding::Latin1, &l()).unwrap();
    assert_eq!(
        (p.encoding, p.entries[0].location.clone()),
        (Encoding::Utf8, local("Café.mp3"))
    );
}

#[test]
fn urls_are_marked_remote() {
    let src = b"https://example.com/a.mp3?x=1\nHTTP://Example.com/b\nhttp://h\n";
    let p = read_m3u(src, "base", Encoding::Utf8, &l()).unwrap();
    assert!(
        p.entries
            .iter()
            .all(|e| matches!(e.location, Location::Remote(_)))
    );
    assert_eq!(
        p.entries[1].location,
        Location::Remote("HTTP://Example.com/b".into())
    );
}

#[test]
fn pls_reads() {
    let src = b"[playlist]\nFile1=one.mp3\nTitle1=One\nLength1=61\nFile2=http://h/s\nTitle2=Two\nLength2=-1\n\
                file3=sub/three.mp3\nNumberOfEntries=3\nVersion=2\n";
    let p = read_pls(src, "m", Encoding::Utf8, &l()).unwrap();
    assert_eq!(p.entries.len(), 3);
    assert_eq!(p.entries[0].location, local("m/one.mp3"));
    assert_eq!(
        (p.entries[0].title.as_deref(), p.entries[0].duration_ms),
        (Some("One"), Some(61_000))
    );
    assert_eq!(p.entries[1].location, Location::Remote("http://h/s".into()));
    assert_eq!(p.entries[1].duration_ms, None);
    assert_eq!(p.entries[2].location, local("m/sub/three.mp3"));
    // Keys in any order and case, and no count at all.
    let p = read_pls(b"[PlayList]\nFILE2=b\nfile1=a\n", "", Encoding::Utf8, &l()).unwrap();
    assert_eq!(p.entries[0].location, local("a"));
    assert_eq!(p.entries[1].location, local("b"));
}

const CUE: &str = "REM GENRE Rock\nREM DATE 1999\nREM COMMENT \"x\"\nPERFORMER \"The Band\"\nTITLE \"The Album\"\n\
FILE \"disc one.wav\" WAVE\n  TRACK 01 AUDIO\n    TITLE \"First\"\n    PERFORMER \"Singer\"\n    INDEX 01 00:00:00\n\
  TRACK 02 AUDIO\n    TITLE \"Second\"\n    INDEX 00 03:59:50\n    INDEX 01 04:00:00\n\
  TRACK 03 AUDIO\n    TITLE Third\n    INDEX 01 08:30:37\n";

#[test]
fn cue_reads_tracks() {
    let c = read_cue(CUE.as_bytes(), "cd", Encoding::Utf8, &l()).unwrap();
    assert_eq!(
        (c.title.as_deref(), c.performer.as_deref()),
        (Some("The Album"), Some("The Band"))
    );
    assert_eq!(
        (c.genre.as_deref(), c.date.as_deref()),
        (Some("Rock"), Some("1999"))
    );
    assert_eq!(c.files.len(), 1);
    assert_eq!(c.files[0].location, local("cd/disc one.wav"));
    let t = &c.files[0].tracks;
    assert_eq!(t.len(), 3);
    assert_eq!(
        (
            t[0].number,
            t[0].title.as_deref(),
            t[0].performer.as_deref()
        ),
        (1, Some("First"), Some("Singer"))
    );
    assert_eq!(t[0].start_frames, 0);
    assert_eq!(
        (t[1].pregap_frames, t[1].start_frames),
        (Some((3 * 60 + 59) * 75 + 50), 4 * 60 * 75)
    );
    assert_eq!(
        (t[2].title.as_deref(), t[2].start_frames),
        (Some("Third"), (8 * 60 + 30) * 75 + 37)
    );
}

#[test]
fn cue_frames_become_samples() {
    let c = read_cue(CUE.as_bytes(), "", Encoding::Utf8, &l()).unwrap();
    for (rate, per_frame) in [(44100u32, 588u64), (48000, 640)] {
        // 10 minutes of audio.
        let m = Media {
            sample_rate: rate,
            frames: 600 * rate as u64,
        };
        let s = c.spans(&[m]).unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!((s[0].start, s[0].end), (0, 240 * rate as u64));
        assert_eq!(s[1].pregap, Some(((3 * 60 + 59) * 75 + 50) * per_frame));
        assert_eq!(
            (s[1].start, s[1].end),
            (240 * rate as u64, ((8 * 60 + 30) * 75 + 37) * per_frame)
        );
        // The last track ends where the file does.
        assert_eq!(
            (s[2].start, s[2].end),
            (((8 * 60 + 30) * 75 + 37) * per_frame, 600 * rate as u64)
        );
        assert_eq!((s[1].number, s[1].title.as_deref()), (2, Some("Second")));
    }
    // A rate that does not divide by 75 rounds down.
    let m = Media {
        sample_rate: 32000,
        frames: 600 * 32000,
    };
    assert_eq!(
        c.spans(&[m]).unwrap()[2].start,
        ((8 * 60 + 30) * 75 + 37) * 32000 / 75
    );
}

#[test]
fn cue_with_two_files_and_a_remote_one() {
    let src = "FILE a.flac WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nTRACK 02 AUDIO\nINDEX 01 01:00:00\n\
               FILE \"http://h/b.flac\" WAVE\nTRACK 03 AUDIO\nINDEX 01 00:00:00\n";
    let c = read_cue(src.as_bytes(), "x", Encoding::Utf8, &l()).unwrap();
    assert_eq!(c.files[0].location, local("x/a.flac"));
    assert_eq!(
        c.files[1].location,
        Location::Remote("http://h/b.flac".into())
    );
    let m = [
        Media {
            sample_rate: 48000,
            frames: 48000 * 120,
        },
        Media {
            sample_rate: 44100,
            frames: 44100 * 30,
        },
    ];
    let s = c.spans(&m).unwrap();
    assert_eq!(
        (s[0].end, s[1].start, s[1].end),
        (48000 * 60, 48000 * 60, 48000 * 120)
    );
    assert_eq!((s[2].file, s[2].start, s[2].end), (1, 0, 44100 * 30));
}

#[test]
fn m3u8_round_trips() {
    let src = "#EXTM3U\n#EXTINF:215,Artist - Song\none.mp3\n#EXTINF:-1,Live, with comma\nhttp://r/s\n#EXTINF:7,\nsub/Café.flac\n";
    let p = read_m3u(src.as_bytes(), "d", Encoding::Utf8, &l()).unwrap();
    let out = write_m3u8(&p.entries, &l()).unwrap();
    assert!(out.starts_with("#EXTM3U\n#EXTINF:215,Artist - Song\nd/one.mp3\n"));
    let back = read_m3u(out.as_bytes(), "", Encoding::Utf8, &l()).unwrap();
    assert_eq!(back.entries, p.entries);
    assert!(back.refused.is_empty());
    // An empty list is the header alone.
    assert_eq!(write_m3u8(&[], &l()).unwrap(), "#EXTM3U\n");
}
