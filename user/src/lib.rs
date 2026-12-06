//! Runtime for ring-3 programs: the entry point, system calls, a heap, console
//! output and a panic handler that exits the process.
//!
//! A program is a `src/bin/*.rs` file with `#![no_std]`, `#![no_main]` and
//! `user::entry!(main);` where `main` is `fn() -> i32`.

#![no_std]

extern crate alloc;

pub mod heap;
pub mod kaifs;
pub mod pool;
pub mod sys;
pub mod tls;

use core::fmt::{self, Write};

#[global_allocator]
static HEAP: heap::Counting = heap::Counting::new();

/// Bytes of heap this program has in use.
pub fn heap_bytes() -> u64 {
    HEAP.live_bytes()
}

/// Gives the heap's kept big mappings back to the system (`heap::Counting`
/// keeps two freed ones for reuse): for a process about to sit idle.
pub fn heap_trim() {
    HEAP.trim();
}

/// The "KAI" ELF note: the ABI version a program was built for (ADR 0001 D10),
/// which the loader checks before it runs the program.
#[doc(hidden)]
#[repr(C, align(4))]
pub struct AbiNote {
    name_len: u32,
    desc_len: u32,
    kind: u32,
    name: [u8; 4],
    major: u32,
    minor: u32,
}

#[doc(hidden)]
pub const ABI_NOTE: AbiNote = AbiNote {
    name_len: 4,
    desc_len: 8,
    kind: kabi::handle::NOTE_TYPE,
    name: *kabi::handle::NOTE_NAME,
    major: kabi::handle::ABI.0,
    minor: kabi::handle::ABI.1,
};

/// Defines the program's "KAI" note, which `link.ld` keeps in a `PT_NOTE`
/// segment. [`entry!`] does; a program with its own `_start` calls it itself.
#[macro_export]
macro_rules! abi_note {
    () => {
        #[used]
        #[unsafe(link_section = ".note.kai")]
        static KAI_NOTE: $crate::AbiNote = $crate::ABI_NOTE;
    };
}

/// Defines `_start`, which runs `main` and exits with its return value, and the
/// program's "KAI" note.
#[macro_export]
macro_rules! entry {
    ($main:path) => {
        $crate::abi_note!();

        #[unsafe(no_mangle)]
        pub extern "C" fn _start() -> ! {
            $crate::sys::exit($main())
        }
    };
}

/// Console output. Each `write` system call is shown with the program's name.
pub struct Console;

impl Write for Console {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        sys::write(s.as_bytes()).map(|_| ()).map_err(|_| fmt::Error)
    }
}

#[doc(hidden)]
pub fn _print(args: fmt::Arguments) {
    // Formatted into one buffer so a line reaches the console in one call.
    let text = alloc::fmt::format(args);
    let _ = sys::write(text.as_bytes());
}

/// Prints a line to the console.
#[macro_export]
macro_rules! println {
    ($($arg:tt)*) => {
        $crate::_print(format_args!("{}\n", format_args!($($arg)*)))
    };
}

#[doc(hidden)]
pub fn _log(args: fmt::Arguments) {
    let text = alloc::fmt::format(args);
    let _ = sys::write_log(text.as_bytes());
}

/// Masks this process's log lines that start with `prefix` (after its
/// `[name] `), those kept and, when `to_come`, those to come
/// (`kabi::logbook`): the log book shows the prefix alone.
pub fn mask_log(prefix: &str, to_come: bool) -> Result<u64, kabi::Error> {
    let flags = match to_come {
        true => kabi::logbook::WRITE_LOG_MASK,
        false => kabi::logbook::WRITE_LOG_MASK | kabi::logbook::WRITE_LOG_MASK_KEPT,
    };
    let a = [prefix.as_ptr() as u64, prefix.len() as u64, flags, 0, 0, 0];
    sys::call(kabi::call::WRITE, a)
}

/// Prints a line to the log only: serial and the terminal's `:log`, not the screen.
#[macro_export]
macro_rules! logln {
    ($($arg:tt)*) => {
        $crate::_log(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// The process's `n`th route, counting from 0 in the order of its plan line's
/// `uses=` (ADR 0001 D3): the `n`th `Service` handle among its startup handles.
pub fn route(n: usize) -> Option<kabi::handle::Handle> {
    let mut list = [kabi::handle::HandleInfo::default(); kabi::handle::MAX_STARTUP];
    let count = sys::startup(&mut list).ok()?.min(list.len());
    list[..count]
        .iter()
        .filter(|info| info.kind() == Some(kabi::handle::Kind::Service))
        .nth(n)
        .map(|info| kabi::handle::Handle(info.handle))
}

/// The argument string this program was started with.
pub fn args() -> alloc::string::String {
    let mut buf = [0u8; kabi::MAX_ARGS];
    let len = sys::args(&mut buf).unwrap_or(0).min(buf.len());
    alloc::string::String::from_utf8_lossy(&buf[..len]).into_owned()
}

/// The value of `key=value` in the argument string.
pub fn arg<'a>(args: &'a str, key: &str) -> Option<&'a str> {
    args.split_whitespace()
        .find_map(|word| word.strip_prefix(key)?.strip_prefix('='))
}

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    // Written without the heap, which may be what failed.
    let _ = writeln!(Console, "panic: {info}");
    sys::exit(101)
}
