//! The log book's lines, without a lock or a CPU: the latest lines printed
//! with `quiet!`, each in a fixed slot, so recording one allocates nothing.
//! The kernel's `logbook` keeps one under its lock and `:log` shows it.
//!
//! A process can mask its own lines (agents M2, "forgetting really forgets"):
//! [`Book::mask`] takes a prefix, and every line that process wrote starting
//! with it shows the prefix and [`HIDDEN`] in place of the rest, the line's
//! later pieces hidden whole; the mask also holds for its lines yet to come.
//! The bytes a mask hides are zeroed. Only the writer's own lines match,
//! so a mask can hide nothing another process wrote, nor a kernel line.

use core::fmt::{self, Write};

/// Lines kept; a new one takes the oldest one's slot.
pub const LINES: usize = 64;
/// Bytes kept of each line; the rest is cut at a character boundary.
pub const LINE_BYTES: usize = 160;
/// Masks kept, each a writer's prefix; a new one takes the oldest one's place.
/// Room for two prefixes for each of [`LINES`] requests at once (a forget
/// masks every request the model saw a memory in), and the forget's own
/// request's two after them, which must hold for its lines still to come.
pub const MASKS: usize = 2 * LINES + 32;
/// Bytes of a mask's prefix, the writer's `[name] ` included.
pub const MASK_BYTES: usize = 64;
/// What a masked line shows after its prefix.
pub const HIDDEN: &str = "(a memory; not shown)";

/// The kernel's own lines: no mask matches them.
pub const KERNEL: u64 = 0;

/// A mask [`Book::mask`] refused: the kernel's, or a prefix empty or too long.
#[derive(Debug, PartialEq, Eq)]
pub struct Refused;

#[derive(Clone, Copy)]
struct Mask {
    writer: u64,
    prefix: [u8; MASK_BYTES],
    len: usize,
    /// The writer's last line matched: its next pieces are hidden too.
    open: bool,
}

const NO_MASK: Mask = Mask {
    writer: KERNEL,
    prefix: [0; MASK_BYTES],
    len: 0,
    open: false,
};

impl Mask {
    fn prefix(&self) -> &[u8] {
        &self.prefix[..self.len]
    }
}

pub struct Book {
    text: [[u8; LINE_BYTES]; LINES],
    len: [usize; LINES],
    /// Who wrote each slot: a pid, or [`KERNEL`].
    writer: [u64; LINES],
    /// Whether the slot goes on its writer's line before it.
    piece: [bool; LINES],
    /// Lines recorded so far; the newest is in slot `(count - 1) % LINES`.
    count: usize,
    masks: [Mask; MASKS],
    masks_made: usize,
}

impl Default for Book {
    fn default() -> Self {
        Self::new()
    }
}

impl Book {
    pub const fn new() -> Self {
        Self {
            text: [[0; LINE_BYTES]; LINES],
            len: [0; LINES],
            writer: [KERNEL; LINES],
            piece: [false; LINES],
            count: 0,
            masks: [NO_MASK; MASKS],
            masks_made: 0,
        }
    }

    /// Keeps the line `args` formats, by `writer`; `piece` when it goes on
    /// the writer's line before it. Whether a mask hid any of it.
    pub fn record(&mut self, writer: u64, piece: bool, args: fmt::Arguments) -> bool {
        let at = self.count % LINES;
        self.text[at] = [0; LINE_BYTES];
        let mut slot = Slot {
            buf: &mut self.text[at],
            len: 0,
            full: false,
        };
        let _ = slot.write_fmt(args);
        self.len[at] = slot.len;
        self.writer[at] = writer;
        self.piece[at] = piece;
        self.count += 1;
        if writer == KERNEL {
            return false;
        }
        let mut hide = None;
        for mask in self.masks.iter_mut().filter(|m| m.writer == writer) {
            if !piece {
                mask.open = self.text[at][..self.len[at]].starts_with(mask.prefix());
            }
            if mask.open {
                hide = Some(mask.len);
            }
        }
        if let Some(keep) = hide {
            self.hide(at, if piece { 0 } else { keep });
        }
        hide.is_some()
    }

    /// From now on, `writer`'s lines that start with `prefix` show it and
    /// [`HIDDEN`] alone, those it already wrote included. Refused when
    /// `prefix` is empty or longer than [`MASK_BYTES`], or for the kernel.
    pub fn mask(&mut self, writer: u64, prefix: &str) -> Result<(), Refused> {
        if writer == KERNEL || prefix.is_empty() || prefix.len() > MASK_BYTES {
            return Err(Refused);
        }
        let mut mask = NO_MASK;
        mask.writer = writer;
        mask.prefix[..prefix.len()].copy_from_slice(prefix.as_bytes());
        mask.len = prefix.len();
        let mut open = false;
        for index in self.count.saturating_sub(LINES)..self.count {
            let at = index % LINES;
            if self.writer[at] != writer {
                continue;
            }
            if !self.piece[at] {
                open = self.text[at][..self.len[at]].starts_with(mask.prefix());
            }
            if open {
                self.hide(at, if self.piece[at] { 0 } else { mask.len });
            }
        }
        mask.open = open;
        self.masks[self.masks_made % MASKS] = mask;
        self.masks_made += 1;
        Ok(())
    }

    /// Slot `at` keeps its first `keep` bytes, the prefix a mask matched, and
    /// [`HIDDEN`] after them; a later piece (`keep` 0) keeps nothing. The
    /// rest is zeroed.
    fn hide(&mut self, at: usize, keep: usize) {
        let mut shown = [0u8; LINE_BYTES];
        let mut len = 0;
        if keep > 0 {
            let space = !matches!(self.text[at][keep - 1], b' ');
            let parts: [&[u8]; 3] = [
                &self.text[at][..keep],
                if space { b" " } else { b"" },
                HIDDEN.as_bytes(),
            ];
            for part in parts {
                let end = (len + part.len()).min(LINE_BYTES);
                shown[len..end].copy_from_slice(&part[..end - len]);
                len = end;
            }
        }
        self.text[at] = shown;
        self.len[at] = len;
    }

    /// Lines recorded so far.
    pub fn count(&self) -> usize {
        self.count
    }

    /// Line `index` (counting from the boot's first) while it is still kept;
    /// a hidden piece is empty.
    pub fn line(&self, index: usize) -> Option<&str> {
        if index >= self.count || index + LINES < self.count {
            return None;
        }
        let at = index % LINES;
        core::str::from_utf8(&self.text[at][..self.len[at]]).ok()
    }

    /// Whether any kept line, or any byte of a slot, holds `word`.
    pub fn holds(&self, word: &str) -> bool {
        let word = word.as_bytes();
        !word.is_empty()
            && self
                .text
                .iter()
                .any(|slot| slot.windows(word.len()).any(|w| w == word))
    }
}

/// Fills one slot, without its newline, up to the last character that fits.
struct Slot<'a> {
    buf: &'a mut [u8; LINE_BYTES],
    len: usize,
    full: bool,
}

impl Write for Slot<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        for ch in s.chars().filter(|&ch| ch != '\n' && ch != '\r') {
            let mut utf8 = [0; 4];
            let bytes = ch.encode_utf8(&mut utf8).as_bytes();
            let end = self.len + bytes.len();
            if self.full || end > LINE_BYTES {
                self.full = true;
                break;
            }
            self.buf[self.len..end].copy_from_slice(bytes);
            self.len = end;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    const SHELL: u64 = 7;
    const OTHER: u64 = 9;

    fn lines(book: &Book) -> Vec<&str> {
        (0..book.count()).filter_map(|i| book.line(i)).collect()
    }

    /// A mask hides its writer's matching lines, the line's later pieces
    /// whole, and the bytes of both; nobody else's, nor other requests'.
    #[test]
    fn a_mask_hides_its_writers_matching_lines_and_their_pieces_and_nothing_else() {
        let mut book = Box::new(Book::new());
        book.record(
            SHELL,
            false,
            format_args!("[shell] script 3 requested: my bike is Zephyrine"),
        );
        book.record(SHELL, true, format_args!("and Zephyrine again"));
        book.record(
            OTHER,
            false,
            format_args!("[shell] script 3 requested: Zephyrine"),
        );
        book.record(
            KERNEL,
            false,
            format_args!("[shell] script 3 requested: Zephyrine"),
        );
        book.record(
            SHELL,
            false,
            format_args!("[shell] script 30 requested: Zephyrine too"),
        );
        book.record(
            SHELL,
            false,
            format_args!("[shell] request 3: memory_remember is run"),
        );
        assert!(book.mask(SHELL, "[shell] script 3 ").is_ok());
        assert!(book.mask(SHELL, "[shell] request 3:").is_ok());
        assert_eq!(
            lines(&book),
            [
                "[shell] script 3 (a memory; not shown)",
                "",
                "[shell] script 3 requested: Zephyrine",
                "[shell] script 3 requested: Zephyrine",
                "[shell] script 30 requested: Zephyrine too",
                "[shell] request 3: (a memory; not shown)",
            ]
        );
        // The hidden bytes are gone from the slots, not only cut off.
        assert!(!book.text[0].windows(9).any(|w| w == b"Zephyrine"));
        assert!(book.text[1].iter().all(|&b| b == 0));
    }

    /// A mask holds for its writer's lines yet to come, pieces included, and
    /// a line that does not match ends what it hides.
    #[test]
    fn a_mask_holds_for_lines_written_after_it() {
        let mut book = Box::new(Book::new());
        assert!(book.mask(SHELL, "[shell] script 4 ").is_ok());
        assert!(book.record(
            SHELL,
            false,
            format_args!("[shell] script 4 confirmed: Zephyrine")
        ));
        assert!(book.record(SHELL, true, format_args!("Zephyrine")));
        assert!(!book.record(SHELL, false, format_args!("[shell] script 5 ran")));
        assert!(!book.record(SHELL, true, format_args!("its tail")));
        assert!(!book.record(OTHER, false, format_args!("[shell] script 4 Zephyrine")));
        assert_eq!(
            lines(&book),
            [
                "[shell] script 4 (a memory; not shown)",
                "",
                "[shell] script 5 ran",
                "its tail",
                "[shell] script 4 Zephyrine",
            ]
        );
    }

    /// A forget's request masks its own lines to come, then every request
    /// the model saw a memory in: its own mask outlasts all of theirs.
    #[test]
    fn a_forgets_own_mask_outlasts_a_mask_for_every_line_the_book_keeps() {
        let mut book = Box::new(Book::new());
        assert!(book.mask(SHELL, "[shell] script 99 ").is_ok());
        for n in 0..LINES {
            assert!(
                book.mask(SHELL, &alloc::format!("[shell] script {n} "))
                    .is_ok()
            );
            assert!(
                book.mask(SHELL, &alloc::format!("[shell] request {n}:"))
                    .is_ok()
            );
        }
        assert!(book.record(
            SHELL,
            false,
            format_args!("[shell] script 99 forgot Zephyrine")
        ));
        assert!(!book.holds("Zephyrine"));
    }

    /// No mask for the kernel, an empty prefix or one past the limit.
    #[test]
    fn a_mask_is_refused_for_the_kernel_or_a_bad_prefix() {
        let mut book = Box::new(Book::new());
        book.record(KERNEL, false, format_args!("boot Zephyrine"));
        assert!(book.mask(KERNEL, "boot").is_err());
        assert!(book.mask(SHELL, "").is_err());
        let long = "x".repeat(MASK_BYTES + 1);
        assert!(book.mask(SHELL, &long).is_err());
        assert!(book.holds("Zephyrine"));
    }
}
