//! A hostile stream: damage anywhere, sizes and counts that lie, caps, and a
//! source that fails.

mod common;
use common::*;
use kaibackup::{Error, Limits, Source, verify};

#[test]
fn every_prefix_of_a_stream_is_refused_and_only_the_whole_is_taken() {
    let s = sample(lim());
    for n in 0..s.len() {
        assert!(plan(&s[..n]).is_err(), "prefix {n}");
    }
    assert!(plan(&s).is_ok());
    assert_eq!(refused(&s[..s.len() - 1]), Error::Truncated);
    assert_eq!(refused(&s[..0]), Error::Truncated);
}

#[test]
fn every_flipped_bit_is_refused() {
    let s = sample(lim());
    for i in 0..s.len() {
        for bit in [0x01, 0x80] {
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
    let e = refused(&r.end());
    assert!(
        matches!(e, Error::BadChunk | Error::SizeMismatch | Error::Truncated),
        "{e:?}"
    );
    // A size with no chunks at all, and a size of zero with a chunk after.
    let mut r = Raw::new();
    r.file("f", 1);
    assert!(plan(&r.end()).is_err());
    let mut r = Raw::new();
    r.file("f", 0).chunk(b"x");
    assert!(plan(&r.end()).is_err());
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
    t[13 + 1] ^= 0x01; // the first entry's mode (0o755 -> 0o754)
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
    let e = refused(&r.end());
    assert!(matches!(e, Error::BadChunk | Error::Truncated), "{e:?}");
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
        let e = refused(&r.end());
        assert!(
            matches!(e, Error::BadChunk | Error::SizeMismatch),
            "{n}: {e:?}"
        );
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

#[test]
fn the_data_changing_after_verifying_is_caught_when_read() {
    let s = sample(lim());
    let p = plan(&s).unwrap();
    let mut t = s.clone();
    let at = t.windows(5).position(|w| w == b"world").unwrap();
    t[at] ^= 1;
    let mut buf = vec![];
    let r = p.read_file(&t[..], &p.entries[1], &mut buf, |_| -> Result<(), ()> {
        Ok(())
    });
    assert_eq!(r, Err(kaibackup::ReadError::Backup(Error::ChunkHash)));
}
