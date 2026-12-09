//! The format and the rules, with hand-derived bytes and tables.

mod common;
use common::*;
use kaibackup::{Encoder, Error, Kind, Limits, ReadError, verify};

#[test]
fn the_bytes_of_a_small_stream() {
    let mut out = vec![];
    let mut e = Encoder::new(lim(), |b| out.extend_from_slice(b));
    e.dir("a", 0o755, -1).unwrap();
    e.file("a/b", 0o640, 2, 3).unwrap();
    e.data(b"xyz").unwrap();
    e.finish().unwrap();
    let mut want = b"KAIBKUP\0\x01\0\0\0".to_vec();
    // dir: tag, mode 0o755 = 0x1ED, mtime -1, path length 1, "a"
    want.extend_from_slice(&[1, 0xED, 0x01, 0, 0]);
    want.extend_from_slice(&[0xFF; 8]);
    want.extend_from_slice(&[1, 0, b'a']);
    // file: tag, mode 0o640 = 0x1A0, mtime 2, "a/b", size 3
    want.extend_from_slice(&[
        2, 0xA0, 0x01, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 3, 0, b'a', b'/', b'b',
    ]);
    want.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 0]);
    // one chunk: length 3, data, sha256 of it
    want.extend_from_slice(&[3, 0, 0, 0, b'x', b'y', b'z']);
    want.extend_from_slice(&sha(b"xyz"));
    // trailer: tag, count 2, sha256 of everything before the tag
    let root = sha(&want);
    want.push(0xFE);
    want.extend_from_slice(&[2, 0, 0, 0, 0, 0, 0, 0]);
    want.extend_from_slice(&root);
    assert_eq!(out, want);
    assert_eq!(plan(&out).unwrap().entries.len(), 2);
}

#[test]
fn a_round_trip_gives_the_entries_and_the_data() {
    let s = sample(lim());
    let p = plan(&s).unwrap();
    let e: Vec<_> = p
        .entries
        .iter()
        .map(|e| (e.path.as_str(), e.mode, e.mtime))
        .collect();
    assert_eq!(
        e,
        [
            ("d", 0o755, 1_700_000_000),
            ("d/f", 0o644, -5),
            ("e", 0o600, 0),
            ("d/l", 0o777, 7)
        ]
    );
    assert_eq!(p.total, 10);
    assert_eq!(p.entries[0].kind, Kind::Dir);
    assert_eq!(
        p.entries[3].kind,
        Kind::Symlink {
            target: "../e".into()
        }
    );
    let mut got = vec![];
    let mut buf = vec![];
    p.read_file(&s[..], &p.entries[1], &mut buf, |c| -> Result<(), ()> {
        got.push(c.to_vec());
        Ok(())
    })
    .unwrap();
    assert_eq!(got, [b"hello".to_vec(), b"world".to_vec()]);
    // An empty file has no chunks; a directory has no data to read.
    p.read_file(&s[..], &p.entries[2], &mut buf, |_| -> Result<(), ()> {
        panic!()
    })
    .unwrap();
    assert_eq!(
        p.read_file(&s[..], &p.entries[0], &mut buf, |_| -> Result<(), ()> {
            Ok(())
        }),
        Err(ReadError::Backup(Error::Order))
    );
}

#[test]
fn the_writer_cuts_data_at_the_chunk_size() {
    let l = Limits {
        max_chunk: 4,
        ..lim()
    };
    let mut out = vec![];
    let mut e = Encoder::new(l, |b| out.extend_from_slice(b));
    e.file("f", 0o644, 0, 10).unwrap();
    e.data(b"0123456789").unwrap();
    e.finish().unwrap();
    let p = verify(&out[..], &l).unwrap();
    let mut sizes = vec![];
    p.read_file(
        &out[..],
        &p.entries[0],
        &mut vec![],
        |c| -> Result<(), ()> {
            sizes.push(c.len());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(sizes, [4, 4, 2]);
    // A reader with a smaller ceiling refuses the same stream.
    assert_eq!(
        verify(
            &out[..],
            &Limits {
                max_chunk: 3,
                ..lim()
            }
        )
        .unwrap_err(),
        Error::BadChunk
    );
}

#[test]
fn a_sink_error_stops_the_read() {
    let s = sample(lim());
    let p = plan(&s).unwrap();
    let r = p.read_file(&s[..], &p.entries[1], &mut vec![], |_| Err("full"));
    assert_eq!(r, Err(ReadError::Sink("full")));
}

#[test]
fn path_rules() {
    let good = [
        "a",
        "a b",
        "é",
        "a.b",
        ".hidden",
        "...",
        "x".repeat(255).as_str(),
    ]
    .map(String::from);
    for p in good {
        let mut r = Raw::new();
        r.file(&p, 0);
        assert!(plan(&r.end()).is_ok(), "{p}");
    }
    let bad = [
        "",
        "/a",
        "a/",
        "a//b",
        ".",
        "..",
        "./a",
        "a/.",
        "a/..",
        "../a",
        "a\\b",
        "a\0b",
        "a\nb",
        "a\x7f",
        &"x".repeat(256),
        "C:\\x",
    ];
    for p in bad {
        let mut r = Raw::new();
        r.file(p, 0);
        // The parent of a/b would be missing; the name check comes first.
        assert_eq!(refused(&r.end()), Error::BadPath, "{p:?}");
    }
    // Not UTF-8.
    let mut r = Raw::new();
    r.entry(1, 0o755, b"\xFF");
    assert_eq!(refused(&r.end()), Error::BadPath);
    // The writer refuses the same.
    for p in ["", "/a", "..", "a//b"] {
        assert_eq!(
            Encoder::new(lim(), |_| {}).dir(p, 0, 0),
            Err(Error::BadPath),
            "{p:?}"
        );
    }
}

#[test]
fn symlink_targets() {
    // (path, target, ok) with the dirs "a" and "a/b" present.
    let t = [
        ("l", "x", true),
        ("l", "a/b/c", true),
        ("a/l", "../x", true),
        ("a/b/l", "../../x", true),
        ("a/b/l", "../../a/b", true),
        ("l", "..", false),
        ("l", "../x", false),
        ("a/l", "../../x", false),
        ("a/b/l", "../../../x", false),
        ("l", "/etc/passwd", false),
        ("l", "", false),
        ("l", ".", false),
        ("l", "./x", false),
        ("l", "a//b", false),
        ("l", "a/", false),
        // A ".." after a name could pass through a link: refused.
        ("l", "a/..", false),
        ("l", "a/../x", false),
        ("a/l", "b/../../x", false),
        ("l", "a\\b", false),
        ("l", "a\0b", false),
    ];
    for (path, target, ok) in t {
        let mut r = Raw::new();
        r.dir("a").dir("a/b").link(path, target);
        let got = plan(&r.end());
        if ok {
            assert!(got.is_ok(), "{path} -> {target:?}: {got:?}");
        } else {
            assert_eq!(got.unwrap_err(), Error::BadTarget, "{path} -> {target:?}");
        }
    }
}

#[test]
fn parents_come_first_and_are_directories() {
    let mut r = Raw::new();
    r.file("a/b", 0);
    assert_eq!(refused(&r.end()), Error::MissingParent);
    let mut r = Raw::new();
    r.file("a", 0).file("a/b", 0);
    assert_eq!(refused(&r.end()), Error::UnderFile);
    let mut r = Raw::new();
    r.dir("a/b").dir("a");
    assert_eq!(refused(&r.end()), Error::MissingParent);
    let mut r = Raw::new();
    r.link("l", "x").file("l/f", 0);
    assert_eq!(refused(&r.end()), Error::ThroughSymlink);
    let mut r = Raw::new();
    r.dir("d").link("d/l", "..").dir("d/l/e");
    assert_eq!(refused(&r.end()), Error::ThroughSymlink);
    // The writer too.
    let mut e = Encoder::new(lim(), |_| {});
    e.file("f", 0, 0, 0).unwrap();
    assert_eq!(e.dir("f/x", 0, 0), Err(Error::UnderFile));
    e.symlink("l", "f", 0, 0).unwrap();
    assert_eq!(e.dir("l/x", 0, 0), Err(Error::ThroughSymlink));
    assert_eq!(e.dir("m/x", 0, 0), Err(Error::MissingParent));
}

#[test]
fn a_path_listed_twice_is_refused_whatever_the_kinds() {
    for (a, b) in [(1, 1), (1, 2), (2, 1), (2, 2), (3, 1), (1, 3), (3, 3)] {
        let mut r = Raw::new();
        for (i, tag) in [a, b].into_iter().enumerate() {
            let _ = i;
            match tag {
                1 => r.dir("x"),
                2 => r.file("x", 0),
                _ => r.link("x", "y"),
            };
        }
        assert_eq!(refused(&r.end()), Error::Duplicate, "{a} {b}");
    }
    let mut e = Encoder::new(lim(), |_| {});
    e.dir("x", 0, 0).unwrap();
    assert_eq!(e.dir("x", 0, 0), Err(Error::Duplicate));
}

#[test]
fn modes_are_twelve_bits() {
    let mut r = Raw::new();
    r.entry(1, 0o7777, b"a");
    assert!(plan(&r.end()).is_ok());
    let mut r = Raw::new();
    r.entry(1, 0o10000, b"a");
    assert_eq!(refused(&r.end()), Error::BadMode);
    assert_eq!(
        Encoder::new(lim(), |_| {}).dir("a", 0o10000, 0),
        Err(Error::BadMode)
    );
}

#[test]
fn the_writer_keeps_its_order() {
    let mut e = Encoder::new(lim(), |_| {});
    e.file("f", 0, 0, 4).unwrap();
    assert_eq!(e.dir("d", 0, 0), Err(Error::Order));
    assert_eq!(e.data(b"12345"), Err(Error::SizeMismatch));
    e.data(b"12").unwrap();
    assert_eq!(e.file("g", 0, 0, 0), Err(Error::Order));
    assert_eq!(e.finish(), Err(Error::SizeMismatch));
    let mut e = Encoder::new(lim(), |_| {});
    assert_eq!(e.data(b"x"), Err(Error::SizeMismatch));
}

#[test]
fn an_empty_stream_is_a_header_and_a_trailer() {
    let mut out = vec![];
    assert_eq!(
        Encoder::new(lim(), |b| out.extend_from_slice(b)).finish(),
        Ok(0)
    );
    assert_eq!(out.len(), 12 + 1 + 8 + 32);
    assert_eq!(plan(&out).unwrap().entries, []);
}
