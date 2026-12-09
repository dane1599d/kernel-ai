//! A hostile stream: damage anywhere, sizes and counts that lie, caps, and a
//! source that fails.

mod common;
use common::*;
use kaibackup::{Error, Limits, ReadError, Source, verify};

#[test]
fn every_prefix_of_a_stream_is_refused_and_only_the_whole_is_taken() {
    let s = sample(lim());
    for n in 0..s.len() {
        assert_eq!(refused(&s[..n]), Error::Truncated, "prefix {n}");
    }
    assert!(plan(&s).is_ok());
    assert_eq!(refused(&s[..s.len() - 1]), Error::Truncated);
    assert_eq!(refused(&s[..0]), Error::Truncated);
}

#[test]
fn every_flipped_bit_is_refused() {
    let s = sample(lim());
    for i in 0..s.len() {
        for bit in [1u8, 2, 4, 8, 16, 32, 64, 128] {
            let mut t = s.clone();
            t[i] ^= bit;
            assert!(plan(&t).is_err(), "byte {i} bit {bit:#x}");
        }
    }
}

#[test]
fn a_flipped_chunk_byte_is_a_chunk_hash_error() {
    let s = sample(lim());
    let at = s.windows(5).position(|w| w == b"hello").unwrap();
    let mut t = s.clone();
    t[at + 1] ^= 1;
    assert_eq!(refused(&t), Error::ChunkHash);
    // Flip the stored hash instead.
    let mut t = s.clone();
    t[at + 5] ^= 1;
    assert_eq!(refused(&t), Error::ChunkHash);
}

#[test]
fn trailing_bytes_and_a_second_trailer() {
    let mut s = sample(lim());
    s.push(0);
    assert_eq!(refused(&s), Error::TrailingBytes);
    let mut s = sample(lim());
    let t = s[s.len() - 41..].to_vec();
    s.extend_from_slice(&t);
    assert_eq!(refused(&s), Error::TrailingBytes);
}

#[test]
fn the_header() {
    let s = sample(lim());
    let mut t = s.clone();
    t[0] = b'X';
    assert_eq!(refused(&t), Error::BadMagic);
    for v in [0u16, 2, 0x0100, 0xFFFF] {
        let mut t = s.clone();
        t[8..10].copy_from_slice(&v.to_le_bytes());
        assert_eq!(refused(&t), Error::UnknownVersion(v), "{v}");
    }
    let mut t = s.clone();
    t[10] = 1;
    assert_eq!(refused(&t), Error::BadFlags);
    assert_eq!(refused(b"KAIBKUP"), Error::Truncated);
    let mut r = Raw::new();
    r.b.push(9);
    assert_eq!(refused(&r.end()), Error::BadTag(9));
    let mut r = Raw::new();
    r.b.push(0);
    assert_eq!(refused(&r.end()), Error::BadTag(0));
}

#[test]
fn a_size_that_disagrees_with_the_chunks() {
    // Chunks longer than the size.
    let mut r = Raw::new();
    r.file("f", 4).chunk(b"12345");
    assert_eq!(refused(&r.end()), Error::SizeMismatch);
    // Chunks that add up to more.
    let mut r = Raw::new();
    r.file("f", 4).chunk(b"123").chunk(b"45");
    assert_eq!(refused(&r.end()), Error::SizeMismatch);
    // Fewer: the next thing read is not a chunk.
    let mut r = Raw::new();
    r.file("f", 8).chunk(b"1234");
    // (The trailer's tag and count read as a chunk length, 510, over the 4 left.)
    assert_eq!(refused(&r.end()), Error::SizeMismatch);
    // A size with no chunks at all.
    let mut r = Raw::new();
    r.file("f", 1);
    assert_eq!(refused(&r.end()), Error::SizeMismatch);
    // A size of zero with a chunk after: the chunk reads as an entry whose
    // mode is over 12 bits.
    let mut r = Raw::new();
    r.file("f", 0).chunk(b"x");
    assert_eq!(refused(&r.end()), Error::BadMode);
    // A zero-length chunk is not a way to stall.
    let mut r = Raw::new();
    r.file("f", 1).chunk(b"");
    assert_eq!(refused(&r.end()), Error::BadChunk);
}

#[test]
fn a_trailer_count_that_is_wrong() {
    let mut r = Raw::new();
    r.dir("a").dir("b");
    for c in [0, 1, 3, u64::MAX, 10_000_000] {
        assert_eq!(refused(&r.end_with(c, None)), Error::CountMismatch, "{c}");
    }
    // A wrong root, with the right count.
    assert_eq!(refused(&r.end_with(2, Some([0; 32]))), Error::RootMismatch);
    assert!(plan(&r.end()).is_ok());
}

#[test]
fn the_root_covers_the_entries() {
    // A stream whose chunk hashes are fine but whose mode was changed.
    let s = sample(lim());
    let mut t = s.clone();
    t[13] ^= 0x01; // the first entry's mode, 0o755 -> 0o754
    assert_eq!(refused(&t), Error::RootMismatch);
}

#[test]
fn a_size_of_two_to_the_63_and_the_caps() {
    let mut r = Raw::new();
    r.file("f", 1 << 63);
    assert_eq!(refused(&r.end()), Error::FileTooBig);
    let mut r = Raw::new();
    r.file("f", u64::MAX);
    assert_eq!(refused(&r.end()), Error::FileTooBig);
    // Within the file cap and no chunks: the stream ends first.
    let mut r = Raw::new();
    r.file("f", 1 << 40);
    // The trailer's tag and count read as a chunk length of 510: not there.
    assert_eq!(refused(&r.end()), Error::Truncated);
    // The total over all files.
    let l = Limits {
        max_file: 100,
        max_total: 150,
        ..lim()
    };
    let mut r = Raw::new();
    r.file("a", 100).chunk(&[0; 100]).file("b", 100);
    assert_eq!(verify(&r.end()[..], &l).unwrap_err(), Error::TotalTooBig);
}

#[test]
fn a_chunk_length_is_checked_before_anything_is_made_for_it() {
    for n in [0u32, (1 << 20) + 1, 0x8000_0000, u32::MAX] {
        let mut r = Raw::new();
        r.file("f", 1 << 30);
        r.b.extend_from_slice(&n.to_le_bytes());
        assert_eq!(refused(&r.end()), Error::BadChunk, "{n}");
    }
    // A length within the caps but longer than the stream.
    let mut r = Raw::new();
    r.file("f", 1 << 20);
    r.b.extend_from_slice(&(1u32 << 20).to_le_bytes());
    assert_eq!(refused(&r.end()), Error::Truncated);
}

#[test]
fn many_entries_stop_at_the_cap() {
    let l = Limits {
        max_entries: 1000,
        ..lim()
    };
    let mut r = Raw::new();
    for i in 0..2000 {
        r.dir(&format!("d{i}"));
    }
    assert_eq!(verify(&r.end()[..], &l).unwrap_err(), Error::TooManyEntries);
    let mut r = Raw::new();
    for i in 0..1000 {
        r.dir(&format!("d{i}"));
    }
    assert_eq!(verify(&r.end()[..], &l).unwrap().entries.len(), 1000);
    // The writer stops at the same place.
    let mut e = kaibackup::Encoder::new(l, |_| {});
    for i in 0..1000 {
        e.dir(&format!("d{i}"), 0, 0).unwrap();
    }
    assert_eq!(e.dir("x", 0, 0), Err(Error::TooManyEntries));
}

#[test]
fn the_bytes_of_paths_are_capped() {
    let l = Limits {
        max_path_bytes: 100,
        ..lim()
    };
    let mut r = Raw::new();
    for i in 0..20 {
        r.dir(&format!("dir{i:05}"));
    }
    assert_eq!(verify(&r.end()[..], &l).unwrap_err(), Error::PathBytes);
    // A path over the one-path cap, however it is cut.
    let l = Limits {
        max_path: 10,
        ..lim()
    };
    let mut r = Raw::new();
    r.dir("12345678901");
    assert_eq!(verify(&r.end()[..], &l).unwrap_err(), Error::BadPath);
}

#[test]
fn a_write_through_a_link_after_a_link_chain() {
    // l1 -> ../.. cannot be made at depth 1; a/l1 -> .. is fine, and nothing
    // may then be under it, nor under a link to it.
    let mut r = Raw::new();
    r.dir("a")
        .link("a/up", "..")
        .link("l2", "a/up")
        .file("l2/x", 0);
    assert_eq!(refused(&r.end()), Error::ThroughSymlink);
    let mut r = Raw::new();
    r.dir("a")
        .link("a/up", "..")
        .link("l2", "a/up/a")
        .dir("l2/x");
    assert_eq!(refused(&r.end()), Error::ThroughSymlink);
}

struct Failing<'a>(&'a [u8], u64);
impl Source for Failing<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
        off + (buf.len() as u64) <= self.1 && self.0.read_at(off, buf)
    }
}

#[test]
fn a_source_that_fails_is_an_error_not_a_panic() {
    let s = sample(lim());
    for good in [0, 5, 12, 40, s.len() as u64 - 1] {
        assert_eq!(
            verify(&Failing(&s, good), &lim()).unwrap_err(),
            Error::Source,
            "{good}"
        );
    }
    assert!(verify(&Failing(&s, s.len() as u64), &lim()).is_ok());
    // A source that lies about its length is the same.
    struct Liar<'a>(&'a [u8]);
    impl Source for Liar<'_> {
        fn len(&self) -> u64 {
            u64::MAX
        }
        fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
            self.0.read_at(off, buf)
        }
    }
    assert_eq!(verify(&Liar(&s), &lim()).unwrap_err(), Error::TrailingBytes);
}

/// The sample's second chunk (`world`) and its hash, as a range.
fn world(s: &[u8]) -> usize {
    s.windows(5).position(|w| w == b"world").unwrap()
}

#[test]
fn a_source_rewritten_after_verifying_is_refused_when_read() {
    let s = sample(lim());
    let p = plan(&s).unwrap();
    let read = |t: &[u8], i: usize| {
        let mut got = vec![];
        let r = p.read_file(t, i, &mut vec![], |c| -> Result<(), ()> {
            got.extend_from_slice(c);
            Ok(())
        });
        (r, got)
    };
    assert_eq!(read(&s, 1).0, Ok(()));
    // A chunk and its own hash rewritten: each chunk is fine, the file is not.
    let mut t = s.clone();
    let at = world(&t);
    t[at..at + 5].copy_from_slice(b"EVIL!");
    t[at + 5..at + 37].copy_from_slice(&sha(b"EVIL!"));
    let (r, got) = read(&t, 1);
    assert_eq!(r, Err(ReadError::Backup(Error::Changed)));
    // What the sink saw before the refusal is provisional.
    assert_eq!(got, b"helloEVIL!");
    // Two chunks merged into one with its own hash.
    let c1 = s.windows(5).position(|w| w == b"hello").unwrap() - 4;
    let end = at + 5 + 32;
    let mut t = s[..c1].to_vec();
    t.extend_from_slice(&10u32.to_le_bytes());
    t.extend_from_slice(b"helloworld");
    t.extend_from_slice(&sha(b"helloworld"));
    t.extend_from_slice(&s[end..]);
    assert_eq!(read(&t, 1).0, Err(ReadError::Backup(Error::Changed)));
    // The length field changed (a chunk cut in two keeps its bytes).
    let mut t = s.clone();
    t[c1] = 4;
    // "hell" against the hash of "hello".
    assert_eq!(read(&t, 1).0, Err(ReadError::Backup(Error::ChunkHash)));
}

#[test]
fn chunks_swapped_between_files_are_refused_when_read() {
    let mut out = vec![];
    let mut e = kaibackup::Encoder::new(lim(), |b| out.extend_from_slice(b));
    e.file("one", 0o644, 0, 8).unwrap();
    e.data(b"AAAA").unwrap();
    e.data(b"BBBB").unwrap();
    e.file("two", 0o644, 0, 8).unwrap();
    e.data(b"CCCC").unwrap();
    e.data(b"DDDD").unwrap();
    e.finish().unwrap();
    let p = plan(&out).unwrap();
    let off = |i: usize| match p.entries[i].kind {
        kaibackup::Kind::File { data, .. } => data as usize,
        _ => unreachable!(),
    };
    let (a, b) = (off(0), off(1));
    let mut t = out.clone();
    t[a..a + 80].copy_from_slice(&out[b..b + 80]);
    t[b..b + 80].copy_from_slice(&out[a..a + 80]);
    for i in [0, 1] {
        let r = p.read_file(&t[..], i, &mut vec![], |_| -> Result<(), ()> { Ok(()) });
        assert_eq!(r, Err(ReadError::Backup(Error::Changed)), "file {i}");
    }
    // Only the chunks' order within a file swapped.
    let mut t = out.clone();
    t[a..a + 40].copy_from_slice(&out[a + 40..a + 80]);
    t[a + 40..a + 80].copy_from_slice(&out[a..a + 40]);
    let r = p.read_file(&t[..], 0, &mut vec![], |_| -> Result<(), ()> { Ok(()) });
    assert_eq!(r, Err(ReadError::Backup(Error::Changed)));
    assert_eq!(
        p.read_file(&out[..], 0, &mut vec![], |_| -> Result<(), ()> { Ok(()) }),
        Ok(())
    );
}

#[test]
fn read_file_takes_an_index_of_a_file() {
    let s = sample(lim());
    let p = plan(&s).unwrap();
    for i in [0usize, 3, 4, usize::MAX] {
        // A directory, a symlink, and past the end.
        let r = p.read_file(&s[..], i, &mut vec![], |_| -> Result<(), ()> { Ok(()) });
        assert_eq!(r, Err(ReadError::Backup(Error::BadIndex)), "{i}");
    }
}

#[test]
fn the_root_catches_a_reorder_a_swap_a_flip_and_a_drop() {
    let build = |names: &[&str]| {
        let mut r = Raw::new();
        for n in names {
            r.dir(n);
        }
        r
    };
    let ab = build(&["a", "b"]);
    let root = sha(&ab.b);
    let ba = build(&["b", "a"]);
    assert_eq!(refused(&ba.end_with(2, Some(root))), Error::RootMismatch);
    assert!(plan(&ba.end()).is_ok());
    // The last entry dropped, the count fixed, the old root kept.
    let a = build(&["a"]);
    assert_eq!(refused(&a.end_with(1, Some(root))), Error::RootMismatch);
    // An mtime flipped (the 8 bytes after the tag and the mode).
    let s = sample(lim());
    let mut t = s.clone();
    t[12 + 1 + 4] ^= 0x10;
    assert_eq!(refused(&t), Error::RootMismatch);
    // Two files' chunks swapped, every hash inside them still good.
    let mut r = Raw::new();
    r.file("p", 3).chunk(b"abc").file("q", 3).chunk(b"xyz");
    let good = r.end();
    let a = good.windows(3).position(|w| w == b"abc").unwrap() - 4;
    let b = good.windows(3).position(|w| w == b"xyz").unwrap() - 4;
    let mut t = good.clone();
    t[a..a + 39].copy_from_slice(&good[b..b + 39]);
    t[b..b + 39].copy_from_slice(&good[a..a + 39]);
    assert_eq!(refused(&t), Error::RootMismatch);
}

#[test]
fn the_root_comes_out_of_the_writer_and_the_plan() {
    let mut out = vec![];
    let mut e = kaibackup::Encoder::new(lim(), |b| out.extend_from_slice(b));
    e.dir("a", 0, 0).unwrap();
    let (n, root) = e.finish().unwrap();
    assert_eq!(n, 1);
    assert_eq!(&out[out.len() - 32..], &root);
    assert_eq!(plan(&out).unwrap().root, root);
}

#[test]
fn lengths_that_do_not_fit_their_fields_are_refused_not_cut() {
    let l = Limits {
        max_path: 70_000,
        ..lim()
    };
    let long = ["x".repeat(100).as_str(); 700].join("/");
    assert!(long.len() > 65_535);
    let mut e = kaibackup::Encoder::new(l, |_| {});
    assert_eq!(e.dir(&long, 0, 0), Err(Error::BadPath));
    let mut e = kaibackup::Encoder::new(l, |_| {});
    e.dir("d", 0, 0).unwrap();
    assert_eq!(e.symlink("l", &long, 0, 0), Err(Error::BadTarget));
    // The cap is in effect for the reader too, whatever the limit says.
    let mut r = Raw::new();
    r.dir("d");
    assert!(verify(&r.end()[..], &l).is_ok());
}

#[test]
fn paths_and_targets_of_exactly_65535_bytes_are_accepted() {
    let l = Limits {
        max_path: 65_535,
        max_path_bytes: u64::MAX,
        ..lim()
    };
    // 256 names of 255 bytes: 65,535 with the slashes between.
    let names: Vec<String> = (0..256)
        .map(|i| format!("{i:03}{}", "n".repeat(252)))
        .collect();
    let long = names.join("/");
    assert_eq!(long.len(), 65_535);
    let mut out = vec![];
    let mut e = kaibackup::Encoder::new(l, |b| out.extend_from_slice(b));
    for i in 1..256 {
        e.dir(&names[..i].join("/"), 0o755, 0).unwrap();
    }
    e.file(&long, 0o644, 0, 3).unwrap();
    e.data(b"abc").unwrap();
    e.symlink("l", &long, 0o777, 0).unwrap();
    // One byte more is refused, as path and as target.
    assert_eq!(e.dir(&format!("{long}x"), 0, 0), Err(Error::BadPath));
    assert_eq!(
        e.symlink("m", &format!("{long}x"), 0, 0),
        Err(Error::BadTarget)
    );
    let (count, _) = e.finish().unwrap();
    assert_eq!(count, 257);
    let p = verify(&out[..], &l).unwrap();
    assert_eq!(p.entries.len(), 257);
    assert_eq!(p.entries[255].path, long);
    assert_eq!(p.entries[256].path, "l");
    // The default limits refuse them.
    assert!(verify(&out[..], &lim()).is_err());
}

#[test]
fn a_source_cut_short_after_verifying_allocates_nothing_for_the_chunk() {
    let l = Limits {
        max_chunk: 4 << 20,
        ..lim()
    };
    let mut out = vec![];
    let mut e = kaibackup::Encoder::new(l, |b| out.extend_from_slice(b));
    e.file("f", 0o644, 0, 3 << 20).unwrap();
    e.data(&vec![7; 3 << 20]).unwrap();
    e.finish().unwrap();
    let p = verify(&out[..], &l).unwrap();
    let mut buf = Vec::new();
    let r = p.read_file(&out[..200], 0, &mut buf, |_| -> Result<(), ()> { panic!() });
    assert_eq!(r, Err(ReadError::Backup(Error::Source)));
    assert_eq!(buf.capacity(), 0);
}

#[test]
fn readme_and_readme_in_one_directory_need_fold_case_off_on_both_sides() {
    let off = Limits {
        fold_case: false,
        ..lim()
    };
    let mut out = vec![];
    let mut e = kaibackup::Encoder::new(off, |b| out.extend_from_slice(b));
    e.file("README", 0o644, 0, 0).unwrap();
    e.file("readme", 0o644, 0, 0).unwrap();
    e.finish().unwrap();
    assert!(verify(&out[..], &off).is_ok());
    assert_eq!(verify(&out[..], &lim()).unwrap_err(), Error::Duplicate);
    let mut e = kaibackup::Encoder::new(lim(), |_| {});
    e.file("README", 0o644, 0, 0).unwrap();
    assert_eq!(e.file("readme", 0o644, 0, 0), Err(Error::Duplicate));
}

#[test]
fn a_chunk_size_of_zero_is_refused_not_looped_on() {
    let l = Limits {
        max_chunk: 0,
        ..lim()
    };
    let mut e = kaibackup::Encoder::new(l, |_| {});
    e.file("f", 0, 0, 3).unwrap();
    assert_eq!(e.data(b"abc"), Err(Error::BadChunk));
    // A reader with it refuses any file data.
    let mut r = Raw::new();
    r.file("f", 1).chunk(b"x");
    assert_eq!(verify(&r.end()[..], &l).unwrap_err(), Error::BadChunk);
}

#[test]
fn names_that_fold_to_one_are_refused_before_any_write() {
    // On a case-insensitive file system a/l is the link a/L, and a/l/x lands
    // outside the root.
    let mut r = Raw::new();
    r.dir("a").link("a/L", "..").dir("a/l").file("a/l/x", 0);
    assert_eq!(refused(&r.end()), Error::Duplicate);
    let mut r = Raw::new();
    r.dir("a").dir("A");
    assert_eq!(refused(&r.end()), Error::Duplicate);
    // A parent found by its folded name is still the same kind of entry.
    let mut r = Raw::new();
    r.file("a", 0).file("A/b", 0);
    assert_eq!(refused(&r.end()), Error::UnderFile);
    // Off, only exact duplicates: the restorer then owns the folding.
    let l = Limits {
        fold_case: false,
        ..lim()
    };
    let mut r = Raw::new();
    r.dir("a").dir("A");
    assert_eq!(verify(&r.end()[..], &l).unwrap().entries.len(), 2);
    let mut e = kaibackup::Encoder::new(lim(), |_| {});
    e.dir("a", 0, 0).unwrap();
    assert_eq!(e.dir("A", 0, 0), Err(Error::Duplicate));
}
