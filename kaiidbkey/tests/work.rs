//! Work and memory, counted per thread (the harness runs tests on threads of
//! its own, so this file's tests may run in parallel): comparing allocates
//! nothing, encoding allocates once at the exact size, decoding once per
//! string or binary and a growing vector per array, and every refusal at a
//! cap is made before anything is allocated.

mod common;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::mem::size_of;

use common::*;
use kaiidbkey::{DecodeError, Heap, Key, KeyError, Limits, Path, Value, convert};

struct Counting;

thread_local! {
    static CALLS: Cell<usize> = const { Cell::new(0) };
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
    let _ = CALLS.try_with(|c| c.set(c.get() + 1));
    let _ = LIVE.try_with(|l| {
        l.set(l.get() + n);
        let _ = PEAK.try_with(|p| p.set(p.get().max(l.get())));
    });
}

fn shrink(n: usize) {
    let _ = LIVE.try_with(|l| l.set(l.get().saturating_sub(n)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        grow(l.size());
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        shrink(l.size());
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        // Grow first (old and new both live while it moves), then drop the old.
        grow(n);
        shrink(l.size());
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// (result, calls made, peak live bytes above the start) on this thread.
fn count<R>(f: impl FnOnce() -> R) -> (R, usize, usize) {
    let (c, live) = (CALLS.get(), LIVE.get());
    PEAK.set(live);
    let r = f();
    (r, CALLS.get() - c, PEAK.get() - live)
}

fn big() -> Key {
    a((0..100_000)
        .map(|i| a(vec![n(f64::from(i)), t("x")]))
        .collect())
}

#[test]
fn comparing_allocates_nothing() {
    let (x, mut y) = (big(), big());
    let (o, calls, _) = count(|| x.cmp(&y));
    assert_eq!((o, calls), (std::cmp::Ordering::Equal, 0));
    y = a(vec![y, n(1.0)]);
    let (_, calls, _) = count(|| (x < y, x == y, y > x));
    assert_eq!(calls, 0);
}

#[test]
fn encoding_allocates_once_at_the_exact_size() {
    let mut r = Rng(0x1DB_0006);
    let mut keys: Vec<Key> = (0..2000).map(|_| random_key(&mut r, 0)).collect();
    keys.push(big());
    for k in &keys {
        let (e, calls, peak) = count(|| k.encode());
        assert_eq!((calls, peak), (1, e.len()), "{k:?}");
        assert_eq!(e.capacity(), e.len());
    }
}

#[test]
fn decoding_allocates_once_per_string_and_a_growing_vector_per_array() {
    // 10^5 numbers: one vector that doubles.
    let k = a((0..100_000).map(|i| n(f64::from(i))).collect());
    let e = k.encode();
    let (back, calls, peak) = count(|| dec(&e).unwrap());
    assert_eq!(back, k);
    assert!(calls <= 24, "{calls}");
    assert!(peak <= 3 * 100_000 * size_of::<Key>(), "{peak}");
    // 10^5 strings: one allocation each, sized exactly.
    let k = a((0..100_000u32)
        .map(|i| s(&[i as u16, 0xD800, 0x7F]))
        .collect());
    let e = k.encode();
    let (back, calls, peak) = count(|| dec(&e).unwrap());
    assert_eq!(back, k);
    assert!(calls <= 100_000 + 24, "{calls}");
    assert!(
        peak <= 3 * 100_000 * size_of::<Key>() + 100_000 * 6,
        "{peak}"
    );
    // Empty strings, binaries and arrays allocate nothing of their own.
    let k = a((0..1000)
        .map(|i| [t(""), b(&[]), a(vec![])][i % 3].clone())
        .collect());
    let e = k.encode();
    let (_, calls, _) = count(|| dec(&e).unwrap());
    assert!(calls <= 12, "{calls}");
}

#[test]
fn refusals_at_a_cap_allocate_nothing() {
    // Input past the cap, nesting past the depth cap, a bad unit late in a
    // long string (it is checked before the string is copied).
    let input = vec![0x30u8; (1 << 20) + 1];
    let (r, calls, _) = count(|| dec(&input));
    assert_eq!((r, calls), (Err(DecodeError::TooLarge), 0));
    let nested = vec![0x50u8; 1_000_000];
    let (r, calls, _) = count(|| dec(&nested));
    assert_eq!((r, calls), (Err(DecodeError::TooDeep), 0));
    let mut long = vec![0x30];
    long.extend(std::iter::repeat_n(0x41, 500_000));
    long.extend([0xC1, 0x00]);
    let (r, calls, _) = count(|| dec(&long));
    assert_eq!((r, calls), (Err(DecodeError::BadUnit), 0));

    // A claimed length of 2^53, a 1 MB string past a small cap.
    struct Claims;
    impl Heap for Claims {
        type Ref = u8;
        type Error = ();
        fn length(&self, _: u8) -> Result<u64, ()> {
            Ok((1 << 53) - 1)
        }
        fn element(&self, _: u8, _: u64) -> Result<Option<Value<'_, u8>>, ()> {
            Ok(Some(Value::Number(0.0)))
        }
    }
    let (r, calls, _) = count(|| convert(&Claims, Value::Array(0), &Limits::default()));
    assert!(r.is_err());
    assert_eq!(calls, 0);
    let text = vec![0x61u16; 1 << 20];
    let small = Limits {
        max_encoded: 1024,
        ..Limits::default()
    };
    let (r, calls, _) = count(|| convert(&Claims, Value::String(&text), &small));
    assert_eq!(r, Err(kaiidbkey::ConvertError::Invalid(KeyError::TooLarge)));
    assert_eq!(calls, 0);

    // A key path that is refused copies nothing; one that is valid, once.
    let (r, calls, _) = count(|| Path::parse("a.b.c.d..e"));
    assert!(r.is_err());
    assert_eq!(calls, 0);
    let (r, calls, _) = count(|| Path::parse("a.b.c.d.e"));
    assert!(r.is_ok());
    assert_eq!(calls, 1);
}

#[test]
fn converting_allocates_the_key_and_one_id_per_array() {
    let mut h = TestHeap::default();
    h.add((0..100_000).map(|i| El::Num(f64::from(i))).collect());
    let (k, calls, peak) = count(|| convert(&h, Value::Array(0), &Limits::default()).unwrap());
    assert_eq!(k.encoded_len(), 2 + 9 * 100_000);
    // The vector's doublings and the one node of the id set.
    assert!(calls <= 26, "{calls}");
    assert!(peak <= 3 * 100_000 * size_of::<Key>() + 1024, "{peak}");
}
