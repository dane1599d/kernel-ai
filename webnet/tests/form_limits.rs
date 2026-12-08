//! The caps of the form encoders hold before anything grows past them: a
//! counting allocator (per thread) watches the peak memory of LF-heavy,
//! quote-heavy and aliased inputs, which would take hundreds of times the cap if
//! anything were built before it was checked. Also the `text/plain` encoder, the
//! `boundary=` quoting, and what the boundary search covers.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use webnet::form::{
    Entry, Error, Limits, Multipart, Value, boundary_from_nonce, multipart,
    multipart_with_boundary, normalize_newlines, serialize, submit_text_plain, submit_urlencoded,
};

struct Counting;

thread_local! {
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
}

fn grow(n: usize) {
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
        shrink(l.size());
        grow(n);
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

/// The result of `f` and the most bytes it held live above where it started.
fn peak<R>(f: impl FnOnce() -> R) -> (R, usize) {
    let start = LIVE.get();
    PEAK.set(start);
    let r = f();
    (r, PEAK.get() - start)
}

fn lim(max_fields: usize, max_bytes: usize) -> Limits {
    Limits {
        max_fields,
        max_bytes,
    }
}

fn text<'a>(name: &'a str, v: &'a str) -> Entry<'a> {
    Entry {
        name,
        value: Value::Text(v),
    }
}

fn file<'a>(name: &'a str, filename: &'a str, ty: &'a str, data: &'a [u8]) -> Entry<'a> {
    Entry {
        name,
        value: Value::File {
            filename,
            content_type: ty,
            data,
        },
    }
}

/// A small multiple of the cap, and room for the vector's doubling.
fn within(peak: usize, cap: usize) -> bool {
    peak <= 4 * cap + 4096
}

#[test]
fn urlencoded_never_builds_past_the_cap() {
    let cap = 16;
    let l = lim(1, cap);
    for unit in ["\n", "\r", "\r\n", "\"", "\u{e9}", "\u{1f4a9}", "%"] {
        let big = unit.repeat((64 << 20) / unit.len());
        let (r, p) = peak(|| submit_urlencoded(&[("a", &big)], &l));
        assert_eq!(r, Err(Error::TooLarge), "{unit:?}");
        assert!(within(p, cap), "{unit:?}: peak {p}");
        let (r, p) = peak(|| submit_urlencoded(&[(&big, "a")], &l));
        assert_eq!(r, Err(Error::TooLarge));
        assert!(within(p, cap), "{unit:?}: peak {p}");
        let (r, p) = peak(|| serialize(&[(&big, &big)], &l));
        assert_eq!(r, Err(Error::TooLarge));
        assert!(within(p, cap), "{unit:?}: peak {p}");
    }
    // Aliased slices: thousands of pairs on one big string. Too many pairs is
    // refused before any is looked at, and a cap that is too small before the
    // second.
    let big = "\n".repeat(1 << 20);
    let pairs: Vec<(&str, &str)> = (0..4097).map(|_| (&*big, &*big)).collect();
    let (r, p) = peak(|| submit_urlencoded(&pairs, &lim(4096, 1 << 30)));
    assert_eq!(r, Err(Error::TooManyFields));
    assert!(p < 4096, "peak {p}");
    let (r, p) = peak(|| submit_urlencoded(&pairs, &lim(8192, 1 << 20)));
    assert_eq!(r, Err(Error::TooLarge));
    assert!(within(p, 1 << 20), "peak {p}");
    // And one that fits is exact: an LF is %0D%0A in a name and a value.
    assert_eq!(
        submit_urlencoded(&[("a\n", "\r\nb\r")], &lim(1, 64)).unwrap(),
        "a%0D%0A=%0D%0Ab%0D%0A"
    );
    assert_eq!(
        submit_urlencoded(&[("a\n", "")], &lim(1, 7)),
        Err(Error::TooLarge)
    );
    assert!(submit_urlencoded(&[("a\n", "")], &lim(1, 8)).is_ok());
}

#[test]
fn the_folded_newlines_equal_normalize_then_serialize() {
    let mut seed = 0x1234_5678_9abc_def1u64;
    let mut next = move |m: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % m
    };
    for _ in 0..3000 {
        let mut text = |len: u64| -> String {
            (0..len)
                .map(|_| {
                    [
                        'a', ' ', '\r', '\n', '"', '\u{e9}', '%', '&', '=', '\u{2603}',
                    ][next(10) as usize]
                })
                .collect()
        };
        let mut items: Vec<(String, String)> = Vec::new();
        for _ in 0..4 {
            let (n, v) = (text(3), text(5));
            items.push((n, v));
        }
        items.truncate(3);
        let raw: Vec<(&str, &str)> = items.iter().map(|(a, b)| (&**a, &**b)).collect();
        let norm: Vec<(String, String)> = items
            .iter()
            .map(|(a, b)| (normalize_newlines(a), normalize_newlines(b)))
            .collect();
        let norm: Vec<(&str, &str)> = norm.iter().map(|(a, b)| (&**a, &**b)).collect();
        let l = lim(10, 1 << 16);
        assert_eq!(submit_urlencoded(&raw, &l), serialize(&norm, &l), "{raw:?}");
        // Every cap in range: the same answer, exactly at the edge.
        let full = serialize(&norm, &l).unwrap().len();
        let at = |n| lim(10, n);
        assert!(submit_urlencoded(&raw, &at(full)).is_ok());
        if full > 0 {
            assert_eq!(submit_urlencoded(&raw, &at(full - 1)), Err(Error::TooLarge));
        }
    }
}

#[test]
fn multipart_never_builds_past_the_cap() {
    let cap = 1000;
    let l = lim(4, cap);
    let nonce = [5u8; 16];
    for unit in ["\n", "\r", "\r\n", "\"", "a", "\u{1f4a9}"] {
        let big = unit.repeat((32 << 20) / unit.len());
        for (i, e) in [
            text(&big, "v"),
            text("n", &big),
            file(&big, "f", "a/b", b"x"),
            file("n", &big, "a/b", b"x"),
            file("n", "f", &big, b"x"),
            file("n", "f", "a/b", big.as_bytes()),
        ]
        .into_iter()
        .enumerate()
        {
            let (r, p) = peak(|| multipart(&[e], &nonce, &l));
            // A type over the cap is refused, whether it is valid or would be replaced.
            assert_eq!(
                r.as_ref().err(),
                Some(&Error::TooLarge),
                "{unit:?} case {i}"
            );
            assert!(within(p, cap), "{unit:?} case {i}: peak {p}");
        }
    }
    // Aliased: many entries on one big name, text and data.
    let big = "\n".repeat(1 << 20);
    let data = vec![7u8; 1 << 20];
    let entries: Vec<Entry<'_>> = (0..64)
        .map(|i| {
            if i % 2 == 0 {
                text(&big, &big)
            } else {
                file(&big, &big, &big, &data)
            }
        })
        .collect();
    let (r, p) = peak(|| multipart(&entries, &nonce, &lim(64, 1 << 20)));
    assert_eq!(r.err(), Some(Error::TooLarge));
    assert!(within(p, 1 << 20), "peak {p}");
    let (r, p) = peak(|| multipart(&entries, &nonce, &lim(63, 1 << 30)));
    assert_eq!(r.err(), Some(Error::TooManyFields));
    assert!(p < 4096, "peak {p}");
}

#[test]
fn text_plain_is_name_equals_value_and_crlf() {
    let l = lim(4, 64);
    assert_eq!(submit_text_plain(&[], &l).unwrap(), "");
    assert_eq!(
        submit_text_plain(&[("a", "b"), ("c d", "e&f=g\"")], &l).unwrap(),
        "a=b\r\nc d=e&f=g\"\r\n"
    );
    assert_eq!(
        submit_text_plain(&[("n\nm", "x\ry\r\nz\n\r")], &l).unwrap(),
        "n\r\nm=x\r\ny\r\nz\r\n\r\n\r\n"
    );
    assert_eq!(submit_text_plain(&[("", "")], &l).unwrap(), "=\r\n");
    // The caps, at the byte.
    let s = submit_text_plain(&[("a", "b\u{e9}")], &l).unwrap();
    assert_eq!(s.len(), 7);
    assert!(submit_text_plain(&[("a", "b\u{e9}")], &lim(1, 7)).is_ok());
    assert_eq!(
        submit_text_plain(&[("a", "b\u{e9}")], &lim(1, 6)),
        Err(Error::TooLarge)
    );
    assert_eq!(
        submit_text_plain(&[("a", "b"); 5], &lim(4, 1000)),
        Err(Error::TooManyFields)
    );
    let big = "\n".repeat(64 << 20);
    let (r, p) = peak(|| submit_text_plain(&[("a", &big)], &lim(1, 16)));
    assert_eq!(r, Err(Error::TooLarge));
    assert!(within(p, 16), "peak {p}");
}

#[test]
fn a_boundary_that_is_not_a_token_is_quoted() {
    let ct = |b: &str| {
        multipart_with_boundary(&[], b, &lim(1, 1000))
            .unwrap()
            .content_type()
    };
    assert_eq!(ct("abc"), "multipart/form-data; boundary=abc");
    assert_eq!(ct("A-b_c.d+e"), "multipart/form-data; boundary=A-b_c.d+e");
    for b in ["a b", "a(b", "a)b", "a,b", "a/b", "a:b", "a=b", "a?b"] {
        assert_eq!(
            ct(b),
            format!("multipart/form-data; boundary=\"{b}\""),
            "{b}"
        );
    }
    let m: Multipart = multipart(&[], &[1; 16], &lim(1, 1000)).unwrap();
    assert_eq!(
        m.content_type(),
        format!(
            "multipart/form-data; boundary={}",
            boundary_from_nonce(&[1; 16])
        )
    );
}

#[test]
fn only_the_callers_bytes_are_searched_for_the_boundary() {
    let l = lim(4, 1 << 16);
    // "a" is in "form-data", "Content-Disposition" and "name": ours, not searched.
    for b in [
        "a",
        "form-data",
        "name",
        "Content",
        "-",
        "e",
        "--",
        "disposition",
    ] {
        let m = multipart_with_boundary(&[text("x", "y")], b, &l);
        assert!(m.is_ok(), "{b}: {m:?}");
    }
    let m = multipart_with_boundary(&[file("x", "y", "z/w", b"")], "z", &l);
    assert_eq!(
        m.err(),
        Some(Error::BoundaryInBody),
        "the type is the caller's"
    );
    // In any caller byte it is refused: name, text, file name, type, data.
    for e in [
        text("xQx", "y"),
        text("x", "yQy"),
        file("x", "yQy", "a/b", b""),
        file("x", "y", "aQb/c", b""),
        file("x", "y", "a/b", b"..Q.."),
    ] {
        assert_eq!(
            multipart_with_boundary(&[e], "Q", &l).err(),
            Some(Error::BoundaryInBody),
            "{e:?}"
        );
    }
    // A boundary that a name would hold only once escaped is not found in it:
    // it has no `"`, so the escape cannot make or break one.
    assert!(multipart_with_boundary(&[text("a\"b", "")], "ab", &l).is_ok());
    assert!(multipart_with_boundary(&[text("a\nb", "")], "ab", &l).is_ok());
}

#[test]
fn an_invalid_type_is_written_as_the_stream_type() {
    // A short type with a control byte is replaced by the 24-byte stream type, so
    // what is counted against the body is that.
    let junk = "\n".repeat(200);
    let m = multipart_with_boundary(&[file("f", "f", &junk, b"")], "XB", &lim(1, 300)).unwrap();
    let s = String::from_utf8(m.body).unwrap();
    assert!(s.contains("Content-Type: application/octet-stream\r\n"));
    // A type longer than the cap is refused whatever it is: the look at it is
    // charged to the cap (see the aliased case below).
    let big = "\n".repeat(1 << 20);
    let r = multipart_with_boundary(&[file("f", "f", &big, b"")], "XB", &lim(1, 300));
    assert_eq!(r.err(), Some(Error::TooLarge));
    // And the sums on aliased filename and data cannot overflow.
    let big = "x".repeat(1 << 20);
    let r = multipart_with_boundary(&[file("f", &big, &big, big.as_bytes())], "XB", &lim(1, 300));
    assert_eq!(r.err(), Some(Error::TooLarge));
}

#[test]
fn the_old_peaks_are_caught_at_a_cap_a_name_can_fill() {
    // Each case is under the cap by its raw length, so nothing refuses it
    // before the encoder writes. Before r355 each was built whole first: a name of
    // C - 10 LFs was normalized (2x: C*2), then escaped (a lone CR LF is 6
    // bytes: 3C/1.. about 9 MB at C = 1 MiB), a name of C - 64 quotes escaped to
    // 3 bytes each (about 4.5 MB), and urlencoded normalized to owned strings
    // before it counted. Each of those peaks passes the bounds below on the old
    // code; the piece-by-piece writer stays within about 1.5 C.
    let c = 1usize << 20;
    let nonce = [9u8; 16];
    let lf = "\n".repeat(c - 10);
    let quotes = "\"".repeat(c - 64);
    let l = lim(2, c);
    // Old: 9.04 MB. Bound 4C + 4096.
    let (r, p) = peak(|| multipart(&[text(&lf, "v")], &nonce, &l));
    assert_eq!(r.err(), Some(Error::TooLarge));
    assert!(p <= 4 * c + 4096, "LF name: peak {p}");
    // Old: 4.52 MB. Bound 4C + 4096 as well.
    let (r, p) = peak(|| multipart(&[text(&quotes, "v")], &nonce, &l));
    assert_eq!(r.err(), Some(Error::TooLarge));
    assert!(p <= 4 * c + 4096, "quote name: peak {p}");
    // A quote-heavy file name (escaped once, 3 bytes each): old peak about 3C
    // for the head plus the copy; bound 3C + 4096 is the one it fails.
    let (r, p) = peak(|| multipart(&[file("n", &quotes, "a/b", b"x")], &nonce, &l));
    assert_eq!(r.err(), Some(Error::TooLarge));
    assert!(p <= 3 * c + 4096, "quote file name: peak {p}");
    // The same three with a cap that is not a power of two (no doubling lands on it).
    let odd = lim(2, 1_000_003);
    for e in [
        text(&lf, "v"),
        text(&quotes, "v"),
        file("n", &quotes, "a/b", b"x"),
    ] {
        let (r, p) = peak(|| multipart(&[e], &nonce, &odd));
        assert_eq!(r.err(), Some(Error::TooLarge));
        assert!(p <= 3 * 1_000_003 + 4096, "odd cap: peak {p}");
    }
    // Urlencoded: a value of C - 8 LFs is 6C of output; the old code owned a 2x
    // normalized copy first. Bound near 2C, and with a cap that is not a power of two.
    let lfs = "\n".repeat(c - 8);
    let (r, p) = peak(|| submit_urlencoded(&[("a", &lfs)], &lim(1, c)));
    assert_eq!(r, Err(Error::TooLarge));
    assert!(p <= 2 * c + 4096, "urlencoded: peak {p}");
    let (r, p) = peak(|| submit_urlencoded(&[("a", &lfs)], &lim(1, 1_000_003)));
    assert_eq!(r, Err(Error::TooLarge));
    assert!(p <= 2 * 1_000_003 + 4096, "urlencoded odd cap: peak {p}");
    // Text/plain: normalized as it is written.
    let (r, p) = peak(|| submit_text_plain(&[("a", &lfs)], &lim(1, c)));
    assert_eq!(r, Err(Error::TooLarge));
    assert!(p <= 2 * c + 4096, "text/plain: peak {p}");
}

#[test]
fn a_replaced_type_is_not_searched_and_its_look_is_charged() {
    let l = lim(4, 1 << 16);
    // The stream type that replaces an empty or invalid one is ours: a boundary
    // that is a piece of "application/octet-stream" is not found in it.
    for b in ["a", "oct", "stream", "application/octet-stream", "/", "-"] {
        let m = multipart_with_boundary(&[file("n", "f", "", b"")], b, &l);
        assert!(m.is_ok(), "{b}: {m:?}");
        let m = multipart_with_boundary(&[file("n", "f", "x\ny", b"")], b, &l);
        assert!(m.is_ok(), "{b}: {m:?}");
    }
    // A type the caller gave and that is written is searched.
    let m = multipart_with_boundary(&[file("n", "f", "a/b", b"")], "a", &l);
    assert_eq!(m.err(), Some(Error::BoundaryInBody));
    // Aliased invalid types: the scan of each is charged, so a thousand of 1 MiB
    // each ends on the cap after a few, not after scanning all of them.
    let junk = format!("a{}", "\n".repeat((1 << 20) - 1));
    let entries: Vec<Entry<'_>> = (0..1000).map(|_| file("n", "f", &junk, b"")).collect();
    let (r, p) = peak(|| multipart(&entries, &[1; 16], &lim(1000, 1 << 20)));
    assert_eq!(r.err(), Some(Error::TooLarge));
    assert!(p <= 3 * (1 << 20) + 4096, "peak {p}");
    // One invalid type that is under the cap still costs only what it is charged
    // (its length) and is replaced.
    let m = multipart_with_boundary(
        &[file("n", "f", &junk[..4000], b"")],
        "XB",
        &lim(4, 1 << 16),
    );
    assert!(m.is_ok());
    // A type over the cap is refused, valid or not.
    let m = multipart_with_boundary(&[file("n", "f", &junk, b"")], "XB", &lim(4, 1 << 16));
    assert_eq!(m.err(), Some(Error::TooLarge));
}
