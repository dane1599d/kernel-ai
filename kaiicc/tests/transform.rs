//! Known colours, and what the reference pipeline says.

mod common;
use common::*;
use kaiicc::{Class, Error, Profile, Space, Transform};

fn tf(p: &[u8]) -> Transform {
    Profile::parse(p, &limits()).unwrap().to_srgb().unwrap()
}

/// A grid of colours, steps of 15 and the extremes.
fn grid() -> Vec<[u8; 3]> {
    let vals: Vec<u8> = (0..=255).step_by(15).chain([1, 2, 254, 255]).collect();
    let mut v = Vec::new();
    for &r in &vals {
        for &g in &vals {
            for &b in &vals {
                v.push([r, g, b]);
            }
        }
    }
    v
}

#[test]
fn header_and_extras() {
    let bytes = srgb_like();
    let p = Profile::parse(&bytes, &limits()).unwrap();
    let h = p.header();
    assert_eq!((h.major, h.minor), (4, 2));
    assert_eq!(h.class, Class::Display);
    assert_eq!((h.space, h.pcs), (Space::Rgb, Space::Xyz));
    assert_eq!(h.size as usize, bytes.len());
    let w = p.white_point().unwrap().unwrap();
    assert_eq!((w.x, w.y, w.z), (s15(0.9642), s15(1.0), s15(0.8249)));
    let c = p.chad().unwrap().unwrap();
    assert_eq!(c[0], s15(1.0478));
    assert_eq!(c[8], s15(0.7518));
    assert_eq!(p.tags().count(), 8);
    assert!(p.tag(*b"rTRC").is_some() && p.tag(*b"nope").is_none());
    // A profile without them has none.
    let bare = build(&Hdr::default(), &rgb_tags(&SRGB, &srgb_trc())[2..]);
    let p = Profile::parse(&bare, &limits()).unwrap();
    assert_eq!((p.white_point(), p.chad()), (Ok(None), Ok(None)));
}

#[test]
fn srgb_is_identity_within_one() {
    let t = tf(&srgb_like());
    for rgb in grid() {
        assert!(near(t.pixel(rgb), rgb, 1), "{rgb:?} -> {:?}", t.pixel(rgb));
    }
    // Every gray, all the way.
    for v in 0..=255u8 {
        assert!(near(t.pixel([v, v, v]), [v, v, v], 1), "{v}");
    }
}

#[test]
fn version_two_and_other_classes_read_alike() {
    let tags = rgb_tags(&SRGB, &srgb_trc());
    for (major, class) in [(2, *b"mntr"), (2, *b"scnr"), (4, *b"spac"), (4, *b"prtr")] {
        let h = Hdr {
            major,
            class,
            ..Hdr::default()
        };
        let t = tf(&build(&h, &tags));
        assert!(near(t.pixel([200, 100, 50]), [200, 100, 50], 1));
    }
}

#[test]
fn p3_known_colours() {
    let t = tf(&p3_like());
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
    assert!(near(t.pixel([255, 255, 255]), [255, 255, 255], 1));
    // The same white and the same curve: grays stay.
    for v in 0..=255u8 {
        assert!(near(t.pixel([v, v, v]), [v, v, v], 1), "{v}");
    }
    // P3's primaries are past sRGB's: they clip to its edges.
    assert!(near(t.pixel([255, 0, 0]), [255, 0, 0], 1));
    assert!(near(t.pixel([0, 255, 0]), [0, 255, 0], 1));
    assert!(near(t.pixel([0, 0, 255]), [0, 0, 255], 1));
    // A colour inside sRGB's gamut moves, and by what the reference says.
    let got = t.pixel([200, 120, 60]);
    assert!(got[0] > 200 && got[1] < 120 && got[2] < 60, "{got:?}");
}

#[test]
fn p3_matches_the_reference() {
    let t = tf(&p3_like());
    for rgb in grid() {
        let want = reference(&P3, &srgb_dec, rgb);
        assert!(
            near(t.pixel(rgb), want, 1),
            "{rgb:?}: {:?} {want:?}",
            t.pixel(rgb)
        );
    }
}

#[test]
fn gamma_curves_match_the_reference() {
    // sRGB colorants with a plain gamma 2.2 (u8Fixed8: 563/256).
    let g = 563.0 / 256.0;
    let t = tf(&rgb_profile(&SRGB, &curv_gamma(2.2)));
    for rgb in grid() {
        let want = reference(&SRGB, &|v| v.powf(g), rgb);
        assert!(near(t.pixel(rgb), want, 1), "{rgb:?}");
    }
}

#[test]
fn table_curves_are_interpolated() {
    // A 1024-entry table of the sRGB decode: close to the sRGB profile.
    let tab: Vec<u16> = (0..1024)
        .map(|i| (srgb_dec(i as f64 / 1023.0) * 65535.0).round() as u16)
        .collect();
    let t = tf(&rgb_profile(&SRGB, &curv_table(&tab)));
    for rgb in grid() {
        assert!(near(t.pixel(rgb), rgb, 1), "{rgb:?}: {:?}", t.pixel(rgb));
    }
    // Two entries are a straight line (gamma 1): 128 of 255 is half.
    let line = tf(&rgb_profile(&SRGB, &curv_table(&[0, 65535])));
    let want = reference(&SRGB, &|v| v, [128, 128, 128]);
    assert!(near(line.pixel([128, 128, 128]), want, 1));
    // An empty curv is the identity.
    let id = tf(&rgb_profile(&SRGB, &curv_identity()));
    assert!(near(id.pixel([128, 128, 128]), want, 1));
}

#[test]
fn gray_profiles() {
    let g = 563.0 / 256.0;
    let t = tf(&gray22());
    for v in 0..=255u8 {
        let want = (srgb_enc((v as f64 / 255.0).powf(g)) * 255.0).round() as u8;
        let got = t.pixel([v, 7, 9]);
        assert!(got[0].abs_diff(want) <= 1, "{v}: {got:?} {want}");
        assert_eq!(got[0], got[1]);
        assert_eq!(got[1], got[2]);
    }
    assert_eq!(t.pixel([0, 0, 0]), [0, 0, 0]);
    assert_eq!(t.pixel([255, 255, 255]), [255, 255, 255]);
    // A gray profile whose curve is L*, in a Lab PCS: L* 50 is Y = 0.1842.
    let lab = tf(&gray_profile(&curv_identity(), *b"Lab "));
    let y = ((50.0f64 + 16.0) / 116.0).powi(3);
    let want = (srgb_enc(y) * 255.0).round() as u8;
    // Identity is 0 to 1 onto L* 0 to 100: 127.5 of 255 is 50.
    assert!(lab.pixel([128, 128, 128])[0].abs_diff(want) <= 2);
    assert_eq!(lab.pixel([255, 255, 255]), [255, 255, 255]);
}

#[test]
fn alpha_is_kept_and_buffers_are_whole_pixels() {
    let t = tf(&p3_like());
    let mut buf = vec![200u8, 120, 60, 17, 0, 0, 0, 255, 255, 255, 255, 0];
    let want = [
        t.pixel([200, 120, 60]),
        t.pixel([0, 0, 0]),
        t.pixel([255; 3]),
    ];
    t.apply(&mut buf).unwrap();
    assert_eq!(&buf[0..3], &want[0]);
    assert_eq!(buf[3], 17);
    assert_eq!(&buf[4..7], &want[1]);
    assert_eq!(buf[7], 255);
    assert_eq!(&buf[8..11], &want[2]);
    assert_eq!(buf[11], 0);
    t.apply(&mut []).unwrap();
    let mut odd = [1u8, 2, 3, 4, 5];
    assert_eq!(t.apply(&mut odd), Err(Error::Buffer));
    assert_eq!(odd, [1, 2, 3, 4, 5]);
}

#[test]
fn matrix_wins_over_a_lut_that_is_also_there() {
    let mut tags = rgb_tags(&SRGB, &srgb_trc());
    tags.push((*b"A2B0", b"mAB \0\0\0\0".to_vec()));
    let t = tf(&build(&Hdr::default(), &tags));
    assert!(near(t.pixel([10, 200, 90]), [10, 200, 90], 1));
}

#[test]
fn shared_curve_data_is_read() {
    // rTRC, gTRC and bTRC are one span.
    let trc = srgb_trc();
    let base = table_end(6) as u32;
    let mut body = Vec::new();
    for c in &SRGB {
        body.extend(xyz(c[0], c[1], c[2]));
    }
    body.extend(&trc);
    let n = trc.len() as u32;
    let p = build_raw(
        &Hdr::default(),
        &[
            (*b"rXYZ", base, 20),
            (*b"gXYZ", base + 20, 20),
            (*b"bXYZ", base + 40, 20),
            (*b"rTRC", base + 60, n),
            (*b"gTRC", base + 60, n),
            (*b"bTRC", base + 60, n),
        ],
        &body,
    );
    let t = tf(&p);
    assert!(near(t.pixel([30, 60, 90]), [30, 60, 90], 1));
}
