//! Hostile archives, built byte by byte: each is refused whole with a named
//! error before a byte is extracted, never a panic.

#[path = "../../testkit/hostile.rs"]
mod hostile;
mod kit;

use kaitar::{Archive, Error, Limits};
use kit::*;

fn refused(bytes: &[u8]) -> Error {
    match Archive::open(bytes, Limits::default()) {
        Ok(_) => panic!("opened"),
        Err(e) => e,
    }
}

#[test]
fn every_escape_is_refused_in_every_place_a_name_comes_from() {
    for name in [
        "../x",
        "a/../../x",
        "/etc/passwd",
        "C:/x",
        "c:x",
        "a\\..\\x",
        "a//b",
        "a/./b",
        "./../x",
        "./a/../../x",
        ".//a",
        "a\nb",
        "..",
        "",
    ] {
        let ustar = tar(&[file("ok", b""), file(name, b"x")]);
        let via_pax = tar(&[pax(b'x', &[("path", name)]), file("innocent", b"x")]);
        let via_gnu = tar(&[gnu_long(b'L', name), gnu_file("innocent", b"x")]);
        for (how, bytes) in [("ustar", ustar), ("pax", via_pax), ("gnu", via_gnu)] {
            if how == "pax" && name.is_empty() {
                // An empty pax value unsets the key: the header's own name
                // stands, as POSIX says.
                let a = Archive::open(&bytes, Limits::default()).unwrap();
                assert_eq!(a.entries()[0].path, "innocent");
                continue;
            }
            let e = refused(&bytes);
            assert!(
                matches!(e, Error::Name { .. } | Error::Pax { .. }),
                "{how} {name:?}: {e:?}"
            );
        }
    }
    // The ustar prefix is joined to the name before the check.
    let mut h = header(b"x", b'0', 0, false);
    set(&mut h, 345, b"..");
    assert!(matches!(refused(&tar(&[h.to_vec()])), Error::Name { .. }));
    let mut h = header(b"x", b'0', 0, false);
    set(&mut h, 345, b"/abs");
    assert!(matches!(refused(&tar(&[h.to_vec()])), Error::Name { .. }));
    // A name that is not UTF-8.
    let h = header(b"a\xFFb", b'0', 0, false);
    assert!(matches!(
        refused(&tar(&[h.to_vec()])),
        Error::Name {
            why: "it is not UTF-8",
            ..
        }
    ));
}

#[test]
fn links_devices_and_other_kinds_are_refused() {
    for (kind, what) in [
        (b'1', "a hard link"),
        (b'2', "a symbolic link"),
        (b'3', "a character device"),
        (b'4', "a block device"),
        (b'6', "a FIFO"),
        (b'S', "a sparse file"),
        (b'D', "a GNU directory dump"),
        (b'M', "part of a multi-volume archive"),
        (b'Z', "an entry of an unknown type"),
    ] {
        assert_eq!(
            refused(&tar(&[of_kind("x", kind)])),
            Error::Special {
                name: "x".into(),
                kind: what
            }
        );
    }
    let sparse = tar(&[pax(b'x', &[("GNU.sparse.major", "1")]), file("s", b"")]);
    assert_eq!(
        refused(&sparse),
        Error::Pax {
            why: "it is a sparse file"
        }
    );
    let link = tar(&[pax(b'x', &[("linkpath", "/etc/passwd")]), file("l", b"")]);
    assert!(matches!(refused(&link), Error::Chain { .. }));
    let link = tar(&[gnu_long(b'K', "/etc/passwd"), gnu_file("l", b"")]);
    assert!(matches!(refused(&link), Error::Chain { .. }));
}

#[test]
fn sizes_that_are_negative_base_256_or_not_octal_are_refused() {
    let cases: [(&[u8], &str); 5] = [
        (&[0xFF; 12], "it is negative"),
        (
            &[0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5],
            "it is in base-256, which only sizes past 8 GiB need",
        ),
        (b"-0000000001\0", "it is negative"),
        (b"0000000009\0\0", "it is not an octal number"),
        (b"00000x00001\0", "it is not an octal number"),
    ];
    for (field, why) in cases {
        let mut h = header(b"f", b'0', 0, false);
        set(&mut h, 124, field);
        assert_eq!(
            refused(&tar(&[h.to_vec()])),
            Error::Number {
                name: "f".into(),
                field: "size",
                why
            },
            "{field:?}"
        );
    }
}

#[test]
fn a_pax_size_that_is_not_the_headers_is_refused() {
    let bytes = tar(&[pax(b'x', &[("size", "100")]), file("f", b"abc")]);
    assert_eq!(refused(&bytes), Error::PaxSize { name: "f".into() });
    let bytes = tar(&[pax(b'x', &[("size", "-1")]), file("f", b"abc")]);
    assert_eq!(
        refused(&bytes),
        Error::Pax {
            why: "a size is not a number"
        }
    );
}

#[test]
fn bad_pax_records_are_refused() {
    let raw = |data: &[u8]| {
        tar(&[
            with_data(header(b"p", b'x', data.len() as u64, false), data),
            file("f", b""),
        ])
    };
    for (data, why) in [
        (&b"5 a=b"[..], "a record's length is wrong"),
        (b"99 path=x\n", "a record's length is wrong"),
        (b"x path=x\n", "a record has no length"),
        (b"8 pathx\n", "a record has no ="),
        (b"6 =ab\n", "a record has no key"),
        (b"11 path=\xFF\xFE\n", "a record is not UTF-8"),
        (b"4  \n", "a record has no ="),
        (b"99999999999999999999 a=b\n", "a record has no length"),
    ] {
        assert_eq!(refused(&raw(data)), Error::Pax { why }, "{data:?}");
    }
    let global = tar(&[pax(b'g', &[("path", "evil")]), file("f", b"")]);
    assert_eq!(
        refused(&global),
        Error::Pax {
            why: "a global header sets a name or a size"
        }
    );
    let big = "v".repeat(70_000);
    assert_eq!(
        refused(&tar(&[pax(b'x', &[("comment", &big)]), file("f", b"")])),
        Error::Pax {
            why: "it is too long"
        }
    );
}

#[test]
fn global_headers_that_set_a_size_or_link_are_refused() {
    for key in ["path", "size", "linkpath"] {
        let bytes = tar(&[pax(b'g', &[(key, "1")]), file("f", b"")]);
        assert_eq!(
            refused(&bytes),
            Error::Pax {
                why: "a global header sets a name or a size"
            },
            "{key}"
        );
    }
}

#[test]
fn long_name_chains_are_refused() {
    let looped = tar(&[
        gnu_long(b'L', "a"),
        gnu_long(b'L', "b"),
        gnu_long(b'L', "c"),
        gnu_file("f", b""),
    ]);
    assert_eq!(
        refused(&looped),
        Error::Chain {
            why: "two long names in a row"
        }
    );
    let paxes = tar(&[
        pax(b'x', &[("path", "a")]),
        pax(b'x', &[("path", "b")]),
        file("f", b""),
    ]);
    assert_eq!(
        refused(&paxes),
        Error::Chain {
            why: "two pax headers in a row"
        }
    );
    let both = tar(&[
        gnu_long(b'L', "a"),
        pax(b'x', &[("path", "b")]),
        gnu_file("f", b""),
    ]);
    assert_eq!(
        refused(&both),
        Error::Chain {
            why: "an entry has both a pax path and a long name"
        }
    );
    let dangling = tar(&[file("f", b""), gnu_long(b'L', "a")]);
    assert_eq!(
        refused(&dangling),
        Error::Chain {
            why: "a long name or pax header has no entry after it"
        }
    );
    // A long name is read whatever the header's magic (Perl's Archive::Tar
    // writes them in ustar headers), and chained the same.
    let ustar_long = tar(&[
        with_data(header(b"././@LongLink", b'L', 2, false), b"a\0"),
        with_data(header(b"././@LongLink", b'L', 2, false), b"b\0"),
        file("f", b""),
    ]);
    assert_eq!(
        refused(&ustar_long),
        Error::Chain {
            why: "two long names in a row"
        }
    );
    let too_long = tar(&[gnu_long(b'L', &"n".repeat(5000)), gnu_file("f", b"")]);
    assert!(matches!(
        refused(&too_long),
        Error::Name {
            why: "it is too long",
            ..
        }
    ));
}

#[test]
fn damaged_headers_and_truncated_blocks_are_refused() {
    let mut h = header(b"f", b'0', 0, false);
    h[0] = b'g';
    assert_eq!(
        refused(&tar(&[file("a", b"1"), h.to_vec()])),
        Error::Checksum { at: 1024 }
    );
    let mut h = header(b"f", b'0', 0, false);
    set(&mut h, 257, b"nottar");
    assert!(matches!(refused(&tar(&[h.to_vec()])), Error::NotTar(_)));
    let whole = tar(&[file("a", &[5; 700]), file("b", b"bee")]);
    for cut in [0, 100, 511, 512, 513, 1023, 1024, 1536, 1600, 2048, 2560] {
        assert_eq!(refused(&whole[..cut]), Error::Truncated, "cut at {cut}");
        assert!(
            matches!(refused(&gzip(&whole[..cut])), Error::Truncated),
            "gzip cut at {cut}"
        );
    }
    // After one zero block, an entry would be hidden from a reader that
    // stops there.
    let mut after_one = [file("a", b"1"), vec![0; BLOCK]].concat();
    after_one.extend_from_slice(&file("hidden", b"2"));
    assert_eq!(
        refused(&after_one),
        Error::NotTar("there is data after its end")
    );
    // After two, the rest of their 10 KiB record is ignored, as tar does; past
    // the record, only zeros.
    let mut in_record = tar(&[file("a", b"1")]);
    in_record.extend_from_slice(&file("junk", b"2"));
    in_record.resize(10240, 0);
    assert!(Archive::open(&in_record, Limits::default()).is_ok());
    let mut past_record = tar(&[file("a", b"1")]);
    past_record.resize(10240, 0);
    past_record.extend_from_slice(&file("hidden", b"2"));
    assert_eq!(
        refused(&past_record),
        Error::NotTar("there is data after its end")
    );
    let folder_data = tar(&[with_data(header(b"d", b'5', 3, false), b"abc")]);
    assert_eq!(
        refused(&folder_data),
        Error::Damaged {
            name: "d".into(),
            why: "a folder says it holds data"
        }
    );
}

#[test]
fn duplicates_are_refused() {
    assert_eq!(
        refused(&tar(&[file("a", b"1"), file("a", b"2")])),
        Error::Duplicate { name: "a".into() }
    );
    assert!(matches!(
        refused(&tar(&[file("a", b"1"), file("a/b", b"2")])),
        Error::Duplicate { .. }
    ));
    assert!(matches!(
        refused(&tar(&[file("a/b", b"1"), file("a", b"2")])),
        Error::Duplicate { .. }
    ));
    assert!(matches!(
        refused(&tar(&[file("a", b"1"), folder("a/")])),
        Error::Duplicate { .. }
    ));
}

#[test]
fn caps_on_entries_and_sizes() {
    let limits = Limits {
        max_entries: 3,
        max_entry: 100,
        max_total: 150,
        ..Limits::default()
    };
    let many: Vec<_> = (0..4).map(|i| file(&format!("f{i}"), b"")).collect();
    assert_eq!(
        Archive::open(&tar(&many), limits).err(),
        Some(Error::TooManyEntries { count: 4, max: 3 })
    );
    let globals: Vec<_> = (0..4).map(|_| pax(b'g', &[("comment", "c")])).collect();
    assert!(matches!(
        Archive::open(&tar(&globals), limits).err(),
        Some(Error::TooManyEntries { .. })
    ));
    assert!(matches!(
        Archive::open(&tar(&[file("big", &[0; 101])]), limits).err(),
        Some(Error::TooLarge { .. })
    ));
    let two = tar(&[file("a", &[0; 80]), file("b", &[0; 80])]);
    assert!(matches!(
        Archive::open(&two, limits).err(),
        Some(Error::TooLarge { .. })
    ));
    // A size the header claims is refused before any of it is read.
    let mut h = header(b"huge", b'0', 0, false);
    set(&mut h, 124, b"77777777777\0");
    assert!(matches!(
        refused(&tar(&[h.to_vec()])),
        Error::TooLarge { .. }
    ));
}

#[test]
fn gzip_bombs_and_damage_are_refused() {
    // One file of zeros, 64 MiB inflated from about 64 KiB.
    let bomb = gzip(&tar(&[file("zeros", &vec![0; 64 << 20])]));
    assert!(bomb.len() < 200_000);
    assert_eq!(refused(&bomb), Error::Ratio);
    // Zeros after the end are the tar's padding, but not this many.
    let mut padded = tar(&[file("a", b"1")]);
    padded.resize(64 << 20, 0);
    assert_eq!(refused(&gzip(&padded)), Error::Ratio);
    let good = gzip(&tar(&[file("a", b"hello")]));
    let n = good.len();
    let mut crc = good.clone();
    crc[n - 8] ^= 1;
    assert_eq!(refused(&crc), Error::Gzip("its CRC-32 is wrong"));
    let mut size = good.clone();
    size[n - 4] ^= 1;
    assert_eq!(refused(&size), Error::Gzip("its size is wrong"));
    // NULs after the member are padding, up to 64 KiB; anything else is not.
    let mut nuls = good.clone();
    nuls.resize(n + 10_000, 0);
    assert!(Archive::open(&nuls, Limits::default()).is_ok());
    let mut too_many = good.clone();
    too_many.resize(n + (64 << 10) + 1, 0);
    assert_eq!(
        refused(&too_many),
        Error::Gzip("there are bytes after its stream")
    );
    let mut trailing = good.clone();
    trailing.push(1);
    assert_eq!(
        refused(&trailing),
        Error::Gzip("there are bytes after its stream")
    );
    assert_eq!(
        refused(&good[..n - 3]),
        Error::Gzip("it ends inside its trailer")
    );
    let mut method = good.clone();
    method[2] = 7;
    assert_eq!(refused(&method), Error::Gzip("it is not deflate"));
    let mut reserved = good.clone();
    reserved[3] = 0x20;
    assert_eq!(
        refused(&reserved),
        Error::Gzip("its header sets a reserved flag")
    );
    let mut hcrc = gzip_with(&tar(&[file("a", b"1")]), 0x0A);
    hcrc[22] ^= 1;
    assert_eq!(refused(&hcrc), Error::Gzip("its header's CRC is wrong"));
    assert_eq!(
        refused(&[0x1F, 0x8B, 8]),
        Error::Gzip("it ends inside its header")
    );
    let mut garbage = good[..10].to_vec();
    garbage.extend_from_slice(&[0xFF; 40]);
    assert!(matches!(refused(&garbage), Error::Gzip(_)));
}

#[test]
fn damaged_archives_never_panic() {
    let sample = tar(&[
        pax(b'x', &[("path", "p/q"), ("size", "5"), ("mtime", "1.5")]),
        file("x", b"hello"),
        gnu_long(b'L', "long/name"),
        gnu_file("y", b"why"),
        folder("d/"),
    ]);
    let check = |bytes: &[u8]| {
        if let Ok(a) = Archive::open(bytes, Limits::default()) {
            let mut tree = kaitar::Tree::default();
            a.extract(&mut tree)
                .expect("an archive that opens extracts");
        }
    };
    hostile::fuzz(&sample, 0x7A12, 20_000, check);
    hostile::truncations(&sample, |_, b| check(b));
    let gz = gzip(&sample);
    hostile::fuzz(&gz, 0x7A13, 20_000, check);
    hostile::truncations(&gz, |_, b| check(b));
    // Every number field, hit with every extreme value.
    hostile::sweep_fields(&sample[..1536], 0..512, |_, b| check(b));
}
