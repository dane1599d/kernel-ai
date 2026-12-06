//! The log book's lines, without a lock or a CPU: the latest lines printed
//! with `quiet!`, each in a fixed slot, so recording one allocates nothing.
//! The kernel's `logbook` keeps one under its lock and `:log` shows it.
//!
//! A process can mask its own lines (agents M2, "forgetting really forgets"):
//! [`Book::mask`] takes a prefix, and every line that process wrote starting
//! with it shows the prefix and [`HIDDEN`] in place of the rest, the line's
//! later pieces hidden whole. A mask kept ([`Keep::ToCome`]) also holds for
//! its lines yet to come. The bytes a mask hides are zeroed. Only the
//! writer's own lines match, so a mask can hide nothing another process
//! wrote, nor a kernel line.
//!
//! Each writer keeps at most [`QUOTA`] masks: a new one takes the place of
//! its own oldest, a free one, or a dead writer's, never a live writer's, and
//! the book has room for [`QUOTA`] of each of [`WRITERS`]. The same mask twice
//! is kept once.

use core::fmt::{self, Write};

/// Lines kept; a new one takes the oldest one's slot.
pub const LINES: usize = 64;
/// Bytes kept of each line; the rest is cut at a character boundary.
pub const LINE_BYTES: usize = 160;
/// Masks one writer keeps for its lines to come: the two prefixes of each
/// of two requests.
pub const QUOTA: usize = 4;
/// Writers the book keeps masks for at once: the kernel's processes.
pub const WRITERS: usize = 64;
/// Masks kept: [`QUOTA`] for each of [`WRITERS`].
pub const MASKS: usize = QUOTA * WRITERS;
/// Bytes of a mask's prefix, the writer's `[name] ` included.
pub const MASK_BYTES: usize = 64;
/// What a masked line shows after its prefix.
pub const HIDDEN: &str = "(a memory; not shown)";

/// The kernel's own lines: no mask matches them.
pub const KERNEL: u64 = 0;

/// A mask [`Book::mask`] refused: the kernel's, a prefix empty or too long,
/// or no room left by a live writer (more than [`WRITERS`] of them).
#[derive(Debug, PartialEq, Eq)]
pub struct Refused;

/// Which lines a mask hides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// Those the book keeps now.
    Kept,
    /// Those, and those the writer writes from now on.
    ToCome,
}

/// What ties a line's later pieces to its head when the head has left the
/// book: the head's `[name] word N` as a hash of `word` and `N`, no text.
type Key = (u64, u64);

/// The key of `text` that starts `[name] word N` and goes on with ` ` or
/// `:`; with `whole`, only when nothing comes after that (a mask's prefix).
fn key_of(text: &[u8], whole: bool) -> Option<Key> {
    let rest = &text[text.iter().position(|&b| b == b']')? + 1..];
    let rest = rest.strip_prefix(b" ")?;
    let space = rest.iter().position(|&b| b == b' ')?;
    let (word, rest) = (&rest[..space], &rest[space + 1..]);
    if word.is_empty() || !word.iter().all(u8::is_ascii_alphabetic) {
        return None;
    }
    let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
    let number = core::str::from_utf8(&rest[..digits]).ok()?.parse().ok()?;
    match rest.get(digits) {
        Some(b' ' | b':') if !whole || rest.len() == digits + 1 => {}
        None if !whole => {}
        _ => return None,
    }
    // FNV-1a.
    let hash = word.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });
    Some((hash, number))
}

#[derive(Clone, Copy)]
struct Mask {
    writer: u64,
    /// Its prefix's key, when it is a whole `[name] word N ` (or `:`).
    key: Option<Key>,
    prefix: [u8; MASK_BYTES],
    len: usize,
    /// The writer's last line matched: its next pieces are hidden too.
    open: bool,
    /// When it was kept: a writer over its quota loses its oldest.
    made: usize,
}

const NO_MASK: Mask = Mask {
    writer: KERNEL,
    key: None,
    prefix: [0; MASK_BYTES],
    len: 0,
    open: false,
    made: 0,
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
    /// Each slot's head's key: its own, or for a later piece its head's.
    key: [Option<Key>; LINES],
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
            key: [None; LINES],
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
        self.key[at] = match piece {
            false => key_of(&self.text[at][..self.len[at]], false),
            true => self.head_key(writer),
        };
        self.count += 1;
        if writer == KERNEL {
            return false;
        }
        let mut hide = None;
        let key = self.key[at];
        for mask in self.masks.iter_mut().filter(|m| m.writer == writer) {
            if !piece {
                mask.open = self.text[at][..self.len[at]].starts_with(mask.prefix());
            }
            if mask.open || (piece && mask.key.is_some() && mask.key == key) {
                hide = Some(mask.len);
            }
        }
        if let Some(keep) = hide {
            self.hide(at, if piece { 0 } else { keep });
        }
        hide.is_some()
    }

    /// `writer`'s lines that start with `prefix` show it and [`HIDDEN`]
    /// alone: those the book keeps, and with [`Keep::ToCome`] those to come.
    /// Refused when `prefix` is empty or longer than [`MASK_BYTES`], for the
    /// kernel, or when no mask is the writer's own, free or a writer's that
    /// is not `alive` to give its place (the lines kept are hidden then too).
    pub fn mask(
        &mut self,
        writer: u64,
        prefix: &str,
        keep: Keep,
        alive: impl Fn(u64) -> bool,
    ) -> Result<(), Refused> {
        if writer == KERNEL || prefix.is_empty() || prefix.len() > MASK_BYTES {
            return Err(Refused);
        }
        let mut mask = NO_MASK;
        mask.writer = writer;
        mask.prefix[..prefix.len()].copy_from_slice(prefix.as_bytes());
        mask.len = prefix.len();
        mask.key = key_of(prefix.as_bytes(), true);
        let mut open = false;
        for index in self.count.saturating_sub(LINES)..self.count {
            let at = index % LINES;
            if self.writer[at] != writer {
                continue;
            }
            if !self.piece[at] {
                open = self.text[at][..self.len[at]].starts_with(mask.prefix());
            }
            let by_key = self.piece[at] && mask.key.is_some() && mask.key == self.key[at];
            if open || by_key {
                self.hide(at, if self.piece[at] { 0 } else { mask.len });
            }
        }
        mask.open = open;
        if keep == Keep::Kept {
            return Ok(());
        }
        self.masks_made += 1;
        mask.made = self.masks_made;
        let place = self
            .place_for(writer, mask.prefix(), alive)
            .ok_or(Refused)?;
        self.masks[place] = mask;
        Ok(())
    }

    /// Where `writer`'s mask for `prefix` goes: in place of the same one, of
    /// its own oldest once it has [`QUOTA`], or in a free place or a dead
    /// writer's.
    fn place_for(&self, writer: u64, prefix: &[u8], alive: impl Fn(u64) -> bool) -> Option<usize> {
        let own = |at: &usize| self.masks[*at].writer == writer;
        let mine = (0..MASKS).filter(own);
        if let Some(same) = mine.clone().find(|&at| self.masks[at].prefix() == prefix) {
            return Some(same);
        }
        if mine.clone().count() >= QUOTA {
            return mine.min_by_key(|&at| self.masks[at].made);
        }
        let free = |at: &usize| self.masks[*at].writer == KERNEL;
        (0..MASKS)
            .find(free)
            .or_else(|| (0..MASKS).find(|&at| !alive(self.masks[at].writer)))
    }

    /// The key of `writer`'s latest line before the one just taken: the head
    /// a later piece goes on.
    fn head_key(&self, writer: u64) -> Option<Key> {
        (1..LINES)
            .map(|back| (self.count + LINES - back) % LINES)
            .take(self.count.min(LINES))
            .find(|&at| self.writer[at] == writer)
            .and_then(|at| self.key[at])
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

    fn live(_: u64) -> bool {
        true
    }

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
        assert!(
            book.mask(SHELL, "[shell] script 3 ", Keep::ToCome, live)
                .is_ok()
        );
        assert!(
            book.mask(SHELL, "[shell] request 3:", Keep::ToCome, live)
                .is_ok()
        );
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
        assert!(
            book.mask(SHELL, "[shell] script 4 ", Keep::ToCome, live)
                .is_ok()
        );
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

    /// A forget's request keeps its own mask for its lines to come, then
    /// masks the lines kept of every request the model saw a memory in: those
    /// keep nothing, so its own mask outlasts them all.
    #[test]
    fn masks_for_the_lines_kept_alone_leave_the_writers_masks_to_come() {
        let mut book = Box::new(Book::new());
        assert!(
            book.mask(SHELL, "[shell] script 99 ", Keep::ToCome, live)
                .is_ok()
        );
        for n in 0..LINES {
            let prefix = alloc::format!("[shell] script {n} ");
            assert!(book.mask(SHELL, &prefix, Keep::Kept, live).is_ok());
        }
        assert!(book.record(
            SHELL,
            false,
            format_args!("[shell] script 99 forgot Zephyrine")
        ));
        assert!(!book.record(SHELL, false, format_args!("[shell] script 3 later")));
        assert!(!book.holds("Zephyrine"));
    }

    /// Another writer's masks, however many, take no place of the shell's;
    /// the shell's fifth evicts its own oldest; the same mask twice is kept
    /// once.
    #[test]
    fn a_writer_evicts_only_its_own_masks_and_the_same_one_is_kept_once() {
        let mut book = Box::new(Book::new());
        assert!(
            book.mask(SHELL, "[shell] script 1 ", Keep::ToCome, live)
                .is_ok()
        );
        for n in 0..2 * MASKS {
            let prefix = alloc::format!("[other] {n} ");
            let _ = book.mask(OTHER, &prefix, Keep::ToCome, live);
        }
        assert!(book.record(SHELL, false, format_args!("[shell] script 1 Zephyrine")));
        for _ in 0..QUOTA {
            assert!(
                book.mask(SHELL, "[shell] script 2 ", Keep::ToCome, live)
                    .is_ok()
            );
        }
        assert!(book.record(SHELL, false, format_args!("[shell] script 1 again")));
        for n in 3..3 + QUOTA {
            let prefix = alloc::format!("[shell] script {n} ");
            assert!(book.mask(SHELL, &prefix, Keep::ToCome, live).is_ok());
        }
        assert!(!book.record(SHELL, false, format_args!("[shell] script 1 at last")));
        assert!(book.record(SHELL, false, format_args!("[shell] script 3 Zephyrine")));
    }

    /// Once every place is a live writer's, a new writer's mask is refused,
    /// though the lines kept are hidden; a dead writer's place is taken.
    #[test]
    fn a_new_writer_takes_a_dead_writers_place_never_a_live_ones() {
        let mut book = Box::new(Book::new());
        for writer in 1..=WRITERS as u64 {
            for n in 0..QUOTA {
                let prefix = alloc::format!("[w] {n} ");
                assert!(book.mask(writer, &prefix, Keep::ToCome, live).is_ok());
            }
        }
        let late = WRITERS as u64 + 1;
        book.record(late, false, format_args!("[late] x Zephyrine"));
        assert!(book.mask(late, "[late] x ", Keep::ToCome, live).is_err());
        assert!(!book.holds("Zephyrine"), "the kept line is hidden still");
        assert!(
            book.mask(late, "[late] x ", Keep::ToCome, |w| w != 1)
                .is_ok()
        );
        assert!(book.record(late, false, format_args!("[late] x Zephyrine")));
    }

    /// The ring keeps the latest [`LINES`]; a slot taken by a shorter line
    /// keeps no byte of the longer one before it.
    #[test]
    fn the_ring_keeps_the_latest_lines_and_a_new_line_zeroes_its_slot() {
        let mut book = Box::new(Book::new());
        book.record(
            SHELL,
            false,
            format_args!("[shell] a long line about Zephyrine"),
        );
        for n in 1..=LINES {
            book.record(KERNEL, false, format_args!("{n}"));
        }
        assert_eq!(book.line(0), None);
        assert_eq!(book.line(1), Some("1"));
        assert_eq!(book.line(LINES), Some("64"));
        assert!(!book.holds("Zephyrine"));
        assert!(book.text[0][2..].iter().all(|&b| b == 0));
    }

    /// A later piece whose head has left the book is still its head's: a
    /// mask for the head's request hides it, and one for another request
    /// does not.
    #[test]
    fn a_piece_whose_head_has_left_is_masked_by_its_heads_request() {
        let mut book = Box::new(Book::new());
        book.record(
            SHELL,
            false,
            format_args!("[shell] request 7: the model called say"),
        );
        book.record(SHELL, true, format_args!("[shell] Your bike is Zephyrine."));
        book.record(SHELL, false, format_args!("[shell] request 70: said"));
        book.record(SHELL, true, format_args!("[shell] Zephyrine's twin"));
        for n in 0..LINES - 3 {
            book.record(KERNEL, false, format_args!("{n}"));
        }
        assert_eq!(book.line(0), None, "the head has left");
        assert!(
            book.mask(SHELL, "[shell] request 7:", Keep::Kept, live)
                .is_ok()
        );
        assert_eq!(book.line(1), Some(""));
        assert_eq!(book.line(3), Some("[shell] Zephyrine's twin"));
        assert!(
            book.mask(SHELL, "[shell] request 7: the", Keep::Kept, live)
                .is_ok()
        );
        assert_eq!(
            book.line(3),
            Some("[shell] Zephyrine's twin"),
            "no key: not whole"
        );
    }

    /// No mask for the kernel, an empty prefix or one past the limit.
    #[test]
    fn a_mask_is_refused_for_the_kernel_or_a_bad_prefix() {
        let mut book = Box::new(Book::new());
        book.record(KERNEL, false, format_args!("boot Zephyrine"));
        assert!(book.mask(KERNEL, "boot", Keep::ToCome, live).is_err());
        assert!(book.mask(SHELL, "", Keep::ToCome, live).is_err());
        let long = "x".repeat(MASK_BYTES + 1);
        assert!(book.mask(SHELL, &long, Keep::ToCome, live).is_err());
        assert!(book.holds("Zephyrine"));
    }
}
