//! Work follows the file and the output, not what the header claims: a
//! counting allocator totals every byte asked for while a file is decoded.
//! The tests take turns so nothing else allocates while one counts.

mod common;
use common::*;
use kaibmp::{Error, Icon, Limits, decode_bmp, decode_icon};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;
static ASKED: AtomicUsize = AtomicUsize::new(0);
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.fetch_add(l.size(), Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.fetch_add(n.saturating_sub(l.size()), Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// Runs `f` and returns the bytes it asked for.
fn counted<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.load(Ordering::Relaxed);
    let out = f();
    (out, ASKED.load(Ordering::Relaxed) - before)
}

const SLACK: usize = 4096;

#[test]
fn a_header_that_claims_much_costs_nothing_when_the_file_lacks_it() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let roomy = Limits {
        max_pixels: 64_000_000,
        ..limits()
    };
    for (w, h, bpp) in [
        (8_000, 8_000, 32),
        (16_384, 3_900, 24),
        (64_000_000, 1, 8),
        (1, 16_384, 1),
    ] {
        let file = bmp(&info(w, h, bpp, 0, 0), &[], &[0; 64]);
        let (got, bytes) = counted(|| decode_bmp(&file, &roomy));
        assert!(got.is_err(), "{w}x{h}x{bpp}");
        assert!(bytes <= SLACK, "{w}x{h}x{bpp}: {bytes} bytes");
    }
    // The same for an icon's DIB.
    let d = icon_dib(8_000, 8_000, 32, &[], &[0; 16], &[0; 16]);
    let file = ico_file(
        1,
        &[Part {
            w: 0,
            h: 0,
            a: 1,
            b: 32,
            data: &d,
        }],
    );
    let (got, bytes) = counted(|| decode_icon(&file, 256, &roomy));
    assert_eq!(got.unwrap_err(), Error::Truncated);
    assert!(bytes <= SLACK, "{bytes}");
}

#[test]
fn a_decode_asks_for_its_output_and_little_else() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = (1_000usize, 1_000usize);
    let out = w * h * 4;
    let pal = palette(&[[1, 2, 3]; 256]);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        (
            "24",
            bmp(
                &info(w as i32, h as i32, 24, 0, 0),
                &[],
                &vec![9; (w * 3).div_ceil(4) * 4 * h],
            ),
        ),
        (
            "32",
            bmp(
                &info(w as i32, -(h as i32), 32, 0, 0),
                &[],
                &vec![9; w * 4 * h],
            ),
        ),
        (
            "16",
            bmp(
                &info(w as i32, h as i32, 16, 0, 0),
                &[],
                &vec![9; w * 2 * h],
            ),
        ),
        (
            "8",
            bmp(&info(w as i32, h as i32, 8, 0, 0), &pal, &vec![9; w * h]),
        ),
        (
            "1",
            bmp(
                &info(w as i32, h as i32, 1, 0, 2),
                &palette(&[[0; 3]; 2]),
                &vec![9; w.div_ceil(32) * 4 * h],
            ),
        ),
    ];
    for (name, file) in &cases {
        let (got, bytes) = counted(|| decode_bmp(file, &limits()));
        assert_eq!(got.unwrap().rgba.len(), out, "{name}");
        assert!(bytes <= out + SLACK, "{name}: {bytes} for {out}");
    }
    // RLE: a file of two bytes per run asks for the image and nothing more.
    let mut rle = Vec::new();
    for _ in 0..h {
        for _ in 0..w / 250 {
            rle.extend([250, 7]);
        }
        rle.extend([0, 0]);
    }
    rle.extend([0, 1]);
    let file = bmp(&info(w as i32, h as i32, 8, 1, 256), &pal, &rle);
    let (got, bytes) = counted(|| decode_bmp(&file, &limits()));
    assert_eq!(got.unwrap().rgba.len(), out);
    assert!(bytes <= out + SLACK, "rle: {bytes}");
    // An RLE image of nothing but the end code is a blank canvas, at the ceiling.
    let file = bmp(&info(5_000, 5_000, 8, 1, 256), &pal, &[0, 1]);
    let (got, bytes) = counted(|| decode_bmp(&file, &limits()));
    assert_eq!(got.unwrap().rgba.len(), 100_000_000);
    assert!(bytes <= 100_000_000 + SLACK, "blank: {bytes}");
}

#[test]
fn a_directory_costs_its_entries_and_a_decode_one_image() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let d = icon_dib(4, 4, 32, &[], &[5; 64], &[0; 16]);
    let parts: Vec<Part> = (0..256)
        .map(|_| Part {
            w: 4,
            h: 4,
            a: 1,
            b: 32,
            data: &d,
        })
        .collect();
    let file = ico_file(1, &parts);
    let (icon, bytes) = counted(|| Icon::parse(&file, &limits()).unwrap());
    assert!(bytes <= 256 * 40 + SLACK, "{bytes}");
    let (found, bytes) = counted(|| (icon.best(5), icon.decode(0).unwrap()));
    assert_eq!(found.0, Some(0));
    assert!(bytes <= 4 * 4 * 4 + SLACK, "{bytes}");
    // 65,535 entries claimed: refused by count, nothing allocated.
    let mut lie = vec![0, 0, 1, 0, 0xff, 0xff];
    lie.extend(vec![0; 1000]);
    let (got, bytes) = counted(|| Icon::parse(&lie, &limits()).err());
    assert!(got.is_some());
    assert!(bytes <= SLACK, "{bytes}");
}

#[test]
fn a_big_decode_runs_in_a_blink() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // Time is not asserted tightly: a 16-megapixel 32-bit image through the
    // bit-mask path is read once, so a generous bound catches a quadratic one.
    let (w, h) = (4_000, 4_000);
    let file = bmp(
        &info(w, h, 32, 0, 0),
        &[],
        &vec![3; w as usize * h as usize * 4],
    );
    let start = std::time::Instant::now();
    let img = decode_bmp(&file, &limits()).unwrap();
    assert_eq!(img.rgba.len(), 64_000_000);
    assert!(start.elapsed().as_secs() < 60);
}
