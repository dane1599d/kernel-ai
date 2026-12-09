//! The work a read does stays in proportion to the file: allocations are
//! counted per thread (`thread_local`), so tests running at once do not
//! count each other's.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use kaimbox::{Format, Limits, Reader};

struct Counting;

thread_local! {
    static ALLOCS: Cell<usize> = const { Cell::new(0) };
    /// Bytes held now, and the most held since the last reset.
    static LIVE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
    /// Bytes a realloc had to carry over: the old block's size.
    static MOVED: Cell<usize> = const { Cell::new(0) };
}

fn grow(by: usize) {
    let _ = LIVE.try_with(|live| {
        live.set(live.get() + by);
        let _ = PEAK.try_with(|peak| peak.set(peak.get().max(live.get())));
    });
}

fn shrink(by: usize) {
    let _ = LIVE.try_with(|live| live.set(live.get().saturating_sub(by)));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        grow(layout.size());
        // SAFETY: the caller's layout is passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        shrink(layout.size());
        // SAFETY: `ptr` came from `System.alloc` with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let _ = ALLOCS.try_with(|n| n.set(n.get() + 1));
        let _ = MOVED.try_with(|n| n.set(n.get() + layout.size().min(new_size)));
        shrink(layout.size());
        grow(new_size);
        // SAFETY: as for `alloc` and `dealloc`.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// Allocations made while `f` runs on this thread, and the most bytes held
/// at once beyond those held before.
fn counted(f: impl FnOnce()) -> (usize, usize) {
    let before = LIVE.with(Cell::get);
    PEAK.with(|peak| peak.set(before));
    let allocs = ALLOCS.with(Cell::get);
    f();
    (
        ALLOCS.with(Cell::get) - allocs,
        PEAK.with(Cell::get) - before,
    )
}

const ENV: &str = "From a@b.example Fri Jul  8 12:08:34 2011";

/// About 4 MiB of each shape, read in 64 KiB chunks with each message taken
/// as it comes: allocations stay a few per message, and the memory held at
/// once stays under five times the message cap, not the file's size, even
/// when a lying `Content-Length` holds pieces back.
#[test]
fn reading_costs_in_proportion_to_messages_not_the_file() {
    let shapes = [
        (
            "small messages",
            format!("{ENV}\nSubject: s\n\nhi\n\n").repeat(70_000),
        ),
        (
            "long bodies",
            format!("{ENV}\nSubject: l\n\n{}\n\n", "line of text\n".repeat(5000)).repeat(64),
        ),
        (
            "quoted lines",
            format!("{ENV}\n\n{}\n", ">From x\n>>From y\n".repeat(10_000)).repeat(25),
        ),
        ("held by length", {
            let body = format!("a\n\n{ENV}\nb\n");
            format!("{ENV}\nContent-Length: {}\n\n{body}\n", body.len()).repeat(60_000)
        }),
        (
            "lying length",
            format!("{ENV}\nContent-Length: 99999999\n\nx\n\n").repeat(60_000),
        ),
        (
            "long lines",
            format!("{ENV}\n\n{}\n\n", "y".repeat((1 << 20) - 10)).repeat(4),
        ),
    ];
    // A 2 MiB message cap, so what the cap bounds shows.
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    for (shape, file) in shapes {
        let mut messages = 0;
        let (allocs, peak) = counted(|| {
            let mut reader = Reader::new(Format::Mboxcl, limits.clone());
            for chunk in file.as_bytes().chunks(64 << 10) {
                reader.push(chunk).unwrap();
                while reader.take_message().is_some() {
                    messages += 1;
                }
            }
            reader.finish().unwrap();
            while reader.take_message().is_some() {
                messages += 1;
            }
        });
        eprintln!(
            "{shape}: {messages} messages, {allocs} allocations, {peak} bytes held at most, {} read",
            file.len()
        );
        // A growing message doubles its buffer, so long ones cost a few more,
        // and the pieces a length joins are copied into the hold and out.
        assert!(allocs <= 16 * messages + file.len() / 4096, "{shape}");
        // The hold's bound (split/hold.rs): its buffer about twice the cap,
        // and its records at most about 2.5 times it.
        assert!(peak < 5 * limits.max_message, "{shape}");
    }
}

/// Reads `file` in 64 KiB chunks, taking each message as it comes: the
/// messages, and the most bytes held at once.
fn peak_of(file: &str, format: Format, limits: &Limits) -> (usize, usize) {
    let mut messages = 0;
    let (_, peak) = counted(|| {
        let mut reader = Reader::new(format, limits.clone());
        for chunk in file.as_bytes().chunks(64 << 10) {
            let _ = reader.push(chunk);
            while reader.take_message().is_some() {
                messages += 1;
            }
        }
        let _ = reader.finish();
        while reader.take_message().is_some() {
            messages += 1;
        }
    });
    (messages, peak)
}

/// Tiny pieces held under a length (rc239 MEDIUM 1): what is held stays
/// within the bound split/hold.rs states (under 5.43 times the cap: the
/// held text with its undrained front, a joined copy, and a record per piece;
/// 5.43 times with the front), at a round cap and an
/// unlucky one.
#[test]
fn tiny_held_pieces_stay_within_the_stated_bound() {
    const TINY: &str = "From  Jan 1 1:00 2011\n\n";
    for cap in [2 << 20, 3_015_000] {
        let limits = Limits {
            max_message: cap,
            ..Limits::default()
        };
        let honest = TINY.repeat(cap / 30);
        let shapes = [
            (
                "honest length over tiny pieces",
                format!(
                    "{ENV}\nContent-Length: {}\n\n{honest}\n{ENV}\n\nx\n",
                    honest.len()
                ),
            ),
            (
                "lying length over tiny pieces",
                format!("{ENV}\nContent-Length: 999999999\n\nx\n\n") + &TINY.repeat(182_361),
            ),
        ];
        for (shape, file) in shapes {
            let (messages, peak) = peak_of(&file, Format::Mboxcl, &limits);
            eprintln!(
                "{shape} at {cap}: {messages} messages, {peak} bytes held at most ({:.2}x)",
                peak as f64 / cap as f64
            );
            assert!(peak * 100 < 543 * cap, "{shape} at {cap}: {peak}");
        }
    }
}

/// After a large held message, the hold gives its room back (rc233
/// MEDIUM 1): small held pages after it hold little.
#[test]
fn a_large_held_message_gives_its_room_back() {
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    let big_body = format!(
        "{}\n{ENV}\nmore\n",
        format!("{}\n", "x".repeat(999)).repeat(1500)
    );
    let big = format!("{ENV}\nContent-Length: {}\n\n{big_body}\n", big_body.len());
    let small_body = format!("a\n\n{ENV}\nb\n");
    let small = format!(
        "{ENV}\nContent-Length: {}\n\n{small_body}\n",
        small_body.len()
    )
    .repeat(20_000);
    // What the reader holds, from before it was made.
    let base = LIVE.with(Cell::get);
    let mut reader = Reader::new(Format::Mboxcl2, limits);
    // The large message settles once the next one starts.
    reader.push(big.as_bytes()).unwrap();
    reader.push(small_body_first(&small).as_bytes()).unwrap();
    while reader.take_message().is_some() {}
    let mut most = 0;
    for chunk in small.as_bytes().chunks(64 << 10) {
        reader.push(chunk).unwrap();
        while reader.take_message().is_some() {}
        most = most.max(LIVE.with(Cell::get) - base);
    }
    eprintln!("after a large message: {most} bytes held at most");
    assert!(most < 1 << 20, "{most}");
}

/// The first message of `messages`, which ends the one before it.
fn small_body_first(messages: &str) -> String {
    let second = messages[1..].find(ENV).map_or(messages.len(), |at| at + 1);
    messages[..second].to_string()
}

/// The memory bound by its terms (split/hold.rs): records about 2.43 times
/// the cap, the buffer up to twice the cap and a piece (the undrained front
/// is in it), a joined copy up to the cap, the message being read up to
/// twice it, the messages settled in one push up to twice the cap and the
/// chunk, and the line twice `max_line`. The worst shapes stay under it.
#[test]
fn the_worst_shape_stays_within_the_bound_by_its_terms() {
    let cap = 2 << 20;
    let limits = Limits {
        max_message: cap,
        ..Limits::default()
    };
    let full = format!("{}\n", "x".repeat(998)).repeat(cap / 999);
    let big = format!(
        "From {} Fri Jul  8 12:08:34 2011",
        "a".repeat(limits.max_line - 60)
    );
    let lying = format!("{ENV}\nContent-Length: 999999999\n\nx\n\n")
        + &"From  Jan 1 1:00 2011\n\n".repeat(91_179);
    let files = [
        lying.clone() + &format!("{ENV}\n\n{full}\n{ENV}\n\nend\n"),
        // The review's other shape: a line-sized CRLF envelope on the big message.
        (lying + &format!("{big}\r\n\r\n{full}\r\n{ENV}\r\n\r\nend\r\n")),
    ];
    let piece = cap + limits.max_line;
    let chunk = 64 << 10;
    let bound = (243 * cap) / 100
        + (2 * cap + piece)
        + cap
        + 2 * cap
        + 2 * (cap + chunk)
        + 2 * limits.max_line;
    for file in &files {
        let (messages, peak) = peak_of(file, Format::Mboxcl, &limits);
        eprintln!(
            "worst shape: {messages} messages, {peak} bytes held at most ({:.2}x)",
            peak as f64 / cap as f64
        );
        assert!(peak < bound, "{peak} over {bound}");
    }
}

/// Growth is geometric: on a lying length over many tiny pieces, the bytes
/// reallocs carry over stay a small multiple of the file, read whole or in
/// large chunks (rc241 HIGH 2).
#[test]
fn growth_moves_little() {
    let lying = format!("{ENV}\nContent-Length: 999999999\n\nx\n\n");
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    // Tiny pieces after a lying length; and (rc243 HIGH) many lying lengths
    // each followed by a piece, which keeps an undrained front in the buffer
    // so that its length passes the held text.
    let files = [
        lying.clone() + &"From  Jan 1 1:00 2011\n\n".repeat(400_000),
        format!("{ENV}\nContent-Length: 99999999\n\nx\n\n").repeat(60_000),
    ];
    for file in &files {
        for chunk in [file.len(), 1 << 20, 64 << 10] {
            let moved = MOVED.with(Cell::get);
            let mut reader = Reader::new(Format::Mboxcl, limits.clone());
            for piece in file.as_bytes().chunks(chunk) {
                reader.push(piece).unwrap();
                while reader.take_message().is_some() {}
            }
            reader.finish().unwrap();
            while reader.take_message().is_some() {}
            let moved = MOVED.with(Cell::get) - moved;
            eprintln!(
                "chunks of {chunk}: {moved} bytes moved by reallocs for {}",
                file.len()
            );
            assert!(moved < 8 * file.len(), "{moved} for {}", file.len());
        }
    }
}

/// After a length is let go over many pieces, the hold gives its records
/// back: small pages after it hold little (rc241 LOW 6).
#[test]
fn a_released_hold_gives_its_records_back() {
    let limits = Limits {
        max_message: 2 << 20,
        ..Limits::default()
    };
    let lying = format!("{ENV}\nContent-Length: 999999999\n\nx\n\n")
        + &"From  Jan 1 1:00 2011\n\n".repeat(91_000);
    let body = format!("a\n\n{ENV}\nb\n");
    let small = format!("{ENV}\nContent-Length: {}\n\n{body}\n", body.len()).repeat(5_000);
    let base = LIVE.with(Cell::get);
    let mut reader = Reader::new(Format::Mboxcl, limits);
    for chunk in lying.as_bytes().chunks(64 << 10) {
        reader.push(chunk).unwrap();
        while reader.take_message().is_some() {}
    }
    let mut most = 0;
    for chunk in small.as_bytes().chunks(64 << 10) {
        reader.push(chunk).unwrap();
        while reader.take_message().is_some() {}
        most = most.max(LIVE.with(Cell::get) - base);
    }
    eprintln!("after a release: {most} bytes held at most");
    assert!(most < 1 << 20, "{most}");
}

/// `read` does not keep a second copy of what it settles (rc243 LOW 4): the
/// memory held while it runs is the messages it returns, not twice them.
#[test]
fn read_holds_the_messages_once() {
    let body = "y".repeat(2000);
    let file = format!("{ENV}\nSubject: s\n\n{body}\n\n").repeat(5_000);
    let mut out = Vec::new();
    let (_, peak) = counted(|| {
        out = kaimbox::read(file.as_bytes(), Format::Mboxo, Limits::default()).unwrap();
    });
    assert_eq!(out.len(), 5_000);
    eprintln!("read: {peak} bytes held for a file of {}", file.len());
    // The messages (about the file), a little for the pieces, and the
    // growth of the vector of them: well under two copies.
    assert!(peak * 10 < 14 * file.len(), "{peak}");
}
