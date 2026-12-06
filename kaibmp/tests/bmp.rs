//! BMP files of each kind decode to known pixels.

mod common;
use common::*;
use kaibmp::{Image, decode_bmp};

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

fn px(img: &Image) -> Vec<[u8; 4]> {
    img.rgba
        .chunks(4)
        .map(|c| [c[0], c[1], c[2], c[3]])
        .collect()
}

fn decode(file: &[u8]) -> Image {
    decode_bmp(file, &limits()).unwrap()
}

#[test]
fn twenty_four_bits_bottom_up_with_padding() {
    // 2x2: rows are 6 bytes padded to 8. The bottom row comes first.
    let pix = [
        255, 0, 0, 255, 255, 255, 0, 0, // blue, white
        0, 0, 255, 0, 255, 0, 0, 0, // red, green
    ];
    let img = decode(&bmp(&info(2, 2, 24, 0, 0), &[], &pix));
    assert_eq!((img.width, img.height), (2, 2));
    assert_eq!(px(&img), [RED, GREEN, BLUE, WHITE]);
}

#[test]
fn top_down_rows() {
    let pix = [0, 0, 255, 0, 255, 0, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0];
    let img = decode(&bmp(&info(2, -2, 24, 0, 0), &[], &pix));
    assert_eq!(px(&img), [RED, GREEN, BLUE, WHITE]);
}

#[test]
fn thirty_two_bits_ignores_the_spare_byte() {
    let pix = [0, 0, 255, 7, 0, 255, 0, 0];
    let img = decode(&bmp(&info(2, 1, 32, 0, 0), &[], &pix));
    assert_eq!(px(&img), [RED, GREEN]);
}

#[test]
fn bitfields_with_alpha_in_v4_and_v5() {
    let masks = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];
    // BGRA bytes: red at half alpha, blue opaque.
    let pix = [0, 0, 255, 128, 255, 0, 0, 255];
    for size in [108, 124] {
        let h = v45(size, 2, 1, 32, 3, masks);
        let img = decode(&bmp(&h, &[], &pix));
        assert_eq!(px(&img), [[255, 0, 0, 128], BLUE], "header {size}");
    }
    // The same masks after an INFO header: no alpha mask there.
    let mut h = info(2, 1, 32, 3, 0);
    for m in &masks[..3] {
        h.extend(u32le(*m));
    }
    assert_eq!(px(&decode(&bmp(&h, &[], &pix))), [RED, BLUE]);
}

#[test]
fn sixteen_bits_555_565_and_scaling() {
    // Default 5-5-5: red 0x7c00, green 0x03e0, blue 0x001f.
    let pix: Vec<u8> = [0x7c00u16, 0x03e0, 0x001f, 0x7fff]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let img = decode(&bmp(&info(4, 1, 16, 0, 0), &[], &pix));
    assert_eq!(px(&img), [RED, GREEN, BLUE, WHITE]);
    // 5-6-5 by bitfields; a half-scale green rounds.
    let mut h = info(2, 1, 16, 3, 0);
    for m in [0xf800u32, 0x07e0, 0x001f] {
        h.extend(u32le(m));
    }
    let pix: Vec<u8> = [0x07e0u16, 0x0400]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(px(&decode(&bmp(&h, &[], &pix))), [GREEN, [0, 130, 0, 255]]);
}

#[test]
fn palettes_at_eight_four_and_one_bit() {
    let pal = palette(&[[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]]);
    // 8 bits, 4 colours used, rows padded to 4: top row indices 0,1; bottom 2,3.
    let img = decode(&bmp(&info(2, 2, 8, 0, 4), &pal, &[2, 3, 0, 0, 0, 1, 0, 0]));
    assert_eq!(px(&img), [RED, GREEN, BLUE, WHITE]);
    // 4 bits: high nibble first. Three pixels 1,2,3 in one row.
    let img = decode(&bmp(&info(3, 1, 4, 0, 4), &pal, &[0x12, 0x30, 0, 0]));
    assert_eq!(px(&img), [GREEN, BLUE, WHITE]);
    // 1 bit: most significant bit first; a full default table is not needed.
    let two = palette(&[[0, 0, 0], [255, 255, 255]]);
    let img = decode(&bmp(
        &info(9, 1, 1, 0, 2),
        &two,
        &[0b1010_1010, 0b1000_0000, 0, 0],
    ));
    let want: Vec<[u8; 4]> = [1, 0, 1, 0, 1, 0, 1, 0, 1]
        .iter()
        .map(|b| if *b == 1 { WHITE } else { [0, 0, 0, 255] })
        .collect();
    assert_eq!(px(&img), want);
}

#[test]
fn the_core_header_has_three_byte_palette_entries() {
    let pal = [0, 0, 255, 0, 255, 0]; // BGR: red, green
    let img = decode(&bmp(&core(2, 1, 1), &pal, &[0b0100_0000, 0, 0, 0]));
    assert_eq!(px(&img), [RED, GREEN]);
    let img = decode(&bmp(&core(1, 1, 24), &[], &[255, 0, 0, 0]));
    assert_eq!(px(&img), [BLUE]);
}

#[test]
fn default_palette_size_and_a_gap_before_the_pixels() {
    // Used = 0 at 1 bit means two colours.
    let two = palette(&[[255, 0, 0], [0, 255, 0]]);
    let img = decode(&bmp_gap(
        &info(2, 1, 1, 0, 0),
        &two,
        6,
        &[0b0100_0000, 0, 0, 0],
    ));
    assert_eq!(px(&img), [RED, GREEN]);
}

#[test]
fn rle8_runs_literals_deltas_and_ends() {
    let pal = palette(&[[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
    let data = [
        3, 1, // three green
        0, 2, 1, 1, // delta: one right, one up: skips x=3 on row 0 and goes to row 1, x=4
        0, 1, // end of bitmap
    ];
    let img = decode(&bmp(&info(5, 2, 8, 1, 3), &pal, &data));
    let mut want = vec![CLEAR; 10];
    // Bottom-up: rows are stored from the bottom; row 0 (bottom) is last.
    for p in &mut want[5..8] {
        *p = GREEN;
    }
    assert_eq!(px(&img), want);

    // A literal of 3 (padded), end of line, a run, end of bitmap.
    let data = [0, 3, 2, 0, 1, 0, 0, 0, 2, 2, 0, 1];
    let img = decode(&bmp(&info(3, 2, 8, 1, 3), &pal, &data));
    // Bottom row: the literal 2, 0, 1 (blue, red, green). Top row: a run of 2 of
    // index 2 (blue) and a pixel never written (clear).
    assert_eq!(&px(&img)[3..], [BLUE, RED, GREEN]);
    assert_eq!(&px(&img)[..3], [BLUE, BLUE, CLEAR]);
}

#[test]
fn rle4_runs_and_literals() {
    let pal = palette(&[[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]]);
    // A run of 3 of 0x12: indices 1,2,1. A literal of 3: 0x30, 0x20 (3,0,2; the last nibble unused), padded.
    let data = [3, 0x12, 0, 3, 0x30, 0x20, 0, 1];
    let img = decode(&bmp(&info(6, 1, 4, 2, 4), &pal, &data));
    assert_eq!(px(&img), [GREEN, BLUE, GREEN, WHITE, RED, BLUE]);
}

#[test]
fn rle_may_stop_between_codes() {
    let pal = palette(&[[255, 0, 0], [0, 255, 0]]);
    let img = decode(&bmp(&info(2, 1, 8, 1, 2), &pal, &[2, 1]));
    assert_eq!(px(&img), [GREEN, GREEN]);
}

#[test]
fn zero_alpha_in_a_bitfields_bmp_means_no_alpha() {
    let masks = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000];
    let h = v45(108, 2, 1, 32, 3, masks);
    // Every alpha byte is 0: drawn opaque. One nonzero: all alphas are kept.
    let img = decode(&bmp(&h, &[], &[0, 0, 255, 0, 255, 0, 0, 0]));
    assert_eq!(px(&img), [RED, BLUE]);
    let img = decode(&bmp(&h, &[], &[0, 0, 255, 0, 255, 0, 0, 9]));
    assert_eq!(px(&img), [[255, 0, 0, 0], [0, 0, 255, 9]]);
}
