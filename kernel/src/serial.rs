//! COM1 serial logger. In QEMU, COM1 is wired to the test harness.

use crate::port::{inb, outb};
use core::fmt::{self, Write};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use x86_64::instructions::interrupts;

const COM1: u16 = 0x3F8;
const LINE_STATUS: u16 = COM1 + 5;
const TRANSMIT_EMPTY: u8 = 0x20;

/// Programs COM1 for 38400 baud, 8N1, FIFO on, interrupts off.
pub fn init() {
    // SAFETY: standard 16550 UART programming sequence on the COM1 ports.
    unsafe {
        outb(COM1 + 1, 0x00); // interrupts off
        outb(COM1 + 3, 0x80); // DLAB on
        outb(COM1, 0x03); // divisor low: 38400 baud
        outb(COM1 + 1, 0x00); // divisor high
        outb(COM1 + 3, 0x03); // 8 bits, no parity, 1 stop bit, DLAB off
        outb(COM1 + 2, 0xC7); // FIFO on, cleared, 14-byte threshold
        outb(COM1 + 4, 0x0B); // DTR, RTS, OUT2
    }
}

/// Bytes sent so far, for a measurement window that must stay quiet (M10a).
static SENT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

pub fn bytes_sent() -> u64 {
    SENT.load(core::sync::atomic::Ordering::Relaxed)
}

fn write_byte(byte: u8) {
    SENT.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    // SAFETY: polling the line status register and writing the data register of COM1.
    unsafe {
        while inb(LINE_STATUS) & TRANSMIT_EMPTY == 0 {
            core::hint::spin_loop();
        }
        outb(COM1, byte);
    }
}

pub struct Serial;

/// Whether the last byte sent ended a line.
static AT_LINE_START: AtomicBool = AtomicBool::new(true);
/// Whether each line starts with a stamp (`stamp=ms`, [`stamp_lines`]).
static STAMPS: AtomicBool = AtomicBool::new(false);

/// Starts every serial line with `[<kernel clock> h<HPET>] `, both in seconds to
/// the millisecond, once both clocks run. A host that stops the VM moves both on;
/// a TSC that jumps moves only the first. `cargo xtask vbox` boots with it; QEMU
/// cases do not, and xtask's reader takes a stamp off before it matches a line.
pub fn stamp_lines(on: bool) {
    STAMPS.store(on, Ordering::Relaxed);
}

/// Bytes straight to COM1, `\n` as `\r\n`.
fn send(s: &str) {
    for byte in s.bytes() {
        if byte == b'\n' {
            write_byte(b'\r');
        }
        write_byte(byte);
    }
}

/// The stamp for a line starting now. Formats into nothing that allocates.
struct Stamp;

impl Write for Stamp {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        send(s);
        Ok(())
    }
}

fn stamp() {
    let ms = |ns: u64| ns / 1_000_000;
    let (clock, counter) = (ms(crate::hpet::nanos()), ms(crate::hpet::counter_nanos()));
    let _ = write!(
        Stamp,
        "[{}.{:03} h{}.{:03}] ",
        clock / 1000,
        clock % 1000,
        counter / 1000,
        counter % 1000
    );
}

impl Write for Serial {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let stamps = STAMPS.load(Ordering::Relaxed);
        let mut at_start = AT_LINE_START.load(Ordering::Relaxed);
        for line in s.split_inclusive('\n') {
            if stamps && at_start {
                stamp();
            }
            send(line);
            at_start = line.ends_with('\n');
        }
        AT_LINE_START.store(at_start, Ordering::Relaxed);
        Ok(())
    }
}

/// Whether serial output is at the start of a line.
pub fn at_line_start() -> bool {
    AT_LINE_START.load(Ordering::Relaxed)
}

/// CPU index plus one of the CPU printing a line, or 0. Keeps lines from different
/// CPUs apart. A CPU may re-enter (a fault while printing) without deadlocking.
static LINE_OWNER: AtomicUsize = AtomicUsize::new(0);

/// Runs `f` with interrupts off while holding the line lock, so nothing it prints
/// mixes with other CPUs' lines. Take it before the console lock, and allocate
/// nothing under it.
pub fn with_line<R>(f: impl FnOnce() -> R) -> R {
    interrupts::without_interrupts(|| {
        let me = crate::percpu::index() + 1;
        let reentered = LINE_OWNER.load(Ordering::Acquire) == me;
        if !reentered {
            while LINE_OWNER
                .compare_exchange(0, me, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                core::hint::spin_loop();
            }
        }
        let result = f();
        if !reentered {
            LINE_OWNER.store(0, Ordering::Release);
        }
        result
    })
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    with_line(|| {
        // Serial writes cannot fail; the Result exists only to satisfy fmt::Write.
        let _ = Serial.write_fmt(args);
        crate::console::print(args);
    });
}

#[doc(hidden)]
pub fn _print_quiet(args: fmt::Arguments) {
    with_line(|| {
        let _ = Serial.write_fmt(args);
        crate::logbook::record(args);
    });
}

/// A process's line for the log only: as [`_print_quiet`], recorded as process
/// `writer`'s (`piece` when it goes on that process's line before it), and
/// what a mask left of it is what serial gets too.
pub fn print_quiet_from(writer: u64, piece: bool, args: fmt::Arguments) {
    with_line(|| match crate::logbook::record_from(writer, piece, args) {
        Some((shown, len)) => {
            let shown = core::str::from_utf8(&shown[..len]).unwrap_or("");
            let _ = Serial.write_fmt(format_args!("{shown}\n"));
        }
        None => {
            let _ = Serial.write_fmt(args);
        }
    });
}

/// Masks process `writer`'s log lines that start with `prefix`
/// ([`crate::logbook::mask`]) under the line lock, as every record is, so
/// no record finds the book taken by a mask.
pub fn mask_quiet(
    writer: u64,
    prefix: &str,
    keep: termcore::logbook::Keep,
    alive: impl Fn(u64) -> bool,
) -> Result<(), termcore::logbook::Refused> {
    with_line(|| crate::logbook::mask(writer, prefix, keep, alive))
}

/// How many times [`take_line_for_report`] tries for the line before it takes it
/// anyway: a second or more of spinning, longer than any one line takes.
const REPORT_LINE_TRIES: u32 = 20_000_000;

/// Takes the line lock for good, for fatal-error reporting. The other CPUs were
/// asked to halt, but one printing a line has interrupts off and takes the request
/// only after the line is out, so this waits for it to end the line first. A CPU
/// that never ends it (stuck while holding it) loses it after
/// [`REPORT_LINE_TRIES`]. The report's own lines then re-enter, and nothing else
/// prints after them.
pub fn take_line_for_report() {
    let me = crate::percpu::index() + 1;
    for _ in 0..REPORT_LINE_TRIES {
        match LINE_OWNER.compare_exchange(0, me, Ordering::Acquire, Ordering::Relaxed) {
            Ok(_) => return,
            Err(owner) if owner == me => return,
            Err(_) => core::hint::spin_loop(),
        }
    }
    LINE_OWNER.store(me, Ordering::Release);
}

/// Prints a line to COM1 and the framebuffer console.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        $crate::serial::_print(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// Prints a line to COM1 and the log book (`:log`), not the framebuffer: an audit
/// trail or a note the person at the screen did not ask for.
#[macro_export]
macro_rules! quiet {
    ($($arg:tt)*) => {
        $crate::serial::_print_quiet(format_args!("{}\n", format_args!($($arg)*)))
    };
}
