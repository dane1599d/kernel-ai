//! The memory a packet can make the parser allocate is bounded by the packet.

use kaidnssd::Limits;
use kaidnssd::msg::Message;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;

static BYTES: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes straight to the system allocator.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        BYTES.fetch_add(l.size(), Ordering::Relaxed);
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        BYTES.fetch_add(n.saturating_sub(l.size()), Ordering::Relaxed);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// A packet of `count` questions, each a pointer to the first, which is a name
/// of 127 one-byte labels (255 bytes on the wire).
fn pointer_questions(count: usize) -> Vec<u8> {
    let mut p = vec![
        0,
        0,
        0,
        0,
        (count >> 8) as u8,
        count as u8,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    for _ in 0..127 {
        p.extend_from_slice(&[1, b'x']);
    }
    p.extend_from_slice(&[0, 0, 1, 0, 1]);
    for _ in 1..count {
        p.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
    }
    p
}

#[test]
fn a_packet_of_pointer_questions_allocates_in_proportion_to_its_bytes() {
    let p = pointer_questions(1023);
    let before = BYTES.load(Ordering::Relaxed);
    let m = Message::parse(&p, &Limits::default()).unwrap();
    let used = BYTES.load(Ordering::Relaxed) - before;
    assert_eq!(m.questions.len(), 1023);
    // Each question is a name of at most 254 bytes in one buffer and its fields:
    // under 50 bytes allocated for each byte of the packet, from 6 bytes a question.
    assert!(
        used <= 64 * p.len(),
        "{used} bytes allocated for {} bytes",
        p.len()
    );
}
