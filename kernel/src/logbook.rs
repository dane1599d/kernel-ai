//! The log book: the latest lines printed with `quiet!`, which go to serial but not
//! the screen (a program's audit trail, the scheduler's notes). The terminal's
//! `:log` shows them. Lines live in fixed slots ([`termcore::logbook::Book`]), so
//! recording one allocates nothing and can run under the serial line lock. A
//! process can mask its own lines ([`call::WRITE_LOG_MASK`]; agents M2).
//!
//! [`call::WRITE_LOG_MASK`]: kabi::logbook::WRITE_LOG_MASK

use crate::log;
use core::fmt;
use spin::Mutex;
use termcore::logbook::{Book, KERNEL, Keep, LINE_BYTES, LINES};

static BOOK: Mutex<Book> = Mutex::new(Book::new());

/// Keeps the kernel's line `args`. `serial::_print_quiet` calls it under the
/// line lock; a book busy on this CPU (a fault while recording) skips the line.
pub fn record(args: fmt::Arguments) {
    let _ = record_from(KERNEL, false, args);
}

/// Keeps process `writer`'s line `args` (`piece` when it goes on that
/// process's line before it); what it shows instead when a mask hid it.
pub fn record_from(
    writer: u64,
    piece: bool,
    args: fmt::Arguments,
) -> Option<([u8; LINE_BYTES], usize)> {
    let mut book = BOOK.try_lock()?;
    if !book.record(writer, piece, args) {
        return None;
    }
    let mut shown = [0u8; LINE_BYTES];
    let index = book.count() - 1;
    let line = book.line(index).unwrap_or("");
    shown[..line.len()].copy_from_slice(line.as_bytes());
    Some((shown, line.len()))
}

/// Process `writer`'s lines that start with `prefix` show it alone: those
/// kept, and with [`Keep::ToCome`] those to come. Under the serial line lock
/// only ([`crate::serial::mask_quiet`]), as every use of the book is.
/// A writer not `alive` gives its masks' places up.
pub fn mask(
    writer: u64,
    prefix: &str,
    keep: Keep,
    alive: impl Fn(u64) -> bool,
) -> Result<(), termcore::logbook::Refused> {
    BOOK.lock().mask(writer, prefix, keep, alive)
}

/// The book, under the serial line lock, as every record and mask takes it:
/// so it is never held by a thread that can be switched out while another,
/// with interrupts off, waits for it.
fn with_book<R>(f: impl FnOnce(&Book) -> R) -> R {
    crate::serial::with_line(|| f(&BOOK.lock()))
}

/// Lines recorded so far (a boot case's check that its lines are still kept).
pub fn count() -> usize {
    with_book(Book::count)
}

const _: () = assert!(termcore::logbook::WRITERS >= crate::process::MAX_PROCESSES);

/// Whether any kept line holds `word` (a boot case's check).
pub fn holds(word: &str) -> bool {
    with_book(|book| book.holds(word))
}

/// Prints the latest `n` lines, oldest first. Each is copied out before it is
/// printed, so printing never holds the book; a hidden piece prints nothing.
pub fn show(n: usize) {
    let (first, end) = with_book(|book| {
        let shown = n.min(book.count()).min(LINES);
        (book.count() - shown, book.count())
    });
    if first == end {
        log!("log: nothing yet");
        return;
    }
    for index in first..end {
        let mut line = [0u8; LINE_BYTES];
        // A line overwritten since is skipped: its slot holds a newer one.
        let len = with_book(|book| {
            let text = book.line(index).unwrap_or("");
            line[..text.len()].copy_from_slice(text.as_bytes());
            text.len()
        });
        if len > 0 {
            log!("{}", core::str::from_utf8(&line[..len]).unwrap_or(""));
        }
    }
}
