//! Archives made by [`kaitar::Maker`], read back through kaitar's own reader.

#[path = "../../testkit/hostile.rs"]
mod hostile;
mod kit;

use kaitar::{Archive, GzipWriter, Kind, Limits, Maker};
use kit::BLOCK;

fn maker() -> Maker<Vec<u8>> {
    Maker::new(Vec::new(), Limits::default())
}

fn list(bytes: &[u8]) -> Vec<(String, Kind, u64, i64)> {
    Archive::open(bytes, Limits::default())
        .unwrap()
        .entries()
        .iter()
        .map(|e| (e.path.clone(), e.kind, e.size, e.mtime))
        .collect()
}

/// The type flag of the block at `n`.
fn flag(bytes: &[u8], n: usize) -> u8 {
    bytes[n * BLOCK + 156]
}

fn field(bytes: &[u8], at: usize, len: usize) -> &[u8] {
    let f = &bytes[at..at + len];
    &f[..f.iter().position(|&b| b == 0).unwrap_or(len)]
}

#[test]
fn files_and_folders_read_back() {
    let mut m = maker();
    m.dir("docs", 0o755, 1_700_000_000).unwrap();
    m.file_bytes("docs/a.txt", 0o644, 1_700_000_001, b"alpha")
        .unwrap();
    m.file_bytes("b.txt", 0o600, 0, b"").unwrap();
    m.file_bytes("c/d/e.bin", 0o755, 5, &[7; 1000]).unwrap();
    m.dir("empty/", 0o700, 9).unwrap();
    let bytes = m.finish().unwrap();
    assert_eq!(bytes.len() % BLOCK, 0);
    assert!(bytes.ends_with(&[0; 2 * BLOCK]));
    // One header a plain entry, and the data in whole blocks.
    assert_eq!(bytes.len(), (1 + 2 + 1 + 3 + 1 + 2) * BLOCK);
    assert_eq!(
        list(&bytes),
        [
            ("docs".into(), Kind::Folder, 0, 1_700_000_000),
            ("docs/a.txt".into(), Kind::File, 5, 1_700_000_001),
            ("b.txt".into(), Kind::File, 0, 0),
            ("c/d/e.bin".into(), Kind::File, 1000, 5),
            ("empty".into(), Kind::Folder, 0, 9),
        ]
    );
    let tree = kit::open(&bytes).unwrap();
    assert_eq!(tree.files["docs/a.txt"], b"alpha");
    assert_eq!(tree.files["c/d/e.bin"], [7; 1000]);
    assert!(tree.files["b.txt"].is_empty());
    for f in ["docs", "c", "c/d", "empty"] {
        assert!(tree.folders.contains(f), "{f}");
    }
}

#[test]
fn modes_and_headers_are_as_tar_writes_them() {
    let mut m = maker();
    m.file_bytes("f", 0o4755, 7, b"x").unwrap();
    m.dir("d", 0o1777, 7).unwrap();
    let bytes = m.finish().unwrap();
    assert_eq!(field(&bytes, 100, 8), b"0004755");
    assert_eq!(field(&bytes, 124, 12), b"00000000001");
    assert_eq!(field(&bytes, 136, 12), b"00000000007");
    assert_eq!(&bytes[257..265], b"ustar\x0000");
    assert_eq!(flag(&bytes, 0), b'0');
    assert_eq!(field(&bytes, 2 * BLOCK + 100, 8), b"0001777");
    assert_eq!(field(&bytes, 2 * BLOCK, 100), b"d/");
    assert_eq!(flag(&bytes, 2), b'5');
    // Its checksum, summed as unsigned bytes with its field as spaces.
    let mut head = bytes[..BLOCK].to_vec();
    let stored = u32::from_str_radix(std::str::from_utf8(field(&head, 148, 7)).unwrap(), 8);
    head[148..156].fill(b' ');
    assert_eq!(stored, Ok(head.iter().map(|&b| u32::from(b)).sum()));
}

#[test]
fn the_same_entries_make_the_same_bytes() {
    let make = || {
        let mut m = maker();
        m.dir("a", 0o755, 3).unwrap();
        m.file_bytes("a/é", 0o644, -3, b"1").unwrap();
        m.finish().unwrap()
    };
    assert_eq!(make(), make());
}

#[test]
fn an_empty_archive_is_two_zero_blocks() {
    let bytes = maker().finish().unwrap();
    assert_eq!(bytes, [0; 2 * BLOCK]);
    assert!(list(&bytes).is_empty());
}

#[test]
fn a_name_of_100_bytes_fits_and_101_does_not() {
    for (name, pax) in [("a".repeat(99), false), ("a".repeat(100), false)] {
        let mut m = maker();
        m.file_bytes(&name, 0o644, 1, b"z").unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0) == b'x', pax);
        assert_eq!(bytes.len(), 4 * BLOCK, "{}", name.len());
        assert_eq!(list(&bytes)[0].0, name);
    }
    // 101 bytes with no `/` to split at: pax.
    let name = "a".repeat(101);
    let mut m = maker();
    m.file_bytes(&name, 0o644, 1, b"z").unwrap();
    let bytes = m.finish().unwrap();
    assert_eq!(flag(&bytes, 0), b'x');
    assert_eq!(flag(&bytes, 2), b'0');
    assert_eq!(bytes.len(), 6 * BLOCK);
    assert!(
        String::from_utf8_lossy(&bytes[BLOCK..2 * BLOCK]).contains(&format!("path={name}\n")),
        "the pax path"
    );
    assert_eq!(list(&bytes)[0].0, name);
    // 101 with a `/`: the prefix, no pax.
    let name = format!("dir/{}", "b".repeat(97));
    let mut m = maker();
    m.file_bytes(&name, 0o644, 1, b"z").unwrap();
    let bytes = m.finish().unwrap();
    assert_eq!(flag(&bytes, 0), b'0');
    assert_eq!(field(&bytes, 345, 155), b"dir");
    assert_eq!(field(&bytes, 0, 100), "b".repeat(97).as_bytes());
    assert_eq!(list(&bytes)[0].0, name);
    // A folder's `/` counts toward the 100.
    for (len, pax) in [(99, false), (100, true)] {
        let name = "d".repeat(len);
        let mut m = maker();
        m.dir(&name, 0o755, 1).unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0) == b'x', pax, "{len}");
        assert_eq!(list(&bytes)[0].0, name);
    }
}

#[test]
fn a_path_of_256_bytes_splits_and_257_is_pax() {
    // 155 of prefix, a `/`, 100 of name.
    let prefix = format!("{}/{}", "p".repeat(77), "q".repeat(77));
    assert_eq!(prefix.len(), 155);
    let name = format!("{prefix}/{}", "n".repeat(100));
    assert_eq!(name.len(), 256);
    let mut m = maker();
    m.file_bytes(&name, 0o644, 1, b"z").unwrap();
    let bytes = m.finish().unwrap();
    assert_eq!(flag(&bytes, 0), b'0');
    assert_eq!(field(&bytes, 345, 155), prefix.as_bytes());
    assert_eq!(list(&bytes)[0].0, name);
    // One byte more: the name, or the prefix, is too long.
    {
        let long = format!("{prefix}/{}", "n".repeat(101));
        let mut m = maker();
        m.file_bytes(&long, 0o644, 1, b"z").unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0), b'x', "{}", long.len());
        assert_eq!(list(&bytes)[0].0, long);
    }
    // Only slashes that leave a prefix too long, or a name too long.
    for long in [
        format!("{}/{}", "x".repeat(156), "y".repeat(10)),
        format!("{}/{}", "x".repeat(150), "y".repeat(105)),
    ] {
        let mut m = maker();
        m.file_bytes(&long, 0o644, 1, b"z").unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0), b'x', "{}", long.len());
        assert_eq!(list(&bytes)[0].0, long);
    }
    // The longest name kaizip takes.
    let longest = format!("{0}/{0}/{0}/{1}/k", "m".repeat(255), "m".repeat(254));
    assert_eq!(longest.len(), 1024);
    let mut m = maker();
    m.file_bytes(&longest, 0o644, 1, b"z").unwrap();
    assert_eq!(list(&m.finish().unwrap())[0].0, longest);
}

#[test]
fn a_name_that_is_not_ascii_is_a_pax_path() {
    for name in ["café.txt", "dir/ü/日本語.txt", "x/😀"] {
        let mut m = maker();
        m.file_bytes(name, 0o644, 1, b"z").unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0), b'x', "{name}");
        // The ustar header holds an ASCII stand-in.
        assert!(field(&bytes, 2 * BLOCK, 100).is_ascii());
        assert_eq!(list(&bytes)[0].0, name);
    }
    let mut m = maker();
    m.dir("ünï/", 0o755, 1).unwrap();
    assert_eq!(list(&m.finish().unwrap())[0].0, "ünï");
}

#[test]
fn times_past_ustars_range_are_pax() {
    let max = (1i64 << 33) - 1;
    for (mtime, pax) in [
        (0, false),
        (1, false),
        (max, false),
        (max + 1, true),
        (-1, true),
        (i64::from(i32::MIN), true),
        (999_999_999_999_999_999, true),
        (-999_999_999_999_999_999, true),
    ] {
        let mut m = maker();
        m.file_bytes("f", 0o644, mtime, b"z").unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0) == b'x', pax, "{mtime}");
        assert_eq!(list(&bytes)[0].3, mtime, "{mtime}");
    }
}

#[test]
fn a_symbolic_link_is_written_as_one_and_refused_by_the_reader() {
    let mut m = maker();
    m.dir("d", 0o755, 1).unwrap();
    m.symlink("d/l", 0o777, 1, "../x").unwrap();
    let bytes = m.finish().unwrap();
    assert_eq!(flag(&bytes, 1), b'2');
    assert_eq!(field(&bytes, BLOCK + 157, 100), b"../x");
    assert_eq!(field(&bytes, BLOCK, 100), b"d/l");
    assert_eq!(
        Archive::open(&bytes, Limits::default()).err(),
        Some(kaitar::Error::Special {
            name: "d/l".into(),
            kind: "a symbolic link"
        })
    );
    // A target past 100 bytes, or not ASCII, is a pax linkpath.
    for target in [format!("{}x", "t/".repeat(60)), "naïve".into()] {
        let mut m = maker();
        m.symlink("l", 0o777, 1, &target).unwrap();
        let bytes = m.finish().unwrap();
        assert_eq!(flag(&bytes, 0), b'x');
        assert!(
            String::from_utf8_lossy(&bytes[BLOCK..2 * BLOCK])
                .contains(&format!("linkpath={target}\n"))
        );
        assert_eq!(flag(&bytes, 2), b'2');
        assert!(Archive::open(&bytes, Limits::default()).is_err());
    }
}

#[test]
fn a_tar_gz_reads_back() {
    let noise: Vec<u8> = (0..3u32 << 20)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let text = b"the quick brown fox ".repeat(50_000);
    let mut m = Maker::new(GzipWriter::new(Vec::new()), Limits::default());
    m.dir("d", 0o755, 1).unwrap();
    m.file_bytes("d/noise", 0o644, 2, &noise).unwrap();
    m.file_bytes("d/text", 0o644, 3, &text).unwrap();
    m.file_bytes("é", 0o644, 4, b"").unwrap();
    let gz = m.finish().unwrap().finish().unwrap();
    assert_eq!(&gz[..4], [0x1F, 0x8B, 8, 0]);
    let tree = kit::open(&gz).unwrap();
    assert_eq!(tree.files["d/noise"], noise);
    assert_eq!(tree.files["d/text"], text);
    assert!(tree.files["é"].is_empty());
    assert!(gz.len() < noise.len() + 100_000);
    let again = {
        let mut m = Maker::new(GzipWriter::new(Vec::new()), Limits::default());
        m.dir("d", 0o755, 1).unwrap();
        m.file_bytes("d/noise", 0o644, 2, &noise).unwrap();
        m.file_bytes("d/text", 0o644, 3, &text).unwrap();
        m.file_bytes("é", 0o644, 4, b"").unwrap();
        m.finish().unwrap().finish().unwrap()
    };
    assert_eq!(gz, again);
    // An empty one, too.
    let gz = Maker::new(GzipWriter::new(Vec::new()), Limits::default())
        .finish()
        .unwrap()
        .finish()
        .unwrap();
    assert!(
        Archive::open(&gz, Limits::default())
            .unwrap()
            .entries()
            .is_empty()
    );
}

#[test]
fn many_made_archives_read_back_as_given() {
    let mut rng = hostile::XorShift::new(0x7A5);
    let words = ["a", "bb", "é", "日本", "x y", "n".repeat(90).leak(), "q"];
    let times = [0, 1, 1_700_000_000, -5, (1 << 33) - 1, 1 << 33, -(1 << 40)];
    for _ in 0..300 {
        let mut m = maker();
        let mut given: Vec<(String, Kind, Vec<u8>, i64)> = Vec::new();
        for _ in 0..rng.below(12) {
            let parts: Vec<&str> = (0..1 + rng.below(4))
                .map(|_| words[rng.below(words.len())])
                .collect();
            let path = parts.join("/");
            let mtime = times[rng.below(times.len())];
            let data: Vec<u8> = (0..rng.below(1300)).map(|i| i as u8).collect();
            let dir = rng.below(3) == 0;
            let made = if dir {
                m.dir(&path, 0o755, mtime)
            } else {
                m.file_bytes(&path, 0o644, mtime, &data)
            };
            match made {
                Ok(()) if dir => given.push((path, Kind::Folder, Vec::new(), mtime)),
                Ok(()) => given.push((path, Kind::File, data, mtime)),
                // A name taken: the maker said so and went on.
                Err(kaitar::Error::Duplicate { .. }) => {}
                Err(e) => panic!("{path}: {e}"),
            }
        }
        let count = m.count();
        let bytes = m.finish().unwrap();
        let archive = Archive::open(&bytes, Limits::default()).unwrap();
        let got: Vec<_> = archive
            .entries()
            .iter()
            .map(|e| (&e.path, e.kind, e.mtime))
            .collect();
        let want: Vec<_> = given.iter().map(|(p, k, _, t)| (p, *k, *t)).collect();
        assert_eq!(got, want);
        let tree = kit::open(&bytes).unwrap();
        for (path, kind, data, _) in &given {
            if *kind == Kind::File {
                assert_eq!(&tree.files[path], data);
            }
        }
        // The count is the reader's: it takes the archive at that cap, and
        // not at one less.
        let at = |max_entries| Limits {
            max_entries,
            ..Limits::default()
        };
        assert!(Archive::open(&bytes, at(count)).is_ok());
        if count > 0 {
            assert!(matches!(
                Archive::open(&bytes, at(count - 1)),
                Err(kaitar::Error::TooManyEntries { .. })
            ));
        }
    }
}
