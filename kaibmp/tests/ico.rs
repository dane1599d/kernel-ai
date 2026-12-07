//! Icons and cursors: entries, the closest size, masks, PNG entries.

mod common;
use common::*;
use kaibmp::{Entry, Frame, Icon, decode_icon};

fn pixels(f: Frame) -> Vec<[u8; 4]> {
    match f {
        Frame::Pixels(i) => i.rgba.chunks(4).map(|c| [c[0], c[1], c[2], c[3]]).collect(),
        Frame::Png(_) => panic!("a PNG"),
    }
}

/// A 2x1 entry at `bpp` with a flat part.
fn dib32(alpha: [u8; 2]) -> Vec<u8> {
    let colour = [0, 0, 255, alpha[0], 255, 0, 0, alpha[1]]; // red, blue
    icon_dib(2, 1, 32, &[], &colour, &[0b0100_0000, 0, 0, 0])
}

#[test]
fn thirty_two_bits_keeps_its_alpha_and_ignores_the_mask() {
    let d = dib32([128, 255]);
    let file = ico_file(
        1,
        &[Part {
            w: 2,
            h: 1,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    let got = pixels(decode_icon(&file, 2, &limits()).unwrap());
    assert_eq!(got, [[255, 0, 0, 128], [0, 0, 255, 255]]);
}

#[test]
fn thirty_two_bits_without_alpha_takes_the_mask() {
    let d = dib32([0, 0]);
    let file = ico_file(
        1,
        &[Part {
            w: 2,
            h: 1,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    let got = pixels(decode_icon(&file, 2, &limits()).unwrap());
    // The mask's second pixel is set: transparent.
    assert_eq!(got, [[255, 0, 0, 255], [0, 0, 255, 0]]);
}

#[test]
fn a_palette_entry_applies_the_and_mask() {
    let pal = palette(&[[255, 0, 0], [0, 255, 0]]);
    // 2x2 at 1 bit; rows padded to 4. Bottom row first: 1,0 then 0,1.
    let colour = [0b1000_0000, 0, 0, 0, 0b0100_0000, 0, 0, 0];
    // Mask bottom-up: bottom row clear, top row first pixel set.
    let mask = [0, 0, 0, 0, 0b1000_0000, 0, 0, 0];
    let d = icon_dib(2, 2, 1, &pal, &colour, &mask);
    let file = ico_file(
        1,
        &[Part {
            w: 2,
            h: 2,
            a: 1,
            b: 1,
            data: &d,
        }],
    );
    let got = pixels(decode_icon(&file, 2, &limits()).unwrap());
    let (r, g) = ([255, 0, 0, 255], [0, 255, 0, 255]);
    assert_eq!(got, [[255, 0, 0, 0], g, g, r]);
}

#[test]
fn twenty_four_bits_with_a_mask() {
    let colour = [0, 0, 255, 255, 0, 0, 0, 0]; // red, blue, pad
    let d = icon_dib(2, 1, 24, &[], &colour, &[0b1000_0000, 0, 0, 0]);
    let file = ico_file(
        1,
        &[Part {
            w: 2,
            h: 1,
            a: 1,
            b: 24,
            data: &d,
        }],
    );
    assert_eq!(
        pixels(decode_icon(&file, 2, &limits()).unwrap()),
        [[255, 0, 0, 0], [0, 0, 255, 255]]
    );
}

#[test]
fn a_png_entry_is_handed_back_raw() {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(b"not really a png past its signature");
    let file = ico_file(
        1,
        &[Part {
            w: 0,
            h: 0,
            a: 1,
            b: 32,
            data: &png,
        }],
    );
    match decode_icon(&file, 256, &limits()).unwrap() {
        Frame::Png(b) => assert_eq!(b, &png[..]),
        Frame::Pixels(_) => panic!("pixels"),
    }
}

#[test]
fn the_directory_and_a_cursors_hotspot() {
    let d = dib32([255, 255]);
    let file = ico_file(
        2,
        &[Part {
            w: 2,
            h: 1,
            a: 3,
            b: 4,
            data: &d,
        }],
    );
    let icon = Icon::parse(&file, &limits()).unwrap();
    assert!(icon.is_cursor());
    let want = Entry {
        width: 2,
        height: 1,
        bpp: 0,
        hotspot: Some((3, 4)),
        size: d.len() as u32,
        offset: 22,
    };
    assert_eq!(icon.entries(), [want]);
    let plain = ico_file(
        1,
        &[Part {
            w: 0,
            h: 0,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    let e = Icon::parse(&plain, &limits()).unwrap().entries()[0];
    assert_eq!((e.width, e.height, e.bpp, e.hotspot), (256, 256, 32, None));
}

fn sized(sides: &[(u8, u16)]) -> Vec<u8> {
    let d = [0u8; 8];
    let parts: Vec<Part> = sides
        .iter()
        .map(|(s, bpp)| Part {
            w: *s,
            h: *s,
            a: 1,
            b: *bpp,
            data: &d,
        })
        .collect();
    ico_file(1, &parts)
}

#[test]
fn the_closest_size_wins() {
    let file = sized(&[(16, 32), (32, 32), (48, 32), (0, 32)]);
    let icon = Icon::parse(&file, &limits()).unwrap();
    assert_eq!(icon.best(16), Some(0));
    assert_eq!(icon.best(30), Some(1));
    assert_eq!(icon.best(100), Some(2));
    assert_eq!(icon.best(1000), Some(3)); // 256
    assert_eq!(icon.best(0), Some(0));
    // A tie goes to the larger: 40 is 8 from both 32 and 48.
    assert_eq!(icon.best(40), Some(2));
}

#[test]
fn the_same_size_prefers_more_bits_then_the_first() {
    let file = sized(&[(32, 4), (32, 32), (32, 8), (32, 32)]);
    let icon = Icon::parse(&file, &limits()).unwrap();
    assert_eq!(icon.best(32), Some(1));
}

#[test]
fn a_thirty_two_bit_icon_with_alpha_may_leave_the_mask_out() {
    let colour = [0, 0, 255, 128, 255, 0, 0, 255];
    let d = icon_dib(2, 1, 32, &[], &colour, &[]);
    let file = ico_file(
        1,
        &[Part {
            w: 2,
            h: 1,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    assert_eq!(
        pixels(decode_icon(&file, 2, &limits()).unwrap()),
        [[255, 0, 0, 128], [0, 0, 255, 255]]
    );
    // Without any alpha it needs the mask.
    let d = icon_dib(2, 1, 32, &[], &[1, 1, 1, 0, 1, 1, 1, 0], &[]);
    let file = ico_file(
        1,
        &[Part {
            w: 2,
            h: 1,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    assert_eq!(
        decode_icon(&file, 2, &limits()).unwrap_err(),
        kaibmp::Error::Truncated
    );
}
