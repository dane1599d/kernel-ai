//! What the writer refuses, and what it costs: names, counts, sizes that
//! disagree with their data, a sink that fails, and files of 8 GiB.

#[path = "../../testkit/hostile.rs"]
mod hostile;
mod kit;

use kaitar::{Archive, Error, GzipWriter, Limits, Maker};
use kit::BLOCK;
use std::io::{self, Read, Write};

fn maker() -> Maker<Vec<u8>> {
    Maker::new(Vec::new(), Limits::default())
}

/// A source of `n` zeros.
struct Zeros(u64);

impl Read for Zeros {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = buf.len().min(self.0.min(usize::MAX as u64) as usize);
        buf[..n].fill(0);
        self.0 -= n as u64;
        Ok(n)
    }
}

/// A sink that counts what it is given and keeps the first `keep` bytes.
struct Head {
    head: Vec<u8>,
    keep: usize,
    total: u64,
}

impl Write for Head {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let room = self.keep.saturating_sub(self.head.len()).min(b.len());
        self.head.extend_from_slice(&b[..room]);
        self.total += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn names_that_could_escape_are_refused_and_nothing_is_written() {
    let bad = [
        "",
        "/",
        "/abs",
        "/etc/passwd",
        "..",
        ".",
        "a/..",
        "../a",
        "a/../b",
        "./a",
        "a/./b",
        "a//b",
        "a\0b",
        "a\\b",
        "C:/x",
        "a:b",
        "a\nb",
        "a\u{7f}b",
        "a/b/",
        "//",
    ];
    for name in bad {
        let mut m = maker();
        for r in [
            m.file_bytes(name, 0o644, 1, b"x"),
            m.symlink(name, 0o777, 1, "t"),
        ] {
            assert!(matches!(r, Err(Error::Name { .. })), "{name:?}: {r:?}");
        }
        // Nothing written, nothing taken: it goes on.
        assert_eq!(m.count(), 0);
        m.file_bytes("ok", 0o644, 1, b"x").unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(bytes.len(), 4 * BLOCK, "{name:?}");
    }
    let mut m = maker();
    for name in ["a\0", "/a/", "..", "x/../y", "", "a//"] {
        assert!(
            matches!(m.dir(name, 0o755, 1), Err(Error::Name { .. })),
            "{name:?}"
        );
    }
    let deep = vec!["d"; 33].join("/");
    assert!(matches!(
        m.file_bytes(&deep, 0o644, 1, b""),
        Err(Error::Name {
            why: "it is too deep",
            ..
        })
    ));
    let long = "n".repeat(256);
    assert!(matches!(
        m.file_bytes(&long, 0o644, 1, b""),
        Err(Error::Name {
            why: "a part of it is too long",
            ..
        })
    ));
    let long = format!("{0}/{0}/{0}/{0}/z", "n".repeat(255));
    assert!(matches!(
        m.file_bytes(&long, 0o644, 1, b""),
        Err(Error::Name {
            why: "it is too long",
            ..
        })
    ));
    assert_eq!(m.finish().unwrap().len(), 2 * BLOCK);
}

#[test]
fn a_file_name_ending_in_a_slash_is_refused() {
    let mut m = maker();
    assert!(matches!(
        m.file_bytes("f/", 0o644, 1, b"x"),
        Err(Error::Name { .. })
    ));
    assert!(matches!(
        m.symlink("l/", 0o777, 1, "t"),
        Err(Error::Name { .. })
    ));
}

#[test]
fn duplicates_are_refused() {
    let mut m = maker();
    m.file_bytes("a", 0o644, 1, b"1").unwrap();
    m.dir("d", 0o755, 1).unwrap();
    m.file_bytes("d/f", 0o644, 1, b"1").unwrap();
    for r in [
        m.file_bytes("a", 0o644, 1, b"2"),
        m.dir("a", 0o755, 1),
        m.dir("d/", 0o755, 1),
        m.file_bytes("d", 0o644, 1, b""),
        m.file_bytes("a/b", 0o644, 1, b""),
        m.symlink("a", 0o777, 1, "x"),
        m.file_bytes("d/f/g", 0o644, 1, b""),
    ] {
        assert!(matches!(r, Err(Error::Duplicate { .. })), "{r:?}");
    }
    // A file with entries under it, in the other order.
    m.file_bytes("x/y", 0o644, 1, b"").unwrap();
    assert!(matches!(
        m.file_bytes("x", 0o644, 1, b""),
        Err(Error::Duplicate { .. })
    ));
    let bytes = m.finish().unwrap();
    let paths: Vec<_> = Archive::open(&bytes, Limits::default())
        .unwrap()
        .entries()
        .iter()
        .map(|e| e.path.clone())
        .collect();
    assert_eq!(paths, ["a", "d", "d/f", "x/y"]);
}

#[test]
fn the_entry_count_is_capped_as_the_reader_counts() {
    let cap = |max_entries| Limits {
        max_entries,
        ..Limits::default()
    };
    let mut m = Maker::new(Vec::new(), cap(5));
    for i in 0..5 {
        m.dir(&format!("d{i}"), 0o755, 1).unwrap();
    }
    assert_eq!(
        m.dir("d5", 0o755, 1),
        Err(Error::TooManyEntries { count: 6, max: 5 })
    );
    assert_eq!(m.count(), 5);
    let bytes = m.finish().unwrap();
    assert_eq!(Archive::open(&bytes, cap(5)).unwrap().entries().len(), 5);
    // The folders a name implies count too: a/b/c is three.
    let mut m = Maker::new(Vec::new(), cap(3));
    m.file_bytes("a/b/c", 0o644, 1, b"").unwrap();
    assert_eq!(
        m.file_bytes("z", 0o644, 1, b""),
        Err(Error::TooManyEntries { count: 4, max: 3 })
    );
    // A refused entry takes nothing, not even the folders it implied.
    assert_eq!(
        m.file_bytes("q/r/s", 0o644, 1, b""),
        Err(Error::TooManyEntries { count: 4, max: 3 })
    );
    assert_eq!(m.count(), 3);
    let bytes = m.finish().unwrap();
    assert!(Archive::open(&bytes, cap(3)).is_ok());
    assert!(matches!(
        Archive::open(&bytes, cap(2)),
        Err(Error::TooManyEntries { .. })
    ));
    // The cap at 0.
    let mut m = Maker::new(Vec::new(), cap(0));
    assert!(matches!(
        m.dir("a", 0o755, 1),
        Err(Error::TooManyEntries { count: 1, max: 0 })
    ));
}

#[test]
fn data_that_disagrees_with_the_size_is_refused_by_name() {
    for (size, data, want) in [
        (
            10u64,
            4usize,
            Error::DataShort {
                name: "f".into(),
                size: 10,
                got: 4,
            },
        ),
        (
            10,
            0,
            Error::DataShort {
                name: "f".into(),
                size: 10,
                got: 0,
            },
        ),
        (
            4,
            10,
            Error::DataLong {
                name: "f".into(),
                size: 4,
            },
        ),
        (
            0,
            1,
            Error::DataLong {
                name: "f".into(),
                size: 0,
            },
        ),
        (
            512,
            513,
            Error::DataLong {
                name: "f".into(),
                size: 512,
            },
        ),
        (
            70_000,
            69_999,
            Error::DataShort {
                name: "f".into(),
                size: 70_000,
                got: 69_999,
            },
        ),
    ] {
        let mut m = maker();
        let bytes = vec![5u8; data];
        assert_eq!(m.file("f", 0o644, 1, size, &mut &bytes[..]), Err(want));
        // The writer is spent: what was written is not an archive.
        assert!(matches!(m.dir("d", 0o755, 1), Err(Error::Io(_))));
        assert!(matches!(m.finish(), Err(Error::Io(_))));
    }
    // Equal, at the block edges, is fine.
    for n in [0usize, 1, 511, 512, 513, 65_535, 65_536, 65_537] {
        let bytes = vec![5u8; n];
        let mut m = maker();
        m.file("f", 0o644, 1, n as u64, &mut &bytes[..]).unwrap();
        assert_eq!(kit::open(&m.finish().unwrap()).unwrap().files["f"], bytes);
    }
}

#[test]
fn a_source_that_fails_or_is_interrupted() {
    struct Flaky(u8);
    impl Read for Flaky {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.0 += 1;
            match self.0 {
                1 | 3 => Err(io::ErrorKind::Interrupted.into()),
                2 => {
                    buf[..3].copy_from_slice(b"abc");
                    Ok(3)
                }
                _ => Ok(0),
            }
        }
    }
    let mut m = maker();
    m.file("f", 0o644, 1, 3, &mut Flaky(0)).unwrap();
    assert_eq!(kit::open(&m.finish().unwrap()).unwrap().files["f"], b"abc");
    struct Broken;
    impl Read for Broken {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::other("disk gone"))
        }
    }
    let mut m = maker();
    assert_eq!(
        m.file("f", 0o644, 1, 3, &mut Broken),
        Err(Error::Io("disk gone".into()))
    );
    assert!(matches!(
        m.file_bytes("g", 0o644, 1, b""),
        Err(Error::Io(_))
    ));
}

#[test]
fn a_sink_that_fails_spends_the_writer() {
    struct Fails(usize);
    impl Write for Fails {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            match self.0.checked_sub(b.len()) {
                Some(left) => {
                    self.0 = left;
                    Ok(b.len())
                }
                None => Err(io::Error::other("no room")),
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    for room in [0, 100, 600, 1500] {
        let mut m = Maker::new(Fails(room), Limits::default());
        let r = m.file_bytes("f", 0o644, 1, &[1; 600]);
        assert_eq!(r, Err(Error::Io("no room".into())), "{room}");
        assert!(matches!(m.dir("d", 0o755, 1), Err(Error::Io(_))));
    }
    // Room for the headers and not the end.
    let mut m = Maker::new(Fails(512), Limits::default());
    m.dir("d", 0o755, 1).unwrap();
    assert!(matches!(m.finish(), Err(Error::Io(_))));
}

#[test]
fn modes_times_and_links_that_cannot_be_stored_are_refused() {
    let mut m = maker();
    for mode in [0o10000, 0o100644, u32::MAX] {
        assert!(matches!(
            m.file_bytes("f", mode, 1, b""),
            Err(Error::Field { field: "mode", .. })
        ));
        assert!(matches!(m.dir("d", mode, 1), Err(Error::Field { .. })));
    }
    for mtime in [
        i64::MIN,
        i64::MAX,
        1_000_000_000_000_000_000,
        -1_000_000_000_000_000_000,
    ] {
        assert!(matches!(
            m.file_bytes("f", 0o644, mtime, b""),
            Err(Error::Field { field: "time", .. })
        ));
    }
    assert_eq!(m.count(), 0);
    m.dir("d", 0o755, 1).unwrap();
    for target in [
        "",
        "/etc",
        "..",
        "../x",
        "a/../../x",
        "a//b",
        ".",
        "./x",
        "x/.",
        "x/../y",
        "a/..",
        "up/..",
        "t\0",
        "a/",
        "x\n",
    ] {
        // At the root `..` climbs out; under `d` one is fine.
        let r = m.symlink("l", 0o777, 1, target);
        assert!(
            matches!(r, Err(Error::Field { field: "link", .. })),
            "{target:?}: {r:?}"
        );
    }
    for (i, target) in ["x", "a/b/c", "x.y/z"].into_iter().enumerate() {
        m.symlink(&format!("d/{i}"), 0o777, 1, target).unwrap();
    }
    m.symlink("d/up", 0o777, 1, "../x").unwrap();
    m.symlink("d/e/up2", 0o777, 1, "../../x").unwrap();
    assert!(m.symlink("d/e2/up3", 0o777, 1, "../../../x").is_err());
    assert!(m.symlink("d/long", 0o777, 1, &"t".repeat(1025)).is_err());
}

#[test]
fn a_chain_of_links_cannot_climb_out() {
    // `up` to `.`, then `esc` to `up/..`: the root's parent once extracted.
    let mut m = maker();
    assert!(matches!(
        m.symlink("up", 0o777, 1, "."),
        Err(Error::Field { field: "link", .. })
    ));
    m.symlink("up", 0o777, 1, "x").unwrap();
    assert!(matches!(
        m.symlink("esc", 0o777, 1, "up/.."),
        Err(Error::Field { field: "link", .. })
    ));
    // `d` to `a/..` is `.` again, and `d/..` after it climbs.
    assert!(m.symlink("d", 0o777, 1, "a/..").is_err());
    assert!(m.symlink("e", 0o777, 1, "d/..").is_err());
    // Leading `..` counted against the link's depth is all that is left.
    m.dir("p", 0o755, 1).unwrap();
    m.dir("p/q", 0o755, 1).unwrap();
    m.symlink("p/q/ok", 0o777, 1, "../../x").unwrap();
    m.symlink("p/ok2", 0o777, 1, "../x/y").unwrap();
    assert!(m.symlink("p/q/bad", 0o777, 1, "../../../x").is_err());
    assert!(m.symlink("p/bad2", 0o777, 1, "../../x").is_err());
    assert!(m.symlink("p/bad3", 0o777, 1, "../x/../y").is_err());
}

#[test]
fn sizes_over_the_limits_are_refused_before_data_is_read() {
    struct Never;
    impl Read for Never {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            panic!("read");
        }
    }
    let limits = Limits {
        max_entry: 1000,
        max_total: 1500,
        ..Limits::default()
    };
    let mut m = Maker::new(Vec::new(), limits);
    assert_eq!(
        m.file("big", 0o644, 1, 1001, &mut Never),
        Err(Error::TooLarge {
            name: "big".into(),
            size: 1001,
            max: 1000
        })
    );
    m.file_bytes("a", 0o644, 1, &[1; 1000]).unwrap();
    assert_eq!(
        m.file("b", 0o644, 1, 501, &mut Never),
        Err(Error::TooLarge {
            name: "everything in it".into(),
            size: 1501,
            max: 1500
        })
    );
    m.file_bytes("b", 0o644, 1, &[1; 500]).unwrap();
    let bytes = m.finish().unwrap();
    assert!(Archive::open(&bytes, limits).is_ok());
    // The reader at one byte less refuses it.
    let one_less = Limits {
        max_total: 1499,
        ..limits
    };
    assert!(matches!(
        Archive::open(&bytes, one_less),
        Err(Error::TooLarge { .. })
    ));
}

/// The ustar size field of the header after the `n` blocks before it.
fn size_field(head: &[u8], n: usize) -> &[u8] {
    &head[n * BLOCK + 124..n * BLOCK + 135]
}

#[test]
fn eight_gib_less_one_is_ustar_and_eight_gib_is_a_pax_size() {
    let big = Limits {
        max_entry: u64::MAX,
        max_total: u64::MAX,
        ..Limits::default()
    };
    let eight = 8u64 << 30;
    let size = eight - 1;
    let sink = Head {
        head: Vec::new(),
        keep: 4 * BLOCK,
        total: 0,
    };
    let mut m = Maker::new(sink, big);
    m.file("f", 0o644, 1, size, &mut Zeros(size)).unwrap();
    let sink = m.finish().unwrap();
    let head = &sink.head;
    // One header, the data padded to blocks, and the end.
    assert_eq!(sink.total, BLOCK as u64 + eight + 2 * BLOCK as u64);
    assert_eq!(head[156], b'0');
    assert_eq!(size_field(head, 0), b"77777777777");
    // The reader sees the size, and the data after it is cut.
    assert_eq!(Archive::open(&head[..], big).err(), Some(Error::Truncated));
    let small = Limits {
        max_entry: 1 << 30,
        ..big
    };
    assert_eq!(
        Archive::open(&head[..], small).err(),
        Some(Error::TooLarge {
            name: "f".into(),
            size,
            max: 1 << 30
        })
    );
    // 8 GiB and up: a pax size, under the largest ustar size field, which
    // the reader takes in its place. The data is cut short here (a round
    // trip is below); the headers are written before it.
    for (size, record) in [
        (eight, &b"19 size=8589934592\n"[..]),
        (eight + 1, b"19 size=8589934593\n"),
        (u64::MAX, b"29 size=18446744073709551615\n"),
    ] {
        let mut sink = Head {
            head: Vec::new(),
            keep: 4 * BLOCK,
            total: 0,
        };
        let mut m = Maker::new(&mut sink, big);
        assert_eq!(
            m.file("f", 0o644, 1, size, &mut Zeros(0)),
            Err(Error::DataShort {
                name: "f".into(),
                size,
                got: 0
            })
        );
        drop(m);
        let head = &sink.head;
        assert_eq!(head.len(), 3 * BLOCK);
        assert_eq!(head[156], b'x');
        assert!(head[BLOCK..].starts_with(record));
        assert_eq!(head[2 * BLOCK + 156], b'0');
        assert_eq!(size_field(head, 2), b"77777777777");
        assert_eq!(Archive::open(head, big).err(), Some(Error::Truncated));
        assert_eq!(
            Archive::open(head, small).err(),
            Some(Error::TooLarge {
                name: "f".into(),
                size,
                max: 1 << 30
            })
        );
    }
}

#[test]
fn a_file_past_8_gib_reads_back_through_gzip() {
    // 8 GiB and a byte of zeros, gzipped as it is written (about 8 MiB), so
    // no buffer holds it, then read back streamed. Zeros pack about 1000:1,
    // so the ratio guard is lifted.
    let size = (8u64 << 30) + 1;
    let limits = Limits {
        max_entry: u64::MAX,
        max_total: u64::MAX,
        max_ratio: u64::MAX,
        ..Limits::default()
    };
    let mut m = Maker::new(GzipWriter::new(Vec::new()), limits);
    m.file("big", 0o644, 1, size, &mut Zeros(size)).unwrap();
    m.file_bytes("after", 0o644, 1, b"after").unwrap();
    let gz = m.finish().unwrap().finish().unwrap();
    assert!(gz.len() < 16 << 20, "{} bytes", gz.len());
    let (list, peak) = hostile::peak_alloc(|| {
        Archive::open(&gz, limits).map(|a| {
            a.entries()
                .iter()
                .map(|e| (e.path.clone(), e.size))
                .collect::<Vec<_>>()
        })
    });
    assert_eq!(
        list,
        Ok(vec![("big".to_string(), size), ("after".to_string(), 5)])
    );
    assert!(peak < 256 << 10, "{peak} bytes");
}

#[test]
fn what_it_costs_is_fixed_whatever_the_file() {
    let size = 64u64 << 20;
    let (r, peak) = hostile::peak_alloc(|| {
        let sink = Head {
            head: Vec::new(),
            keep: 0,
            total: 0,
        };
        let mut m = Maker::new(sink, Limits::default());
        m.file("f", 0o644, 1, size, &mut Zeros(size)).unwrap();
        m.finish().unwrap().total
    });
    assert_eq!(r, size + 3 * BLOCK as u64);
    assert!(peak < 100 << 10, "{peak} bytes");
    // Through gzip: the compressor's state and its buffer.
    let (len, peak) = hostile::peak_alloc(|| {
        let sink = Head {
            head: Vec::new(),
            keep: 0,
            total: 0,
        };
        let mut m = Maker::new(GzipWriter::new(sink), Limits::default());
        m.file("f", 0o644, 1, size, &mut Zeros(size)).unwrap();
        m.finish().unwrap().finish().unwrap().total
    });
    assert!(len < 1 << 20, "{len}");
    assert!(peak < 1 << 20, "{peak} bytes");
}
