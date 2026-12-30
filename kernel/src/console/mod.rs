//! Framebuffer text console. It paints `termcore::grid`: every `log!` line goes into
//! the grid, and each change repaints only the rows the grid marks as damaged. The
//! terminal's prompt and typed text are the grid's input region, redrawn below each
//! log line, with the cursor shown as an ember block. With `screenlog` on the
//! command line, each repaint is copied to serial (`termcore::screenlog`).
//!
//! Each row is coloured by its kind (`termcore::style`), read from its text, so the
//! text the grid holds, which serial and the tests read, is exactly what was
//! printed. A status bar runs across the top (`status`), outside the grid.
//!
//! It draws into the display's back buffer (`crate::display`) and flushes the rows
//! each repaint touched: a no-op on GOP, a rectangle transfer on virtio-gpu.
//!
//! Every access takes the serial line lock and then the console lock, so a reader
//! never makes another CPU's line miss the screen.
//!
//! Beside the grid it keeps `termcore::mirror`'s row log, apart from its own
//! paint damage, for the terminal window's TERM_READ ([`mirror`]).

mod fb;
mod layout;
pub mod status;
mod theme;

use crate::display::Surface;
use crate::log;
use crate::serial::{self, Serial};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use fb::Fb;
use gfxcore::Rect;
use layout::Layout;
use limine::framebuffer::Framebuffer;
use spin::Mutex;
use termcore::grid::{Grid, MAX_ROWS};
use termcore::hold::{Hold, Released};
use termcore::mirror::{self, Full};
use termcore::plain::Plainly;
use termcore::style::Kind;

/// Cells the screen holds: 176 by 42 on CI's 1280x800, 168 by 37 on 1920x1080. The
/// grid is 128 KiB, more than a kernel stack, so it lives only in CONSOLE.
const CELLS: usize = 32 * 1024;
const _: () = assert!(CELLS == mirror::CELLS);

/// The screen's text.
pub type Screen = Grid<CELLS>;

#[derive(Clone, Copy)]
struct Output {
    fb: Fb,
    layout: Layout,
}

/// What a text row on the framebuffer shows now.
#[derive(Clone, Copy)]
struct Painted {
    /// Cells from the left that may be non-blank, so a repaint clears only those.
    width: usize,
    /// The row's background and bar; None when the pixels are unknown or not the
    /// grid's, so the next repaint covers all of it.
    look: Option<theme::Look>,
}

const UNKNOWN: Painted = Painted {
    width: 0,
    look: None,
};

struct Console {
    out: Option<Output>,
    /// Where it drew while `desktop` holds the screen (ADR 0005 §2): the text
    /// still goes into the grid, and [`resume`] repaints from it.
    parked: Option<Output>,
    grid: Screen,
    painted: [Painted; MAX_ROWS],
    /// The row the busy sign is drawn on (`show_sign`).
    sign: Option<usize>,
    /// What changed for TERM_READ's readers, kept apart from `painted`.
    log: mirror::Log,
    /// Other threads' lines while the terminal asks a question ([`hold_others`]).
    hold: Hold<HOLD_BYTES>,
}

/// Bytes of other threads' lines kept while a question is asked: a screen's
/// worth and more. Past that they go to the log book (`:log`).
const HOLD_BYTES: usize = 4096;

// SAFETY: the framebuffer pointer is only used under the CONSOLE mutex.
unsafe impl Send for Console {}

static CONSOLE: Mutex<Console> = Mutex::new(Console {
    out: None,
    parked: None,
    grid: Grid::new(),
    painted: [UNKNOWN; MAX_ROWS],
    sign: None,
    log: mirror::Log::new(),
    hold: Hold::new(),
});
static SCREENLOG: AtomicBool = AtomicBool::new(false);
/// Text columns and rows of the framebuffer console; 0 when there is none.
static COLS: AtomicUsize = AtomicUsize::new(0);
static ROWS: AtomicUsize = AtomicUsize::new(0);
/// Framebuffer width and height in pixels; 0 when there is none.
static WIDTH: AtomicUsize = AtomicUsize::new(0);
static HEIGHT: AtomicUsize = AtomicUsize::new(0);
/// A text cell in pixels.
static CELL_WIDTH: AtomicUsize = AtomicUsize::new(layout::SMALL.width);
static CELL_HEIGHT: AtomicUsize = AtomicUsize::new(layout::SMALL.height);

/// Columns and rows of text the screen holds, if there is a framebuffer console.
pub fn size() -> Option<(usize, usize)> {
    match (COLS.load(Ordering::Relaxed), ROWS.load(Ordering::Relaxed)) {
        (0, _) | (_, 0) => None,
        size => Some(size),
    }
}

/// Width and height of the framebuffer in pixels, if there is a console on it.
pub fn pixels() -> Option<(usize, usize)> {
    match (
        WIDTH.load(Ordering::Relaxed),
        HEIGHT.load(Ordering::Relaxed),
    ) {
        (0, _) | (_, 0) => None,
        size => Some(size),
    }
}

/// Width and height of a text cell in pixels: 7 by 16 up to 1280x800.
pub fn cell() -> (usize, usize) {
    (
        CELL_WIDTH.load(Ordering::Relaxed),
        CELL_HEIGHT.load(Ordering::Relaxed),
    )
}

/// Takes over a 32-bpp framebuffer. Returns false for other formats. Its pixels
/// are packed by the red, green and blue masks Limine reports, and its text size
/// takes the screen's physical size from its EDID, when it gives one.
pub fn init(fb: &Framebuffer) -> bool {
    let size_mm = gfxcore::edid::size_mm(crate::display::edid_of(fb));
    crate::display::init_gop(fb).is_some_and(|surface| attach_sized(surface, size_mm))
}

/// Draws on `surface` from now on, starting from a blank screen. Its physical
/// size is unknown: the text size goes by its width.
pub fn attach(surface: Surface) -> bool {
    attach_sized(surface, None)
}

/// [`attach`] for a screen of `size_mm` (width by height) millimetres, if known.
fn attach_sized(surface: Surface, size_mm: Option<(u32, u32)>) -> bool {
    let (width, height) = (surface.width, surface.height);
    let screen = Fb {
        base: surface.base,
        stride: surface.stride,
        format: surface.format,
    };
    let mut layout = Layout::new(width, height, size_mm);
    screen.fill(0, 0, width, height, theme::INK);
    status::paint_brand(screen, &layout);
    let _ = crate::display::flush(Rect::screen(width as u32, height as u32));
    let (cols, rows) = serial::with_line(|| {
        let mut console = CONSOLE.lock();
        let size = console.grid.resize(layout.cols, layout.rows);
        (layout.cols, layout.rows) = size;
        console.out = Some(Output { fb: screen, layout });
        console.painted = [UNKNOWN; MAX_ROWS];
        console.sign = None;
        // Every row is blank ink already.
        console.grid.take_damage();
        console.log.touch_all();
        console.painted.fill(Painted {
            width: 0,
            look: Some(theme::look(Kind::of(&[]))),
        });
        size
    });
    COLS.store(cols, Ordering::Relaxed);
    ROWS.store(rows, Ordering::Relaxed);
    WIDTH.store(width, Ordering::Relaxed);
    HEIGHT.store(height, Ordering::Relaxed);
    CELL_WIDTH.store(layout.font.width, Ordering::Relaxed);
    CELL_HEIGHT.store(layout.font.height, Ordering::Relaxed);
    true
}

/// Whether the console has stopped painting because `desktop` holds the screen.
pub fn suspended() -> bool {
    serial::with_line(|| CONSOLE.lock().parked.is_some())
}

/// Stops painting while `desktop` holds the screen; text still goes into the
/// grid and to serial.
pub fn suspend() {
    serial::with_line(|| {
        let mut console = CONSOLE.lock();
        if let Some(out) = console.out.take() {
            console.parked = Some(out);
        }
    });
}

/// Paints again after `desktop` lost the screen: the whole screen, from the grid.
pub fn resume() {
    serial::with_line(|| {
        let mut console = CONSOLE.lock();
        let Some(out) = console.parked.take() else {
            return;
        };
        let layout = out.layout;
        let height = HEIGHT.load(Ordering::Relaxed);
        out.fb.fill(0, 0, layout.width, height, theme::INK);
        status::paint_brand(out.fb, &layout);
        console.out = Some(out);
        console.painted = [UNKNOWN; MAX_ROWS];
        console.sign = None;
        let damage = console.grid.take_damage();
        let rows = console.grid.size().1;
        console.log.fold(damage, rows);
        let (_, rows) = console.grid.size();
        let input = console.grid.input_span();
        for row in 0..rows {
            console.paint_row(out, row, input);
        }
        let _ = crate::display::flush(Rect::screen(layout.width as u32, height as u32));
    });
}

/// Stops drawing, for a test that draws on the display itself; text still goes
/// to serial.
pub fn detach() {
    serial::with_line(|| CONSOLE.lock().out = None);
}

/// Reads `screenlog` from the command line.
pub fn configure(cmdline: &str) {
    let on = cmdline.split_whitespace().any(|arg| arg == "screenlog");
    SCREENLOG.store(on, Ordering::Relaxed);
}

/// Writes log text to the console if it is free; `serial::_print` calls it under the
/// line lock. Emoji go in as the font can show them (`termcore::plain`). A fault
/// raised while the console is mid-write skips the console instead of deadlocking;
/// serial still gets the text.
pub fn print(args: fmt::Arguments) {
    if let Some(mut console) = CONSOLE.try_lock() {
        // While a question is asked, another thread's line waits for the
        // answer; a fatal report never does.
        if console.hold.is_open()
            && console.hold.holds(crate::threads::current_tid())
            && !crate::smp::reporting()
        {
            let _ = Plainly(&mut console.hold).write_fmt(args);
            if console.hold.is_full() {
                crate::logbook::record(args);
            }
            return;
        }
        let _ = Plainly(&mut console.grid).write_fmt(args);
        console.flush();
    }
}

/// Opens the hold for the calling thread, about to ask a question (bug hunt
/// 6, H6-10): until [`release_held`], every other thread's line is kept off
/// the screen, so none lands among the question's rows or scrolls its top
/// away. Serial gets every line at once, as ever.
pub fn hold_others() {
    serial::with_line(|| {
        if let Some(mut console) = CONSOLE.try_lock() {
            console.hold.open(crate::threads::current_tid());
        }
    });
}

/// Closes the hold once the question is answered, and prints what it kept.
pub fn release_held() {
    let lost = serial::with_line(|| {
        let mut guard = CONSOLE.try_lock()?;
        let console = &mut *guard;
        let Released { text, lost } = console.hold.close();
        console.grid.log(text);
        console.flush();
        Some(lost)
    });
    if let Some(lost) = lost.filter(|&lost| lost > 0) {
        log!("console: {lost} lines logged while a question was asked are in :log");
    }
}

/// Shows `prompt` and the typed `text` below the log, the cursor `cursor` characters
/// into `text`.
pub fn show_input(prompt: &str, text: &str, cursor: usize) {
    update(|grid| grid.set_input(prompt, text, cursor));
}

/// Takes the prompt and typed text off the screen.
pub fn hide_input() {
    update(Screen::hide_input);
}

fn update(change: impl FnOnce(&mut Screen)) {
    serial::with_line(|| {
        if let Some(mut console) = CONSOLE.try_lock() {
            change(&mut console.grid);
            console.flush();
        }
    });
}

/// Runs `f` on the console's framebuffer and layout, and on the console itself,
/// then flushes the rectangle it returns.
fn draw(f: impl FnOnce(&mut Console, Output) -> Rect) {
    serial::with_line(|| {
        if let Some(mut console) = CONSOLE.try_lock()
            && let Some(out) = console.out
        {
            let _ = crate::display::flush(f(&mut console, out));
        }
    });
}

/// The pixels of text rows `first..=last`, the whole width across.
fn rows_rect(layout: &Layout, first: usize, last: usize) -> Rect {
    let top = layout.top + first * layout.pitch;
    let height = (last + 1 - first) * layout.pitch;
    Rect::new(0, top as u32, layout.width as u32, height as u32)
}

/// TERM_READ: writes the rows changed after `since` into `out`, whose room is
/// reserved already (`termcore::mirror::Log::snapshot` never allocates). None
/// while a fault on this CPU holds the console.
pub fn mirror(since: u64, out: &mut alloc::vec::Vec<u8>) -> Option<Result<(), Full>> {
    serial::with_line(|| {
        let console = CONSOLE.try_lock()?;
        Some(console.log.snapshot(&console.grid, since, out))
    })
}

/// Runs `f` on the screen's text, with no line drawn meanwhile. None without a
/// framebuffer console, or while a fault on this CPU holds it. `f` runs with
/// interrupts off and must not allocate.
pub fn with_grid<R>(f: impl FnOnce(&Screen) -> R) -> Option<R> {
    serial::with_line(|| {
        let console = CONSOLE.try_lock()?;
        console.out?;
        Some(f(&console.grid))
    })
}

/// Whether the console's text shows `text`, also while `desktop` holds the
/// screen: how a boot case waits for a line another program printed.
pub fn shows(text: &str) -> bool {
    serial::with_line(|| {
        CONSOLE
            .try_lock()
            .is_some_and(|console| console.grid.shows(text))
    })
}

impl Console {
    /// Brings the framebuffer up to date with the grid, then copies the repainted
    /// rows to serial under `screenlog`. Interrupts are off, so it repaints only
    /// rows that changed, and in each only the cells that are or were non-blank,
    /// unless the row's background changed. A busy sign goes with any change; the
    /// status thread draws it again where there is room.
    fn flush(&mut self) {
        let damage = self.grid.take_damage();
        self.log.fold(damage, self.grid.size().1);
        let Some(out) = self.out else {
            return;
        };
        let (_, rows) = self.grid.size();
        let mut sign = self.sign.take();
        if damage.scrolled > 0 && damage.scrolled < rows {
            let layout = out.layout;
            let shift = damage.scrolled * layout.pitch;
            out.fb.move_up(
                layout.top + shift,
                layout.top,
                (rows - damage.scrolled) * layout.pitch,
            );
            self.painted.copy_within(damage.scrolled..rows, 0);
            sign = sign.and_then(|row| row.checked_sub(damage.scrolled));
        }
        let input = self.grid.input_span();
        for row in (0..rows).filter(|&row| damage.has(row) || sign == Some(row)) {
            self.paint_row(out, row, input);
        }
        let mut dirty = damage.rows | sign.map_or(0, |row| 1 << row);
        if let Some((row, col)) = self.grid.cursor() {
            let layout = out.layout;
            let (x, y) = layout.cell(row, col);
            let ch = self.grid.row(row)[col];
            let font = layout.font;
            out.fb
                .glyph(font, (x, y), ch, (theme::INK, false), theme::EMBER);
            self.painted[row].width = self.painted[row].width.max(col + 1);
            dirty |= 1 << row;
        }
        if damage.scrolled > 0 {
            dirty = u128::MAX;
        }
        if dirty != 0 && rows > 0 {
            let first = (dirty.trailing_zeros() as usize).min(rows - 1);
            let last = (127 - dirty.leading_zeros() as usize).min(rows - 1);
            let _ = crate::display::flush(rows_rect(&out.layout, first, last));
        }
        if damage.rows != 0 && SCREENLOG.load(Ordering::Relaxed) {
            // Only `:clear`'s bare form feed leaves serial mid-line.
            if !serial::at_line_start() {
                let _ = Serial.write_str("\n");
            }
            let _ = termcore::screenlog::write(&mut Serial, &self.grid, &damage);
        }
    }

    /// Repaints text row `row`; `input` is the grid's input span.
    fn paint_row(&mut self, out: Output, row: usize, input: Option<(usize, usize, usize)>) {
        let layout = out.layout;
        let cells = self.grid.row(row);
        let live = input.filter(|&(top, end, _)| (top..end).contains(&row));
        let kind = match live {
            Some((top, _, prompt)) if row == top => Kind::Input { prompt },
            Some(_) => Kind::Input { prompt: 0 },
            // A row text wrapped onto is styled as the row it carries on.
            None => self.grid.kind_of(row),
        };
        let look = theme::look(kind);
        let was = self.painted[row];
        let whole = was.look != Some(look);
        let width = self.grid.row_width(row);
        if whole {
            paint_frame(out, row, look);
        }
        let upto = if whole {
            layout.cols
        } else {
            width.max(was.width)
        };
        let font = layout.font;
        for (col, &ch) in cells.iter().enumerate().take(upto) {
            let (x, y) = layout.cell(row, col);
            match theme::ink(kind.tone(col)) {
                Some(ink) => out.fb.glyph(font, (x, y), ch, ink, look.background),
                None => out.fb.fill(x, y, font.width, font.height, look.background),
            }
        }
        self.painted[row] = Painted {
            width,
            look: Some(look),
        };
    }
}

/// Paints the parts of a text row that are not cells: the margins with their bar,
/// and the gap under the glyphs. Each pixel once, so nothing flickers.
fn paint_frame(out: Output, row: usize, look: theme::Look) {
    let (layout, fb) = (out.layout, out.fb);
    let (left, y) = layout.cell(row, 0);
    let (pitch, glyph) = (layout.pitch, layout.font.height);
    let right = left + layout.cols * layout.font.width;
    let (bar_x, bar_width) = layout.bar_x();
    let bg = look.background;
    fb.fill(0, y, bar_x, pitch, bg);
    fb.fill(bar_x, y, bar_width, pitch, look.bar.unwrap_or(bg));
    fb.fill(
        bar_x + bar_width,
        y,
        left.saturating_sub(bar_x + bar_width),
        pitch,
        bg,
    );
    fb.fill(left, y + glyph, right - left, pitch - glyph, bg);
    fb.fill(right, y, layout.width - right, pitch, bg);
}

/// Draws the busy sign on the row the next log line will take, if it is free:
/// three dots, the `frame`th lit, and `label` after them.
pub fn show_sign(frame: usize, label: &str) {
    draw(|console, out| {
        let Some(row) = console.grid.spare_row() else {
            return console.hide_sign(out);
        };
        let mut hidden = Rect::default();
        if console.sign != Some(row) {
            hidden = console.hide_sign(out);
            paint_frame(out, row, theme::look(Kind::of(&[])));
            console.painted[row] = UNKNOWN;
            console.sign = Some(row);
        }
        status::paint_sign(out.fb, &out.layout, row, frame, label);
        hidden.union(rows_rect(&out.layout, row, row))
    });
}

/// Takes the busy sign off the screen.
pub fn hide_sign() {
    draw(|console, out| console.hide_sign(out));
}

/// Paints the status bar's right side.
pub fn show_status(field: &status::Field) {
    draw(|_, out| {
        status::paint_field(out.fb, &out.layout, field);
        Rect::new(0, 0, out.layout.width as u32, out.layout.bar as u32)
    });
}

impl Console {
    /// Repaints the busy sign's row as text; returns the pixels that changed.
    fn hide_sign(&mut self, out: Output) -> Rect {
        let Some(row) = self.sign.take() else {
            return Rect::default();
        };
        let input = self.grid.input_span();
        self.paint_row(out, row, input);
        rows_rect(&out.layout, row, row)
    }
}

/// ASCII form feed: clears the screen. Printed like any other text, so it is
/// serialised with other output by the serial line lock.
pub const FORM_FEED: char = 12u8 as char;
