//! LUT tags that lie: each is a named error, held to `Limits`, and no cut or
//! flipped byte panics (and what does build, runs).

mod common;
mod lutkit;
use common::*;
use kaiicc::{Ceiling, Error, Limits, LutFault, Profile, Unsupported};
use lutkit::*;

fn run(p: &[u8], l: &Limits) -> Result<kaiicc::Transform, Error> {
    Profile::parse(p, l)?.to_srgb()
}

fn err(p: &[u8]) -> Error {
    run(p, &limits()).map(|_| ()).unwrap_err()
}

fn id_clut(grid: usize) -> Vec<u16> {
    clut_of(grid, &|c| c.map(|v| (v * 65535.0).round() as u16))
}

fn good_mab() -> Mab {
    Mab {
        inputs: 3,
        outputs: 3,
        b: three(curv_identity()),
        clut: mab_clut(&[3, 3, 3], 2, &id_clut(3)),
        a: three(curv_identity()),
        ..Mab::default()
    }
}

fn mab_err(m: &Mab) -> Error {
    err(&rgb_lut(m.bytes(), *b"XYZ "))
}

fn good16(grid: u8) -> Vec<u8> {
    let id = ramp16(2);
    mft2(
        3,
        grid,
        &[id.clone(), id.clone(), id.clone()],
        &id_clut(usize::from(grid)),
        &[id.clone(), id.clone(), id],
    )
}

fn lut16_err(d: Vec<u8>) -> Error {
    err(&rgb_lut(d, *b"XYZ "))
}

fn fault(f: LutFault) -> Error {
    Error::Lut(f)
}

#[test]
fn the_good_ones_are_good() {
    assert!(run(&rgb_lut(good_mab().bytes(), *b"XYZ "), &limits()).is_ok());
    assert!(run(&rgb_lut(good16(5), *b"XYZ "), &limits()).is_ok());
}

#[test]
fn grid_points_of_0_or_1() {
    for g in [0u8, 1] {
        // lut16 and lut8.
        let mut d = good16(5);
        d[10] = g;
        assert_eq!(lut16_err(d), fault(LutFault::Grid), "lut16 {g}");
        let id = vec![ramp8(), ramp8(), ramp8()];
        let mut d = mft1(3, 5, &id, &vec![0u8; 5 * 5 * 5 * 3], &id);
        d[10] = g;
        assert_eq!(
            err(&rgb_lut(d, *b"Lab ")),
            fault(LutFault::Grid),
            "lut8 {g}"
        );
        // mAB, in each of the three dimensions.
        for dim in 0..3 {
            let mut grid = [3u8, 3, 3];
            grid[dim] = g;
            let m = Mab {
                clut: mab_clut(&grid, 2, &id_clut(3)),
                ..good_mab()
            };
            assert_eq!(mab_err(&m), fault(LutFault::Grid), "mab {g} dim {dim}");
        }
    }
}

#[test]
fn clut_sizes_that_overflow_or_pass_the_tag_or_the_ceiling() {
    // 255 points a side: 49 million entries claimed, a few hundred bytes held.
    let mut d = good16(5);
    d[10] = 255;
    assert_eq!(lut16_err(d), Error::TagShort(*b"A2B1"));
    let m = Mab {
        clut: mab_clut(&[255, 255, 255], 2, &[0; 8]),
        ..good_mab()
    };
    assert_eq!(mab_err(&m), Error::TagShort(*b"A2B1"));
    // The output tables (3 x 2 entries of 2 bytes) and one CLUT entry cut off.
    let whole = good16(5);
    let cut = &whole[..whole.len() - 12 - 2];
    assert_eq!(lut16_err(cut.to_vec()), Error::TagShort(*b"A2B1"));
    // The output tables alone cut: the CLUT is whole and the tag is still short.
    let cut = &whole[..whole.len() - 12];
    assert_eq!(lut16_err(cut.to_vec()), Error::TagShort(*b"A2B1"));
    assert!(run(&rgb_lut(whole.clone(), *b"XYZ "), &limits()).is_ok());
    // One that fits the tag and not the ceiling (tested on `mAB` and `lut16`).
    let tight = Limits {
        max_clut: 5 * 5 * 5 * 3 - 1,
        ..limits()
    };
    assert_eq!(
        run(&rgb_lut(good16(5), *b"XYZ "), &tight)
            .map(|_| ())
            .unwrap_err(),
        Error::TooBig(Ceiling::Clut)
    );
    let ok = Limits {
        max_clut: 5 * 5 * 5 * 3,
        ..limits()
    };
    assert!(run(&rgb_lut(good16(5), *b"XYZ "), &ok).is_ok());
    let zero = Limits {
        max_clut: 0,
        ..limits()
    };
    assert_eq!(
        run(&rgb_lut(good_mab().bytes(), *b"XYZ "), &zero)
            .map(|_| ())
            .unwrap_err(),
        Error::TooBig(Ceiling::Clut)
    );
    // Tables of 0, 1 and too many entries.
    for n in [0u16, 1, 4097, u16::MAX] {
        let mut d = good16(5);
        d[48..50].copy_from_slice(&n.to_be_bytes());
        assert!(
            matches!(
                lut16_err(d),
                Error::Lut(LutFault::Table) | Error::TagShort(_)
            ),
            "n {n}"
        );
        let mut d = good16(5);
        d[50..52].copy_from_slice(&n.to_be_bytes());
        assert!(
            matches!(
                lut16_err(d),
                Error::Lut(LutFault::Table) | Error::TagShort(_)
            ),
            "m {n}"
        );
    }
    let mut d = good16(5);
    d[48..50].copy_from_slice(&0u16.to_be_bytes());
    assert_eq!(lut16_err(d), fault(LutFault::Table));
    let low = Limits {
        max_curve: 1,
        ..limits()
    };
    assert_eq!(
        run(&rgb_lut(good16(5), *b"XYZ "), &low)
            .map(|_| ())
            .unwrap_err(),
        Error::TooBig(Ceiling::Curve)
    );
}

#[test]
fn channel_counts_that_do_not_match_the_space() {
    // lut16 and mAB: RGB wants 3 in and 3 out.
    for (i, o) in [
        (0u8, 3u8),
        (1, 3),
        (2, 3),
        (4, 3),
        (3, 0),
        (3, 1),
        (3, 4),
        (255, 255),
    ] {
        let mut d = good16(5);
        d[8] = i;
        d[9] = o;
        assert_eq!(lut16_err(d), fault(LutFault::Channels), "lut16 {i} {o}");
        let m = Mab {
            inputs: i,
            outputs: o,
            ..good_mab()
        };
        assert_eq!(mab_err(&m), fault(LutFault::Channels), "mab {i} {o}");
    }
    // A gray profile wants 1 in.
    let gray = |d: Vec<u8>| err(&lut_profile(*b"A2B0", d, *b"GRAY", *b"XYZ ", 4));
    assert_eq!(gray(good16(5)), fault(LutFault::Channels));
    assert_eq!(gray(good_mab().bytes()), fault(LutFault::Channels));
    // An mAB with no CLUT cannot change the channel count.
    let only_b = Mab {
        inputs: 1,
        outputs: 3,
        b: three(curv_identity()),
        ..Mab::default()
    };
    assert_eq!(
        err(&lut_profile(
            *b"A2B0",
            only_b.bytes(),
            *b"GRAY",
            *b"XYZ ",
            4
        )),
        fault(LutFault::Channels)
    );
    // CMYK is still refused before any of this.
    let p = lut_profile(*b"A2B0", good16(5), *b"CMYK", *b"Lab ", 4);
    assert_eq!(err(&p), Error::Unsupported(Unsupported::Cmyk));
}

#[test]
fn mab_offsets_that_leave_the_tag_or_overlap() {
    let base = good_mab();
    let len = base.bytes().len() as u32;
    // Each offset (b, matrix, m, clut, a) outside the tag, inside the header, or
    // not a multiple of 4.
    for (slot, o) in
        (0..5).flat_map(|s| [len, len + 4, u32::MAX, 31, 16, 4, 33, 35, 1].map(|o| (s, o)))
    {
        let mut m = base.clone();
        m.over[slot] = Some(o);
        let e = mab_err(&m);
        assert!(
            matches!(e, Error::Lut(LutFault::Offset | LutFault::Channels)),
            "slot {slot} offset {o}: {e:?}"
        );
    }
    // B missing.
    let mut m = base.clone();
    m.over[0] = Some(0);
    assert_eq!(mab_err(&m), fault(LutFault::Offset));
    // M without a matrix, a matrix without M, a CLUT without A, A without a CLUT.
    let k = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    let with_m = Mab {
        m: three(curv_identity()),
        ..base.clone()
    };
    assert_eq!(mab_err(&with_m), fault(LutFault::Offset));
    let with_mat = Mab {
        matrix: mab_matrix(k, [0.0; 3]),
        ..base.clone()
    };
    assert_eq!(mab_err(&with_mat), fault(LutFault::Offset));
    let no_a = Mab {
        a: vec![],
        ..base.clone()
    };
    assert_eq!(mab_err(&no_a), fault(LutFault::Offset));
    let no_clut = Mab {
        clut: vec![],
        ..base.clone()
    };
    assert_eq!(mab_err(&no_clut), fault(LutFault::Offset));
    // Elements that share bytes are a well-formed tag (one curve set used twice,
    // say) and are read: the A curves on the B curves, the M curves on them, the
    // matrix inside them (nonsense numbers, still bounded).
    let b_at = 32u32;
    let mut m = base.clone();
    m.over[4] = Some(b_at);
    assert!(run(&rgb_lut(m.bytes(), *b"XYZ "), &limits()).is_ok());
    let full = Mab {
        m: three(curv_identity()),
        matrix: mab_matrix(k, [0.0; 3]),
        ..base.clone()
    };
    assert!(run(&rgb_lut(full.bytes(), *b"XYZ "), &limits()).is_ok());
    let mut m = full.clone();
    m.over[2] = Some(32);
    exercise(&rgb_lut(m.bytes(), *b"XYZ "));
    assert!(run(&rgb_lut(m.bytes(), *b"XYZ "), &limits()).is_ok());
    let mut m = full.clone();
    m.over[1] = Some(36);
    exercise(&rgb_lut(m.bytes(), *b"XYZ "));
    assert!(run(&rgb_lut(m.bytes(), *b"XYZ "), &limits()).is_ok());
    // The CLUT on the A curves reads what is there as a CLUT: whatever that is
    // is named, not a panic.
    let a_at = 32 + (full.b.len() + full.matrix.len() + full.m.len() + full.clut.len()) as u32;
    let mut m = full.clone();
    m.over[3] = Some(a_at);
    assert!(matches!(
        mab_err(&m),
        Error::Lut(LutFault::Precision | LutFault::Grid) | Error::TagShort(_)
    ));
    let mut m = full.clone();
    m.over = [Some(32); 5];
    exercise(&rgb_lut(m.bytes(), *b"XYZ "));
    // The matrix and the CLUT need 48 and 20 bytes: placed with less than that
    // left in the tag (the whole tag is `len` bytes), each is `Offset`.
    let len = full.bytes().len() as u32;
    for back in [4, 20, 44] {
        let mut m = full.clone();
        m.over[1] = Some(len - back);
        assert_eq!(
            mab_err(&m),
            fault(LutFault::Offset),
            "matrix {back} from the end"
        );
    }
    for back in [4, 8, 12, 16] {
        let mut m = full.clone();
        m.over[3] = Some(len - back);
        assert_eq!(
            mab_err(&m),
            fault(LutFault::Offset),
            "CLUT {back} from the end"
        );
    }
    // A curve whose own length runs past the tag.
    let mut m = base.clone();
    m.b = curves(&[curv_lying(1_000, 2), curv_identity(), curv_identity()]);
    assert!(matches!(
        mab_err(&m),
        Error::Lut(LutFault::Offset) | Error::TooBig(_)
    ));
    let big = Limits {
        max_curve: 100,
        ..limits()
    };
    assert_eq!(
        run(&rgb_lut(m.bytes(), *b"XYZ "), &big)
            .map(|_| ())
            .unwrap_err(),
        Error::TooBig(Ceiling::Curve)
    );
    // A curve of a type that is not one, and a para function above 4.
    let mut m = base.clone();
    m.b = three(b"xxxx\0\0\0\0\0\0\0\0".to_vec());
    assert_eq!(
        mab_err(&m),
        Error::Unsupported(Unsupported::CurveType(*b"xxxx"))
    );
    let mut m = base.clone();
    m.b = three(para_raw(9, &[0; 5]));
    assert_eq!(mab_err(&m), Error::Unsupported(Unsupported::Para(9)));
}

#[test]
fn precision_bytes_other_than_1_or_2() {
    for p in [0u8, 3, 4, 8, 16, 255] {
        let m = Mab {
            clut: mab_clut(&[3, 3, 3], p, &id_clut(3)),
            ..good_mab()
        };
        assert_eq!(mab_err(&m), fault(LutFault::Precision), "{p}");
    }
}

#[test]
fn types_and_pcs_that_do_not_go_together() {
    // A tag of another type, and lut8 with an XYZ PCS.
    assert_eq!(
        lut16_err(b"para\0\0\0\0xxxxxxxx".to_vec()),
        Error::TagType(*b"A2B1")
    );
    assert_eq!(lut16_err(vec![]), Error::TagShort(*b"A2B1"));
    assert_eq!(lut16_err(vec![b'm'; 7]), Error::TagShort(*b"A2B1"));
    let id = vec![ramp8(), ramp8(), ramp8()];
    let d = mft1(3, 2, &id, &[0u8; 24], &id);
    assert_eq!(err(&rgb_lut(d, *b"XYZ ")), fault(LutFault::Pcs));
}

fn exercise(p: &[u8]) {
    if let Ok(t) = run(p, &limits()) {
        let mut px: Vec<u8> = (0..=255u8).flat_map(|v| [v, 255 - v, v / 2, 9]).collect();
        t.apply(&mut px).unwrap();
        for c in px.chunks(4) {
            assert_eq!(c[3], 9);
        }
    }
}

#[test]
fn no_cut_or_flipped_byte_panics() {
    let shapes: Vec<(&str, Vec<u8>, [u8; 4])> = vec![
        ("mab", good_mab().bytes(), *b"XYZ "),
        (
            "mab full",
            Mab {
                m: three(curv_identity()),
                matrix: mab_matrix(
                    [[0.5, 0.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.5]],
                    [0.0; 3],
                ),
                clut: mab_clut(&[2, 2, 2], 1, &id_clut(2)),
                a: three(srgb_trc()),
                ..good_mab()
            }
            .bytes(),
            *b"Lab ",
        ),
        ("lut16", good16(3), *b"XYZ "),
        ("lut16 lab", good16(3), *b"Lab "),
        (
            "lut8",
            mft1(
                3,
                2,
                &[ramp8(), ramp8(), ramp8()],
                &[7u8; 24],
                &[ramp8(), ramp8(), ramp8()],
            ),
            *b"Lab ",
        ),
    ];
    for (name, tag, pcs) in shapes {
        let full = rgb_lut(tag.clone(), pcs);
        exercise(&full);
        for cut in 0..tag.len() {
            let p = rgb_lut(tag[..cut].to_vec(), pcs);
            exercise(&p);
        }
        for at in 0..tag.len() {
            for v in [0x00u8, 0x01, 0x7F, 0xFF] {
                let mut t = tag.clone();
                t[at] = v;
                exercise(&rgb_lut(t, pcs));
            }
        }
        let _ = name;
    }
}
