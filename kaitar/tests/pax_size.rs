//! A pax `size` stands for the ustar header's size field, as POSIX has it:
//! the entry's data, its padding and the next header follow it, it is held to
//! every limit, and a size that is not plain decimal digits is refused.

mod kit;

use kaitar::{Archive, Error, Kind, Limits};
use kit::*;

/// A file `name` whose ustar header gives `field` as its size and whose pax
/// header gives `size`, then `data` padded to a block.
fn paxed(name: &str, field: &[u8; 12], size: &str, data: &[u8]) -> Vec<u8> {
    let mut h = header(name.as_bytes(), b'0', 0, false);
    set(&mut h, 124, field);
    [pax(b'x', &[("size", size)]), with_data(h, data)].concat()
}

/// `n` bytes that differ from block to block.
fn data(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + i / BLOCK) as u8).collect()
}

fn list(bytes: &[u8], limits: Limits) -> Result<Vec<(String, Kind, u64)>, Error> {
    let archive = Archive::open(bytes, limits)?;
    Ok(archive
        .entries()
        .iter()
        .map(|e| (e.path.clone(), e.kind, e.size))
        .collect())
}

fn files(list: &[(&str, u64)]) -> Vec<(String, Kind, u64)> {
    list.iter()
        .map(|&(path, size)| (path.into(), Kind::File, size))
        .collect()
}

const ZERO: &[u8; 12] = b"00000000000\0";

#[test]
fn a_pax_size_larger_than_the_headers_is_the_size() {
    let body = data(1000);
    let bytes = tar(&[
        paxed("f", b"00000000003\0", "1000", &body),
        file("next", b"after"),
    ]);
    assert_eq!(
        list(&bytes, Limits::default()),
        Ok(files(&[("f", 1000), ("next", 5)]))
    );
    let tree = open(&bytes).unwrap();
    assert_eq!(tree.files["f"], body);
    assert_eq!(tree.files["next"], b"after");
}

#[test]
fn a_pax_size_smaller_than_the_headers_is_the_size() {
    // The header says 1000 bytes, two blocks; the pax size says 3, one.
    let bytes = tar(&[
        paxed("f", b"00000001750\0", "3", b"abc"),
        file("next", b"after"),
    ]);
    assert_eq!(
        list(&bytes, Limits::default()),
        Ok(files(&[("f", 3), ("next", 5)]))
    );
    let tree = open(&bytes).unwrap();
    assert_eq!(tree.files["f"], b"abc");
    assert_eq!(tree.files["next"], b"after");
}

#[test]
fn the_largest_header_size_with_a_pax_size() {
    // 8 GiB less one in the header, far past the default 1 GiB a file: the
    // pax size is the one held to it.
    for (size, body) in [("5", &b"hello"[..]), ("0", b"")] {
        let bytes = tar(&[
            paxed("f", b"77777777777\0", size, body),
            file("next", b"after"),
        ]);
        let tree = open(&bytes).unwrap();
        assert_eq!(tree.files["f"], body, "{size}");
        assert_eq!(tree.files["next"], b"after", "{size}");
    }
}

#[test]
fn the_next_header_is_where_the_pax_size_puts_it() {
    // The data's first block is a header: read at the header's size (0), it
    // would be the next entry.
    let mut body = header(b"decoy", b'0', 0, false).to_vec();
    body.extend_from_slice(&[b'z'; 88]);
    let bytes = tar(&[paxed("f", ZERO, "600", &body), file("next", b"after")]);
    assert_eq!(
        list(&bytes, Limits::default()),
        Ok(files(&[("f", 600), ("next", 5)]))
    );
    assert_eq!(open(&bytes).unwrap().files["f"], body);
    // So does the end: after its two zero blocks, the rest of their 10 KiB
    // record is ignored, and nothing past it. Two pax blocks, a header, nine
    // of data and the two zero blocks leave six of the record.
    let mut end = tar(&[paxed("f", ZERO, "4608", &data(4608))]);
    assert_eq!(end.len(), 14 * BLOCK);
    end.extend_from_slice(&[0xAA; 6 * BLOCK]);
    assert_eq!(list(&end, Limits::default()), Ok(files(&[("f", 4608)])));
    end.extend_from_slice(&[0xAA; BLOCK]);
    assert_eq!(
        list(&end, Limits::default()),
        Err(Error::NotTar("there is data after its end"))
    );
}

#[test]
fn a_pax_size_belongs_to_the_entry_not_the_headers_between() {
    // A GNU long name between the pax header and its file keeps its own size.
    let bytes = tar(&[
        pax(b'x', &[("size", "5")]),
        gnu_long(b'L', "a/long/name"),
        with_data(header(b"short", b'0', 0, false), b"hello"),
        file("next", b"after"),
    ]);
    assert_eq!(
        list(&bytes, Limits::default()),
        Ok(files(&[("a/long/name", 5), ("next", 5)]))
    );
    // A folder: a pax size of 0 stands for a header's that is not, and one
    // that is not 0 is data a folder cannot hold.
    let bytes = tar(&[
        pax(b'x', &[("size", "0")]),
        header(b"d/", b'5', 1000, false).to_vec(),
        file("d/f", b"x"),
    ]);
    assert_eq!(
        list(&bytes, Limits::default()),
        Ok(vec![
            ("d".into(), Kind::Folder, 0),
            ("d/f".into(), Kind::File, 1)
        ])
    );
    let bytes = tar(&[
        pax(b'x', &[("size", "600")]),
        with_data(header(b"d/", b'5', 0, false), &[0; 600]),
    ]);
    assert_eq!(
        list(&bytes, Limits::default()),
        Err(Error::Damaged {
            name: "d".into(),
            why: "a folder says it holds data"
        })
    );
}

#[test]
fn a_pax_size_is_held_to_every_limit() {
    // Past the default 1 GiB a file, though the header says 3: refused before
    // any data is read (there is none to read).
    let over = tar(&[paxed("f", b"00000000003\0", "1073741825", b"abc")]);
    assert_eq!(
        list(&over, Limits::default()),
        Err(Error::TooLarge {
            name: "f".into(),
            size: (1 << 30) + 1,
            max: 1 << 30
        })
    );
    let small = Limits {
        max_entry: 100,
        max_total: 150,
        ..Limits::default()
    };
    let one = |size: &str, n| tar(&[paxed("f", b"00000000003\0", size, &data(n))]);
    assert_eq!(list(&one("100", 100), small), Ok(files(&[("f", 100)])));
    assert_eq!(
        list(&one("101", 101), small),
        Err(Error::TooLarge {
            name: "f".into(),
            size: 101,
            max: 100
        })
    );
    // A header's size past the limit is no matter when the pax size is in it.
    let bytes = tar(&[paxed("f", b"00000001750\0", "3", b"abc")]);
    assert_eq!(list(&bytes, small), Ok(files(&[("f", 3)])));
    // All files together.
    let two = tar(&[
        paxed("a", ZERO, "80", &data(80)),
        paxed("b", ZERO, "80", &data(80)),
    ]);
    assert_eq!(
        list(&two, small),
        Err(Error::TooLarge {
            name: "everything in it".into(),
            size: 160,
            max: 150
        })
    );
    // The largest sizes u64 holds: too large, or with no limits cut short,
    // their padding and offsets never overflowing.
    let open_limits = Limits {
        max_entry: u64::MAX,
        max_total: u64::MAX,
        ..Limits::default()
    };
    for size in [u64::MAX, u64::MAX - 10, u64::MAX - 511] {
        let bytes = tar(&[paxed("f", ZERO, &size.to_string(), b"")]);
        assert_eq!(
            list(&bytes, Limits::default()),
            Err(Error::TooLarge {
                name: "f".into(),
                size,
                max: 1 << 30
            })
        );
        assert_eq!(list(&bytes, open_limits), Err(Error::Truncated));
    }
    // A .tar.gz of zeros its pax size claims still meets the ratio guard.
    let bomb = gzip(&tar(&[paxed(
        "zeros",
        ZERO,
        "67108864",
        &vec![0; 64 << 20],
    )]));
    assert_eq!(list(&bomb, Limits::default()), Err(Error::Ratio));
}

#[test]
fn a_pax_size_that_is_not_plain_digits_is_refused() {
    let not_a_number = Err(Error::Pax {
        why: "a size is not a number",
    });
    for size in [
        "",
        "-1",
        "-0",
        "+1",
        " 1",
        "1 ",
        "0x10",
        "1e3",
        "1.0",
        "1_000",
        "\u{661}",
        "18446744073709551616",
        "99999999999999999999",
        "000000000000000000001",
    ] {
        let bytes = tar(&[paxed("f", ZERO, size, b"")]);
        assert_eq!(list(&bytes, Limits::default()), not_a_number, "{size:?}");
        // In a global header too.
        let bytes = tar(&[pax(b'g', &[("size", size)]), file("f", b"")]);
        assert_eq!(list(&bytes, Limits::default()), not_a_number, "{size:?}");
    }
    // An empty size after a good one does not unset it: it is refused.
    let bytes = tar(&[
        pax(b'x', &[("size", "5"), ("size", "")]),
        with_data(header(b"f", b'0', 5, false), b"hello"),
    ]);
    assert_eq!(list(&bytes, Limits::default()), not_a_number);
    // Leading zeros, up to 20 digits, are a number.
    let bytes = tar(&[paxed("f", ZERO, "00000000000000000005", b"hello")]);
    assert_eq!(list(&bytes, Limits::default()), Ok(files(&[("f", 5)])));
}

#[test]
fn a_global_size_is_refused_never_applied() {
    // Even the entry's own size: a global size would stand for every entry
    // after it.
    for size in ["0", "5"] {
        let bytes = tar(&[pax(b'g', &[("size", size)]), file("f", b"hello")]);
        assert_eq!(
            list(&bytes, Limits::default()),
            Err(Error::Pax {
                why: "a global header sets a name or a size"
            }),
            "{size}"
        );
    }
    // A global header that sets no size leaves the entry's own pax size.
    let bytes = tar(&[
        pax(b'g', &[("mtime", "7")]),
        paxed("f", b"00000000003\0", "5", b"hello"),
    ]);
    let archive = Archive::open(&bytes, Limits::default()).unwrap();
    assert_eq!(archive.entries()[0].size, 5);
    assert_eq!(archive.entries()[0].mtime, 7);
}
