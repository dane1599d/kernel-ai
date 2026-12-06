//! Blocks and files that lie: each is a named error or a skipped tag.

mod common;
use common::*;
use kaiexif::{Ceiling, Error, Limits, Orientation, parse_tiff, read};

fn w16(le: bool, v: u16) -> [u8; 2] {
    if le { v.to_le_bytes() } else { v.to_be_bytes() }
}

fn w32(le: bool, v: u32) -> [u8; 4] {
    if le { v.to_le_bytes() } else { v.to_be_bytes() }
}

/// One entry as written, with the field's four bytes given.
fn ent(le: bool, tag: u16, ty: u16, count: u32, field: [u8; 4]) -> Vec<u8> {
    let mut v = w16(le, tag).to_vec();
    v.extend(w16(le, ty));
    v.extend(w32(le, count));
    v.extend(field);
    v
}

fn long(le: bool, v: u32) -> [u8; 4] {
    w32(le, v)
}

/// A count, the entries and a next pointer, as written (the count may lie).
fn table(le: bool, claimed: u16, entries: &[Vec<u8>], next: u32) -> Vec<u8> {
    let mut v = w16(le, claimed).to_vec();
    for e in entries {
        v.extend(e);
    }
    v.extend(w32(le, next));
    v
}

fn parse(b: &[u8]) -> Result<kaiexif::Exif, Error> {
    parse_tiff(b, &limits())
}

const ORIENT: u16 = 0x0112;

#[test]
fn headers_and_the_first_ifd() {
    assert_eq!(parse(b""), Err(Error::Header));
    assert_eq!(parse(b"II"), Err(Error::Header));
    assert_eq!(parse(b"XX*\0\x08\0\0\0"), Err(Error::Header));
    assert_eq!(parse(b"II\x2b\0\x08\0\0\0"), Err(Error::Header)); // BigTIFF
    assert_eq!(parse(b"MM\0*\0\0\0"), Err(Error::Header)); // cut short
    for le in [true, false] {
        let hdr = |off: u32| {
            let mut v = if le { b"II".to_vec() } else { b"MM".to_vec() };
            v.extend(w16(le, 42));
            v.extend(w32(le, off));
            v
        };
        assert_eq!(parse(&hdr(8)), Err(Error::Offset)); // nothing at 8
        assert_eq!(parse(&hdr(0)), Err(Error::Offset));
        assert_eq!(parse(&hdr(4)), Err(Error::Offset));
        assert_eq!(parse(&hdr(u32::MAX)), Err(Error::Offset));
        // A table longer than the block.
        let cut = raw(le, &table(le, 3, &[ent(le, ORIENT, 3, 1, [1, 0, 0, 0])], 0));
        assert_eq!(parse(&cut), Err(Error::Offset));
        // The last four bytes missing is only a missing next pointer.
        let mut no_next = raw(le, &table(le, 1, &[ent(le, ORIENT, 3, 1, [1, 0, 0, 0])], 0));
        no_next.truncate(no_next.len() - 4);
        // Little-endian reads the 1; the big-endian field says 256, which is no
        // orientation, and is skipped.
        let x = parse(&no_next).unwrap();
        assert_eq!(
            x.orientation.map(Orientation::code),
            if le { Some(1) } else { None }
        );
    }
    assert_eq!(read(b"hello world", &limits()), Err(Error::Unknown));
    assert_eq!(read(b"", &limits()), Err(Error::Unknown));
}

#[test]
fn loops_and_ifds_that_point_into_each_other_end() {
    for le in [true, false] {
        // IFD0's Exif pointer is IFD0 itself, and its next pointer too.
        let me = ent(le, 0x8769, 4, 1, long(le, 8));
        let o = ent(
            le,
            ORIENT,
            3,
            1,
            if le { [6, 0, 0, 0] } else { [0, 6, 0, 0] },
        );
        let x = parse(&raw(le, &table(le, 2, &[o.clone(), me.clone()], 8))).unwrap();
        assert_eq!(x.orientation, Some(Orientation::Rotate90));
        assert_eq!(x.skipped, 2);
        // A chain Exif -> Exif -> IFD0 comes back to a visited IFD.
        let b = 8 + 2 + 12 * 2 + 4; // the second IFD
        let c = b + 2 + 12 + 4;
        let ifd0 = table(
            le,
            2,
            &[o.clone(), ent(le, 0x8769, 4, 1, long(le, b as u32))],
            0,
        );
        let ifd_b = table(le, 1, &[ent(le, 0x8769, 4, 1, long(le, c as u32))], 0);
        let ifd_c = table(le, 1, &[ent(le, 0x8769, 4, 1, long(le, 8))], 0);
        let x = parse(&raw(le, &[ifd0, ifd_b, ifd_c].concat())).unwrap();
        assert_eq!(x.skipped, 1);
        // The pointer into the middle of another IFD's table: read as it
        // lies, never twice, never out of range.
        for off in 9..60u32 {
            let ifd0 = table(le, 2, &[o.clone(), ent(le, 0x8769, 4, 1, long(le, off))], 0);
            // Whatever it points at, the photo keeps its orientation.
            let x = parse(&raw(le, &ifd0)).unwrap();
            assert_eq!(x.orientation, Some(Orientation::Rotate90), "pointer {off}");
        }
        // The GPS pointer to the Exif IFD that points back to the GPS IFD.
        let g = 8 + 2 + 12 * 2 + 4;
        let ifd0 = table(
            le,
            2,
            &[o.clone(), ent(le, 0x8825, 4, 1, long(le, g as u32))],
            0,
        );
        let gps = table(le, 1, &[ent(le, 0x8825, 4, 1, long(le, g as u32))], 0);
        assert!(parse(&raw(le, &[ifd0, gps].concat())).is_ok());
    }
}

#[test]
fn offsets_counts_and_types_past_what_they_may_be() {
    for le in [true, false] {
        let big = |tag: u16, ty: u16, count: u32, at: u32| ent(le, tag, ty, count, long(le, at));
        let cases = [
            big(0x010f, 2, 100, 8),               // ASCII past the block
            big(0x010f, 2, u32::MAX, 8),          // count past anything
            big(0x0110, 2, 10, u32::MAX),         // offset at the end of u32
            big(0x0110, 2, 10, u32::MAX - 4),     // offset + size overflows u32
            big(0x829a, 5, u32::MAX, 8),          // 8 bytes times 4 billion
            big(0x829a, 12, u32::MAX, u32::MAX),  // and from the end
            big(0x829a, 5, 1, 4096),              // a rational past the block
            ent(le, ORIENT, 0, 1, [1, 0, 0, 0]),  // type 0
            ent(le, ORIENT, 13, 1, [1, 0, 0, 0]), // past the types
            ent(le, ORIENT, 0xffff, 1, [1, 0, 0, 0]),
            ent(le, ORIENT, 3, 0, [0; 4]),       // no values
            ent(le, ORIENT, 3, 1, [0, 0, 0, 0]), // orientation 0
            ent(
                le,
                ORIENT,
                3,
                1,
                w16(le, 9)
                    .iter()
                    .chain(&[0, 0])
                    .copied()
                    .collect::<Vec<_>>()
                    .try_into()
                    .unwrap(),
            ),
            ent(le, ORIENT, 1, 1, [1, 0, 0, 0]), // the wrong type
        ];
        for c in cases {
            // Exif tags go in an Exif IFD, which IFD0 points to (at 26).
            let in_exif = c[..2] == w16(le, 0x829a);
            let b = if in_exif {
                let ifd0 = table(le, 1, &[ent(le, 0x8769, 4, 1, long(le, 26))], 0);
                raw(le, &[ifd0, table(le, 1, &[c], 0)].concat())
            } else {
                raw(le, &table(le, 1, &[c], 0))
            };
            let x = parse(&b).unwrap();
            assert_eq!(x.skipped, 1);
            assert_eq!((x.orientation, x.exposure.time), (None, None));
        }
        // Tags nobody reads cost nothing, whatever they claim.
        let junk = ent(le, 0x7777, 0xee, u32::MAX, long(le, u32::MAX));
        assert_eq!(
            parse(&raw(le, &table(le, 1, &[junk], 0))).unwrap().skipped,
            0
        );
    }
}

#[test]
fn text_without_a_terminator_with_control_bytes_or_too_long() {
    let le = true;
    let text = |bytes: &[u8]| {
        let e = if bytes.len() <= 4 {
            let mut f = [0u8; 4];
            f[..bytes.len()].copy_from_slice(bytes);
            ent(le, 0x0110, 2, bytes.len() as u32, f)
        } else {
            ent(le, 0x0110, 2, bytes.len() as u32, long(le, 8 + 2 + 12 + 4))
        };
        let mut b = raw(le, &table(le, 1, &[e], 0));
        b.extend(bytes);
        parse(&b).unwrap()
    };
    assert_eq!(text(b"abcdef").model.as_deref(), Some("abcdef")); // no NUL: all of it
    assert_eq!(text(b"ab\0zzzzzz").model.as_deref(), Some("ab")); // up to the NUL
    assert_eq!(text(b"  ab  \0").model.as_deref(), Some("ab"));
    for bad in [
        &b"ab\x01cdef\0"[..],
        b"ab\ncdef\0",
        b"ab\x7fcdef\0",
        b"\xff\xfeabcd\0",
        b"abc\xc3",
        b"\0ab",
        b"     \0",
        b"   ",
    ] {
        let x = text(bad);
        assert_eq!((x.model.as_deref(), x.skipped), (None, 1), "{bad:?}");
    }
    // Past max_text.
    let long_text = vec![b'a'; 2000];
    let x = text(&long_text);
    assert_eq!((x.model, x.skipped), (None, 1));
    let roomy = Limits {
        max_text: 4000,
        ..limits()
    };
    let mut b = raw(
        le,
        &table(le, 1, &[ent(le, 0x0110, 2, 2000, long(le, 26))], 0),
    );
    b.extend(&long_text);
    assert_eq!(
        parse_tiff(&b, &roomy).unwrap().model.map(|m| m.len()),
        Some(2000)
    );
}

#[test]
fn a_thumbnail_outside_the_block_is_not_given() {
    for le in [true, false] {
        let thumb_ifd = |off: u32, len: u32| {
            let ifd0 = table(le, 0, &[], 8 + 2 + 4);
            let ifd1 = table(
                le,
                2,
                &[
                    ent(le, 0x0201, 4, 1, long(le, off)),
                    ent(le, 0x0202, 4, 1, long(le, len)),
                ],
                0,
            );
            raw(le, &[ifd0, ifd1].concat())
        };
        let ok = thumb_ifd(8, 4);
        assert_eq!(parse(&ok).unwrap().thumbnail, Some(8..12));
        let n = ok.len() as u32;
        for (off, len) in [
            (0, n + 1),
            (n, 1),
            (n + 1, 0),
            (u32::MAX, u32::MAX),
            (u32::MAX, 1),
            (8, u32::MAX),
            (4, 0),
        ] {
            let x = parse(&thumb_ifd(off, len)).unwrap();
            assert_eq!((x.thumbnail, x.skipped), (None, 1), "{off} {len}");
        }
        // Only one of the two tags.
        let ifd0 = table(le, 0, &[], 8 + 2 + 4);
        let one = table(le, 1, &[ent(le, 0x0201, 4, 1, long(le, 8))], 0);
        assert_eq!(
            parse(&raw(le, &[ifd0, one].concat())).unwrap().thumbnail,
            None
        );
    }
}

#[test]
fn ceilings_on_ifds_entries_and_depth() {
    let le = true;
    // 2,000 entries claimed: refused by count, before the table is read.
    assert_eq!(
        parse(&raw(le, &table(le, 2000, &[], 0))),
        Err(Error::TooBig(Ceiling::Entries))
    );
    assert_eq!(
        parse(&raw(le, &table(le, u16::MAX, &[], 0))),
        Err(Error::TooBig(Ceiling::Entries))
    );
    let tight = Limits {
        max_entries: 2,
        ..limits()
    };
    let o = ent(le, ORIENT, 3, 1, [1, 0, 0, 0]);
    assert!(parse_tiff(&raw(le, &table(le, 2, &[o.clone(), o.clone()], 0)), &tight).is_ok());
    assert_eq!(
        parse_tiff(
            &raw(le, &table(le, 3, &[o.clone(), o.clone(), o.clone()], 0)),
            &tight
        ),
        Err(Error::TooBig(Ceiling::Entries))
    );
    // A chain of IFDs, each pointing at the next through an Exif pointer.
    let chain = |n: usize| {
        let mut out = Vec::new();
        for i in 0..n {
            let next = 8 + 18 * (i as u32 + 1);
            let e = if i + 1 < n {
                vec![ent(le, 0x8769, 4, 1, long(le, next))]
            } else {
                vec![]
            };
            out.extend(table(le, e.len() as u16, &e, 0));
            if e.is_empty() {
                out.truncate(out.len() - 4 + 4);
            }
        }
        raw(le, &out)
    };
    // The last IFD of a chain is 6 bytes (no entries), the others 18; the
    // offsets above assume 18 each, which the table helper gives except the
    // last, whose place is still right.
    assert!(parse(&chain(3)).is_ok());
    let few = Limits {
        max_ifds: 3,
        ..limits()
    };
    assert!(parse_tiff(&chain(3), &few).is_ok());
    assert_eq!(
        parse_tiff(&chain(4), &few),
        Err(Error::TooBig(Ceiling::Ifds))
    );
    let shallow = Limits {
        max_depth: 2,
        ..limits()
    };
    assert!(parse_tiff(&chain(3), &shallow).is_ok());
    assert_eq!(
        parse_tiff(&chain(4), &shallow),
        Err(Error::TooBig(Ceiling::Depth))
    );
    assert_eq!(parse(&chain(40)), Err(Error::TooBig(Ceiling::Depth)));
    let wide = Limits {
        max_depth: 255,
        ..limits()
    };
    assert_eq!(
        parse_tiff(&chain(40), &wide),
        Err(Error::TooBig(Ceiling::Ifds))
    );
    // Depth 255 does not overflow.
    let deep = Limits {
        max_depth: 255,
        max_ifds: 1000,
        ..limits()
    };
    let _ = parse_tiff(&chain(300), &deep);
    // Sizes of file and block.
    let tiny = Limits {
        max_input: 8,
        ..limits()
    };
    assert_eq!(read(&[0xff; 9], &tiny), Err(Error::TooBig(Ceiling::Input)));
    let small = Limits {
        max_block: 10,
        ..limits()
    };
    let block = tiff(
        le,
        &Parts {
            ifd0: vec![e(ORIENT, V::Short(vec![1]))],
            ..Parts::default()
        },
    );
    assert_eq!(
        parse_tiff(&block, &small),
        Err(Error::TooBig(Ceiling::Block))
    );
    assert_eq!(
        read(&jpeg(&block), &small),
        Err(Error::TooBig(Ceiling::Block))
    );
}

#[test]
fn containers_cut_short_or_lying() {
    let block = tiff(
        true,
        &Parts {
            ifd0: vec![e(ORIENT, V::Short(vec![1]))],
            ..Parts::default()
        },
    );
    let j = jpeg(&block);
    // A segment longer than the file, shorter than its own length field, or a
    // stray byte where a marker belongs.
    let mut v = j.clone();
    v[4..6].copy_from_slice(&0xfff0u16.to_be_bytes());
    assert_eq!(read(&v, &limits()), Err(Error::Container));
    v[4..6].copy_from_slice(&1u16.to_be_bytes());
    assert_eq!(read(&v, &limits()), Err(Error::Container));
    assert_eq!(
        read(&[0xff, 0xd8, 0x12, 0x34], &limits()),
        Err(Error::Container)
    );
    assert_eq!(
        read(&[0xff, 0xd8, 0xff, 0xe1, 0], &limits()),
        Err(Error::Container)
    );
    assert_eq!(read(&[0xff, 0xd8], &limits()), Ok(None));
    assert_eq!(read(&[0xff, 0xd8, 0xff], &limits()), Ok(None));
    // Fill bytes and no-length markers are passed over.
    let mut fill = vec![0xff, 0xd8, 0xff, 0xff, 0xff, 0x01, 0xff, 0xd0];
    fill.extend(&j[2..]);
    assert!(read(&fill, &limits()).unwrap().is_some());
    // PNG: a chunk longer than the file.
    let mut p = png(&block);
    p[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(read(&p, &limits()), Err(Error::Container));
    let p = png(&block);
    assert!(read(&p[..p.len() - 20], &limits()).unwrap().is_some());
    assert_eq!(read(&p[..p.len() - 40], &limits()), Err(Error::Container));
    assert!(matches!(
        read(&p[..30], &limits()),
        Ok(None) | Err(Error::Container)
    ));
    // WebP: a chunk past the declared size, and past the file.
    let mut w = webp(&block);
    let n = w.len();
    w[4..8].copy_from_slice(&20u32.to_le_bytes());
    assert_eq!(read(&w, &limits()), Err(Error::Container));
    let mut w = webp(&block);
    w[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    w.truncate(n - 5);
    assert_eq!(read(&w, &limits()), Err(Error::Container));
    assert_eq!(read(b"RIFF\0\0\0\0WEBP", &limits()), Ok(None));
    assert_eq!(
        read(b"RIFF\0\0\0\0WAVE....", &limits()),
        Err(Error::Unknown)
    );
}

#[test]
fn every_prefix_and_every_byte_flip_is_an_error_or_a_read() {
    let p = Parts {
        ifd0: vec![e(0x010f, ascii("Make")), e(ORIENT, V::Short(vec![3]))],
        exif: vec![
            e(0x9003, ascii("2024:01:02 03:04:05")),
            e(0x829a, V::Rational(vec![(1, 60)])),
        ],
        gps: vec![
            e(1, ascii("N")),
            e(2, V::Rational(vec![(1, 1), (2, 1), (3, 1)])),
        ],
        thumb: Some(vec![1, 2, 3, 4]),
    };
    for le in [true, false] {
        for (_, file) in wrapped(&tiff(le, &p)) {
            for n in 0..file.len() {
                let _ = read(&file[..n], &limits());
            }
            for at in 0..file.len() {
                for v in [0u8, 1, 0x7f, 0x80, 0xff] {
                    let mut f = file.clone();
                    f[at] = v;
                    let _ = read(&f, &limits());
                }
            }
        }
    }
}

#[test]
fn a_damaged_pointer_to_an_optional_ifd_costs_only_that_ifd() {
    for le in [true, false] {
        let six = if le { [6, 0, 0, 0] } else { [0, 6, 0, 0] };
        let o = ent(le, ORIENT, 3, 1, six);
        // Exif and GPS pointers of 0 and 1 (which read the header as counts of
        // 0x4949 and 0x4D4D), and into the end of the block.
        for at in [0u32, 1, 2, 7, 8 + 2 + 12 * 2 + 4 - 1, 1 << 20, u32::MAX] {
            for tag in [0x8769, 0x8825] {
                let ifd0 = table(le, 2, &[o.clone(), ent(le, tag, 4, 1, long(le, at))], 0);
                let x = parse(&raw(le, &ifd0)).unwrap();
                assert_eq!(
                    x.orientation,
                    Some(Orientation::Rotate90),
                    "{tag:x} at {at}"
                );
                assert!(x.skipped <= 1);
            }
        }
        // The same for IFD1: next pointers of 1, into the header and the thumbnail.
        for next in [1u32, 4, 8, 20] {
            let b = raw(le, &table(le, 1, std::slice::from_ref(&o), next));
            assert_eq!(
                parse(&b).unwrap().orientation,
                Some(Orientation::Rotate90),
                "next {next}"
            );
        }
        // A real count over the ceiling in an optional IFD that lies in the block
        // is still the file's fault.
        let ifd0 = table(
            le,
            2,
            &[o.clone(), ent(le, 0x8769, 4, 1, long(le, 8 + 2 + 24 + 4))],
            0,
        );
        let mut b = ifd0;
        b.extend(table(le, 2000, &[], 0));
        b.extend(vec![0; 12 * 2000]);
        assert_eq!(parse(&raw(le, &b)), Err(Error::TooBig(Ceiling::Entries)));
    }
}

#[test]
fn ifd0s_next_pointer_at_the_exif_ifd_still_reads_the_exif_fields() {
    let le = true;
    let g = 8 + 2 + 12 + 4; // where the Exif IFD will be
    let ifd0 = table(le, 1, &[ent(le, 0x8769, 4, 1, long(le, g))], g);
    let exif = table(le, 1, &[ent(le, 0xa002, 3, 1, [7, 0, 0, 0])], 0);
    let x = parse(&raw(le, &[ifd0, exif].concat())).unwrap();
    assert_eq!(x.pixel_x, Some(7));
}

#[test]
fn a_tag_that_failed_is_not_read_again() {
    let le = true;
    // 1,024 copies of a date that is not one: one skip, no more work.
    let bad = |at: u32| ent(le, 0x0132, 2, 20, long(le, at));
    let at = 8 + 2 + 12 * 1024 + 4;
    let entries: Vec<Vec<u8>> = (0..1024).map(|_| bad(at as u32)).collect();
    let mut b = raw(le, &table(le, 1024, &entries, 0));
    b.extend(b"2024:13:45 99:99:99\0");
    let x = parse(&b).unwrap();
    assert_eq!((x.date_time, x.skipped), (None, 1));
}

#[test]
fn gps_minutes_and_seconds_stay_under_sixty() {
    let place = |dms: [(u32, u32); 3]| {
        let p = Parts {
            gps: vec![e(1, ascii("N")), e(2, V::Rational(dms.to_vec()))],
            ..Parts::default()
        };
        read(&tiff(true, &p), &limits()).unwrap().unwrap().gps
    };
    assert_eq!(
        place([(10, 1), (30, 1), (0, 1)]).unwrap().latitude_micro,
        Some(10_500_000)
    );
    assert_eq!(place([(10, 1), (75, 1), (0, 1)]), None);
    assert_eq!(place([(10, 1), (59, 1), (60, 1)]), None);
    assert_eq!(place([(10, 1), (0, 1), (3600, 1)]), None);
    assert_eq!(place([(10, 1), (0, 1), (0, 0)]), None); // zero denominator
    assert!(place([(90, 1), (0, 1), (0, 1)]).is_some());
    assert_eq!(place([(90, 1), (0, 1), (1, 1)]), None); // past the pole
}

#[test]
fn altitude_refs_and_a_zero_denominator() {
    let alt = |reference: Option<u8>, r: (u32, u32)| {
        let mut gps = vec![e(6, V::Rational(vec![r]))];
        if let Some(b) = reference {
            gps.push(e(5, V::Byte(vec![b])));
        }
        let x = read(
            &tiff(
                true,
                &Parts {
                    gps,
                    ..Parts::default()
                },
            ),
            &limits(),
        )
        .unwrap()
        .unwrap();
        (x.gps.and_then(|g| g.altitude_milli), x.skipped)
    };
    assert_eq!(alt(None, (5, 2)), (Some(2500), 0));
    assert_eq!(alt(Some(0), (5, 2)), (Some(2500), 0));
    assert_eq!(alt(Some(1), (5, 2)), (Some(-2500), 0));
    assert_eq!(alt(Some(2), (5, 2)), (Some(2500), 0));
    assert_eq!(alt(Some(3), (5, 2)), (Some(-2500), 0));
    // An unknown reference is skipped and the altitude read as above.
    assert_eq!(alt(Some(9), (5, 2)), (Some(2500), 1));
    assert_eq!(alt(Some(0), (5, 0)), (None, 0));
}

#[test]
fn gps_off_does_not_parse_a_hostile_gps_ifd() {
    let le = true;
    let off = Limits {
        gps: false,
        ..limits()
    };
    let six = [6, 0, 0, 0];
    let g = 8 + 2 + 24 + 4;
    let ifd0 = table(
        le,
        2,
        &[
            ent(le, ORIENT, 3, 1, six),
            ent(le, 0x8825, 4, 1, long(le, g)),
        ],
        0,
    );
    let mut b = ifd0;
    b.extend(table(le, 2000, &[], 0)); // a count past the ceiling
    b.extend(vec![0; 12 * 2000]);
    assert_eq!(
        parse_tiff(&raw(le, &b), &off).unwrap().orientation,
        Some(Orientation::Rotate90)
    );
    assert_eq!(
        parse_tiff(&raw(le, &b), &limits()),
        Err(Error::TooBig(Ceiling::Entries))
    );
}

#[test]
fn webp_chunks_are_padded_and_xmp_may_come_first() {
    let block = tiff(
        true,
        &Parts {
            ifd0: vec![e(ORIENT, V::Short(vec![6]))],
            ..Parts::default()
        },
    );
    // A WebP whose chunk before the EXIF chunk has an odd size (9, padded to 10),
    // and one whose EXIF chunk is itself odd.
    for odd in [false, true] {
        let mut b = block.clone();
        if odd {
            b.push(0);
        }
        let mut body = b"WEBPVP8X".to_vec();
        body.extend(9u32.to_le_bytes());
        body.extend([0; 9]);
        body.push(0); // the pad
        body.extend(b"EXIF");
        body.extend((b.len() as u32).to_le_bytes());
        body.extend(&b);
        if b.len() % 2 == 1 {
            body.push(0);
        }
        body.extend(b"JUNK");
        body.extend(0u32.to_le_bytes());
        let mut file = b"RIFF".to_vec();
        file.extend((body.len() as u32).to_le_bytes());
        file.extend(body);
        let x = read(&file, &limits()).unwrap().unwrap();
        assert_eq!(x.orientation, Some(Orientation::Rotate90), "odd={odd}");
    }
    // An XMP APP1 and then the Exif one.
    let mut v = vec![0xff, 0xd8, 0xff, 0xe1];
    let xmp = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta/>";
    v.extend(((xmp.len() + 2) as u16).to_be_bytes());
    v.extend(xmp);
    v.extend(&jpeg(&block)[2..]);
    let x = read(&v, &limits()).unwrap().unwrap();
    assert_eq!(x.orientation, Some(Orientation::Rotate90));
}
