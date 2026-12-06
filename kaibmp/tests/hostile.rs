//! Files that lie: each is a named error, not a panic or a wild read.

mod common;
use common::*;
use kaibmp::{Ceiling, Error, Icon, Limits, decode_bmp, decode_icon};

fn err(file: &[u8]) -> Error {
    decode_bmp(file, &limits()).unwrap_err()
}

fn ico_err(file: &[u8]) -> Error {
    decode_icon(file, 16, &limits()).unwrap_err()
}

#[test]
fn not_the_formats() {
    assert_eq!(err(b""), Error::NotBmp);
    assert_eq!(err(b"B"), Error::NotBmp);
    assert_eq!(err(b"PNG....."), Error::NotBmp);
    assert_eq!(err(b"BM"), Error::Truncated);
    assert_eq!(ico_err(b""), Error::NotIcon);
    assert_eq!(ico_err(&[0, 0, 3, 0, 1, 0]), Error::NotIcon);
    assert_eq!(ico_err(&[1, 0, 1, 0, 1, 0]), Error::NotIcon);
    assert_eq!(ico_err(&[0, 0, 1, 0, 0, 0]), Error::Empty);
}

#[test]
fn sizes_past_the_ceilings_are_refused_before_any_allocation() {
    let pix = [0u8; 16];
    let too = |w: i32, h: i32, want: Error| {
        assert_eq!(err(&bmp(&info(w, h, 24, 0, 0), &[], &pix)), want, "{w}x{h}");
    };
    too(16_385, 1, Error::TooBig(Ceiling::Side));
    too(1, 16_385, Error::TooBig(Ceiling::Side));
    too(1, -16_385, Error::TooBig(Ceiling::Side));
    too(i32::MAX, 1, Error::TooBig(Ceiling::Side));
    too(1, i32::MIN, Error::TooBig(Ceiling::Side));
    too(8_000, 8_000, Error::TooBig(Ceiling::Pixels)); // 64 MP > 32 MP
    // Raised ceilings are still held to 64 MP.
    let huge = Limits {
        max_side: u32::MAX,
        max_pixels: u64::MAX,
        ..limits()
    };
    let file = bmp(&info(i32::MAX, i32::MAX, 32, 0, 0), &[], &pix);
    assert_eq!(
        decode_bmp(&file, &huge).unwrap_err(),
        Error::TooBig(Ceiling::Pixels)
    );
    let file = bmp(&info(8_001, 8_000, 24, 0, 0), &[], &pix);
    assert_eq!(
        decode_bmp(&file, &huge).unwrap_err(),
        Error::TooBig(Ceiling::Pixels)
    );
    let tiny = Limits {
        max_input: 10,
        ..limits()
    };
    assert_eq!(
        decode_bmp(&[0; 11], &tiny).unwrap_err(),
        Error::TooBig(Ceiling::Input)
    );
}

#[test]
fn an_image_larger_than_the_file_is_truncated_not_allocated() {
    // 4,000 x 4,000 at 32 bits claims 64 MB; the file has 16 bytes.
    assert_eq!(
        err(&bmp(&info(4_000, 4_000, 32, 0, 0), &[], &[0; 16])),
        Error::Truncated
    );
    // One byte short of a 3x3 24-bit image (12-byte rows).
    assert_eq!(
        err(&bmp(&info(3, 3, 24, 0, 0), &[], &[0; 35])),
        Error::Truncated
    );
    // The widest row the pixel ceiling allows, one pixel high, with no data.
    assert_eq!(
        err(&bmp(&info(16_384, 1, 32, 0, 0), &[], &[])),
        Error::Truncated
    );
}

#[test]
fn offsets_and_sizes_past_the_file() {
    let good = bmp(&info(1, 1, 24, 0, 0), &[], &[0, 0, 0, 0]);
    for off in [0u32, 13, 54 - 1, 55, 1000, u32::MAX] {
        let mut f = good.clone();
        f[10..14].copy_from_slice(&off.to_le_bytes());
        let want = if off == 55 {
            Error::Truncated
        } else {
            Error::Offset
        };
        assert_eq!(err(&f), want, "offset {off}");
    }
    // The header cut short, at every length.
    for n in 14..good.len() - 4 {
        let mut f = good[..n].to_vec();
        f[10..14].copy_from_slice(&(n as u32).to_le_bytes());
        assert!(
            matches!(err(&f), Error::Truncated | Error::Header | Error::Offset),
            "{n}"
        );
    }
    // A palette that runs past the file.
    let pal = palette(&[[1, 2, 3]]);
    assert_eq!(
        err(&bmp(&info(1, 1, 8, 0, 200), &pal, &[0; 4])),
        Error::Truncated
    );
    // A header size that is none of the known ones, or past the data.
    let mut h = info(1, 1, 24, 0, 0);
    h[0] = 41;
    assert_eq!(err(&bmp(&h, &[], &[0; 4])), Error::Header);
    assert_eq!(
        err(&bmp(&v45(124, 1, 1, 24, 0, [0; 4])[..60], &[], &[0; 4])),
        Error::Truncated
    );
}

#[test]
fn odd_headers() {
    let pix = [0u8; 8];
    assert_eq!(
        err(&bmp(&info(0, 1, 24, 0, 0), &[], &pix)),
        Error::Dimensions
    );
    assert_eq!(
        err(&bmp(&info(1, 0, 24, 0, 0), &[], &pix)),
        Error::Dimensions
    );
    assert_eq!(
        err(&bmp(&info(-1, 1, 24, 0, 0), &[], &pix)),
        Error::Dimensions
    );
    assert_eq!(
        err(&bmp(&info(i32::MIN, 1, 24, 0, 0), &[], &pix)),
        Error::Dimensions
    );
    assert!(matches!(
        err(&bmp(&info(1, 1, 2, 0, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    assert!(matches!(
        err(&bmp(&info(1, 1, 24, 4, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    assert!(matches!(
        err(&bmp(&info(1, 1, 24, 5, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    assert!(matches!(
        err(&bmp(&info(1, 1, 24, 6, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    // RLE at the wrong depth; bitfields at 24; 16 bits in a CORE header.
    assert!(matches!(
        err(&bmp(&info(1, 1, 4, 1, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    assert!(matches!(
        err(&bmp(&info(1, 1, 8, 2, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    assert!(matches!(
        err(&bmp(&info(1, 1, 24, 3, 0), &[], &pix)),
        Error::Unsupported(_)
    ));
    assert!(matches!(
        err(&bmp(&core(1, 1, 16), &[], &pix)),
        Error::Unsupported(_)
    ));
    // Planes other than one.
    let mut h = info(1, 1, 24, 0, 0);
    h[12] = 2;
    assert_eq!(err(&bmp(&h, &[], &pix)), Error::Header);
}

#[test]
fn palettes_too_big_and_indices_past_them() {
    let pix = [0u8; 8];
    assert_eq!(
        err(&bmp(&info(1, 1, 1, 0, 3), &palette(&[[0; 3]; 3]), &pix)),
        Error::Palette
    );
    assert_eq!(err(&bmp(&info(1, 1, 8, 0, 257), &[], &pix)), Error::Palette);
    assert_eq!(
        err(&bmp(&info(1, 1, 24, 0, 1000), &[], &pix)),
        Error::Palette
    );
    // 8 bits with 2 colours and an index of 2, bottom-up and top-down.
    let pal = palette(&[[1, 1, 1], [2, 2, 2]]);
    assert_eq!(
        err(&bmp(&info(1, 1, 8, 0, 2), &pal, &[2, 0, 0, 0])),
        Error::Palette
    );
    assert_eq!(
        err(&bmp(&info(1, -1, 8, 0, 2), &pal, &[255, 0, 0, 0])),
        Error::Palette
    );
    // 4 bits with 3 colours and a nibble of 3 in the low half.
    let pal3 = palette(&[[1, 1, 1]; 3]);
    assert_eq!(
        err(&bmp(&info(2, 1, 4, 0, 3), &pal3, &[0x03, 0, 0, 0])),
        Error::Palette
    );
    // The same in RLE.
    assert_eq!(
        err(&bmp(&info(2, 1, 8, 1, 2), &pal, &[2, 5, 0, 1])),
        Error::Palette
    );
    assert_eq!(
        err(&bmp(&info(2, 1, 4, 2, 3), &pal3, &[2, 0x33, 0, 1])),
        Error::Palette
    );
}

#[test]
fn rle_codes_that_leave_the_row_or_the_image() {
    let pal = palette(&[[1, 1, 1], [2, 2, 2]]);
    let f = |w, h, data: &[u8]| err(&bmp(&info(w, h, 8, 1, 2), &pal, data));
    assert_eq!(f(2, 2, &[3, 0, 0, 1]), Error::Rle); // run past the row
    assert_eq!(f(2, 2, &[1, 0, 2, 0, 0, 1]), Error::Rle); // second run starts at x=1, ends past
    assert_eq!(f(2, 1, &[0, 0, 1, 0, 0, 1]), Error::Rle); // a run on the row past the last
    assert_eq!(f(2, 1, &[0, 0, 0, 0]), Error::Rle); // two line ends from a one-row image
    assert_eq!(f(4, 4, &[0, 2, 5, 0, 0, 1]), Error::Rle); // delta past the row
    assert_eq!(f(4, 4, &[0, 2, 0, 5, 0, 1]), Error::Rle); // delta past the image
    assert_eq!(f(4, 4, &[0, 2, 255, 255, 0, 1]), Error::Rle);
    assert_eq!(f(2, 1, &[0, 3, 0, 0, 0, 0, 0, 1]), Error::Rle); // literal of 3 in 2
    assert_eq!(f(4, 1, &[0, 2, 0, 1, 0, 3, 0, 0, 0, 0]), Error::Rle); // delta to the next row, then past the image
    let nib = |data: &[u8]| err(&bmp(&info(3, 1, 4, 2, 2), &pal, data));
    assert_eq!(nib(&[4, 0x11, 0, 1]), Error::Rle);
    assert_eq!(nib(&[0, 4, 0x11, 0x11, 0, 1]), Error::Rle);
    // A line end exactly at the image's end, then the end of the bitmap, is fine.
    assert!(
        decode_bmp(
            &bmp(&info(2, 1, 8, 1, 2), &pal, &[2, 1, 0, 0, 0, 1]),
            &limits()
        )
        .is_ok()
    );
}

#[test]
fn rle_codes_cut_in_half() {
    let pal = palette(&[[1, 1, 1], [2, 2, 2]]);
    let f = |data: &[u8]| err(&bmp(&info(4, 1, 8, 1, 2), &pal, data));
    assert_eq!(f(&[2]), Error::Truncated);
    assert_eq!(f(&[0, 2, 1]), Error::Truncated);
    assert_eq!(f(&[0, 4, 1, 0]), Error::Truncated);
    // An RLE image in an icon is not allowed.
    let d = icon_dib(1, 1, 8, &pal, &[1, 0], &[0; 4]);
    let mut d = d;
    d[16] = 1;
    let file = ico_file(
        1,
        &[Part {
            w: 1,
            h: 1,
            a: 1,
            b: 8,
            data: &d,
        }],
    );
    assert!(matches!(ico_err(&file), Error::Unsupported(_)));
}

#[test]
fn bit_masks_empty_overlapping_split_or_too_wide() {
    let pix = [0u8; 16];
    let with = |bpp: u16, masks: [u32; 3]| {
        let mut h = info(1, 1, bpp, 3, 0);
        for m in masks {
            h.extend(u32le(m));
        }
        err(&bmp(&h, &[], &pix))
    };
    assert_eq!(with(32, [0, 0, 0]), Error::Bitfields);
    assert_eq!(with(32, [0xff, 0xff00, 0]), Error::Bitfields); // blue empty
    assert_eq!(with(32, [0xff00, 0xff00, 0xff]), Error::Bitfields); // red and green overlap
    assert_eq!(with(32, [0xff0, 0xff00, 0xff]), Error::Bitfields); // partial overlap
    assert_eq!(with(32, [0x0f0f, 0xf000, 0x00f0]), Error::Bitfields); // red is split
    assert_eq!(with(16, [0xf800, 0x07e0, 0x1_001f]), Error::Bitfields); // past 16 bits
    assert_eq!(with(16, [0x1_0000, 0x07e0, 0x001f]), Error::Bitfields);
    // An alpha mask over the colours, in a V4 header.
    let h = v45(108, 1, 1, 32, 3, [0xff0000, 0xff00, 0xff, 0xff00]);
    assert_eq!(err(&bmp(&h, &[], &pix)), Error::Bitfields);
    // Masks that are fine are read; all 32 bits can be split among the four.
    let h = v45(
        108,
        1,
        1,
        32,
        3,
        [0x00ff_0000, 0x0000_00ff, 0x0000_ff00, 0xff00_0000],
    );
    assert!(decode_bmp(&bmp(&h, &[], &pix), &limits()).is_ok());
}

#[test]
fn a_directory_that_lies() {
    let d = [0u8; 8];
    let good = ico_file(
        1,
        &[Part {
            w: 1,
            h: 1,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    let set = |at: usize, v: u32| {
        let mut f = good.clone();
        f[at..at + 4].copy_from_slice(&v.to_le_bytes());
        f
    };
    // offset and size at 14..18 and 18..22 of the file.
    assert_eq!(ico_err(&set(18, 1000)), Error::Directory); // offset past the file
    assert_eq!(ico_err(&set(18, u32::MAX)), Error::Directory);
    assert_eq!(ico_err(&set(14, 9)), Error::Directory); // size past the end
    assert_eq!(ico_err(&set(14, u32::MAX)), Error::Directory);
    assert_eq!(ico_err(&set(14, 0)), Error::Directory); // empty
    assert_eq!(ico_err(&set(18, 10)), Error::Directory); // inside the directory
    assert_eq!(ico_err(&set(18, 0)), Error::Directory);
    // Entries counted that are not there.
    let mut f = good.clone();
    f[4] = 200;
    assert_eq!(ico_err(&f), Error::Truncated);
    // Too many entries is refused by count, before the entries are read.
    let mut f = vec![0, 0, 1, 0, 0xff, 0xff];
    assert_eq!(ico_err(&f), Error::TooBig(Ceiling::Entries));
    f.extend(vec![0; 16 * 257]);
    f[4..6].copy_from_slice(&257u16.to_le_bytes());
    assert_eq!(ico_err(&f), Error::TooBig(Ceiling::Entries));
    let icon = Icon::parse(&good, &limits()).unwrap();
    assert_eq!(icon.decode(1).unwrap_err(), Error::NoEntry);
}

#[test]
fn icon_images_that_lie() {
    let one = |d: &[u8]| {
        ico_err(&ico_file(
            1,
            &[Part {
                w: 1,
                h: 1,
                a: 1,
                b: 32,
                data: d,
            }],
        ))
    };
    // The mask is missing; the height is odd; the DIB is cut short.
    let colour = [0u8; 4];
    assert_eq!(
        one(&icon_dib(1, 1, 32, &[], &colour, &[])),
        Error::Truncated
    );
    let mut odd = icon_dib(1, 1, 32, &[], &colour, &[0; 4]);
    odd[8] = 3;
    assert_eq!(one(&odd), Error::Dimensions);
    assert_eq!(one(&odd[..30]), Error::Truncated);
    // A DIB that claims a 16k x 16k icon.
    let big = icon_dib(16_384, 16_384, 32, &[], &colour, &[0; 4]);
    assert_eq!(one(&big), Error::TooBig(Ceiling::Pixels));
    let wide = icon_dib(70_000, 1, 32, &[], &colour, &[0; 4]);
    assert_eq!(one(&wide), Error::TooBig(Ceiling::Side));
    // Not a DIB at all.
    assert_eq!(one(b"GIF89a.........."), Error::Header);
}

#[test]
fn every_prefix_and_every_byte_flip_of_a_few_files_is_an_error_or_an_image() {
    let pal = palette(&[[255, 0, 0], [0, 255, 0]]);
    let files = [
        bmp(&info(3, 2, 8, 0, 2), &pal, &[0, 1, 0, 0, 1, 0, 1, 0]),
        bmp(&info(3, 2, 8, 1, 2), &pal, &[3, 1, 0, 0, 3, 0, 0, 1]),
        bmp(
            &info(3, 2, 4, 2, 2),
            &pal,
            &[3, 0x01, 0, 0, 0, 3, 0x10, 0x10, 0, 1],
        ),
        bmp(
            &v45(124, 2, 2, 32, 3, [0xff0000, 0xff00, 0xff, 0xff000000]),
            &[],
            &[7; 16],
        ),
        ico_file(
            1,
            &[Part {
                w: 2,
                h: 1,
                a: 1,
                b: 32,
                data: &icon_dib(2, 1, 32, &[], &[1; 8], &[0; 4]),
            }],
        ),
    ];
    for file in &files {
        for n in 0..file.len() {
            let _ = decode_bmp(&file[..n], &limits());
            let _ = decode_icon(&file[..n], 16, &limits());
        }
        for at in 0..file.len() {
            for v in [0u8, 1, 0x7f, 0x80, 0xff] {
                let mut f = file.clone();
                f[at] = v;
                let _ = decode_bmp(&f, &limits());
                let _ = decode_icon(&f, 16, &limits());
            }
        }
    }
}
