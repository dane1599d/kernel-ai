//! Allocation: indexed fields allocate nothing, and a hostile block allocates
//! no more than the caps allow. A counting global allocator, so this file has
//! one test (the counters are process-wide).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use kaih2::{Decoder, Error, Limits};

struct Counting;
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(l.size(), Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        BYTES.fetch_add(n, Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, b) = (CALLS.load(Relaxed), BYTES.load(Relaxed));
    let r = f();
    (r, CALLS.load(Relaxed) - c, BYTES.load(Relaxed) - b)
}

#[test]
fn allocation_follows_the_caps_not_the_input() {
    let l = Limits::default();
    let mut d = Decoder::new(l);
    // One entry of 4000 octets: index 62.
    let mut b = vec![0x40, 1, b'a', 0x7F, 0xA1, 0x1E];
    b.extend_from_slice(&[b'v'; 4000]);
    d.decode(&b, |_| {}).unwrap();

    // Indexed fields allocate nothing, however many: a megabyte of them is
    // refused at the cap, and 15 of them fit first.
    let bomb = vec![0xBE; 1 << 20];
    let (r, calls, bytes) = count(|| d.decode(&bomb, |_| {}));
    assert_eq!(r, Err(Error::HeaderListTooLarge));
    assert_eq!((calls, bytes), (0, 0));

    // A static index and 20,000 of them under a huge cap: still nothing.
    let mut d = Decoder::new(Limits {
        max_header_list: usize::MAX,
        ..l
    });
    let block = vec![0x82; 20_000];
    let (r, calls, _) = count(|| d.decode(&block, |_| {}));
    assert_eq!(r, Ok(()));
    assert_eq!(calls, 0);

    // A megabyte of literals with indexing, each 100 octets: stopped at the
    // list cap, with one allocation per entry kept plus the two buffers'
    // growth, and bytes within the cap and the table.
    let mut d = Decoder::new(l);
    let mut one = vec![0x41, 100];
    one.extend_from_slice(&[b'z'; 100]);
    let flood: Vec<u8> = one.iter().copied().cycle().take(1 << 20).collect();
    let mut seen = 0usize;
    let (r, calls, bytes) = count(|| d.decode(&flood, |_| seen += 1));
    assert_eq!(r, Err(Error::HeaderListTooLarge));
    assert_eq!(seen, l.max_header_list / (10 + 100 + 32));
    assert!(calls <= seen + 8, "{calls} allocations for {seen} fields");
    assert!(
        bytes <= 2 * (l.max_header_list + l.max_table_size),
        "{bytes} bytes allocated"
    );

    // A Huffman string that expands: 12 KiB on the wire is 19 KiB decoded,
    // refused at max_string (16 KiB) with the buffer no bigger than twice that.
    let mut d = Decoder::new(l);
    let n = 12 * 1024usize;
    // Huffman flag and a 7-bit prefix full: 127 + the rest = n, in 7-bit groups.
    let mut rest = n - 127;
    let mut b = vec![0x41, 0xFF];
    while rest >= 128 {
        b.push((rest % 128) as u8 | 0x80);
        rest /= 128;
    }
    b.push(rest as u8);
    b.extend(std::iter::repeat_n(0u8, n));
    let (r, _, bytes) = count(|| d.decode(&b, |_| {}));
    assert_eq!(r, Err(Error::StringTooLong));
    assert!(
        bytes <= 4 * l.max_string,
        "{bytes} bytes for a refused string"
    );
}
