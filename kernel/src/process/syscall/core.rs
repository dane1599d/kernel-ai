//! Calls every process may make: exit, output, time, sleep, its own memory and
//! threads, the metrics snapshot and the model map.

use super::need;
use crate::process::uaccess;
use crate::{hpet, log, threads};
use kabi::logbook::{WRITE_LOG_MASK, WRITE_LOG_MASK_KEPT};
use kabi::{Error, MAX_ARGS, call, cap};

/// Most bytes one `write` prints.
const MAX_WRITE: usize = 4096;
const MAX_SLEEP_MS: u64 = 3_600_000;

/// The calls this area serves.
const CALLS: &[u64] = &[
    call::EXIT,
    call::WRITE,
    call::SLEEP,
    call::YIELD,
    call::BRK,
    call::TIME,
    call::ARGS,
    call::METRICS,
    call::INTERRUPTED,
    call::MODEL_MAP,
    call::THREAD_SPAWN,
    call::THREAD_PIN,
    call::THREAD_EXIT,
    call::FUTEX_WAIT,
    call::FUTEX_WAKE,
];

/// One of [`CALLS`], or `None` for a number this area does not have.
pub(super) fn handle(slot: usize, number: u64, a: &[u64; 6]) -> Option<Result<u64, Error>> {
    CALLS.contains(&number).then(|| run(slot, number, a))
}

fn run(slot: usize, number: u64, a: &[u64; 6]) -> Result<u64, Error> {
    match number {
        call::EXIT => crate::process::exit_with(slot, a[0] & 0xFFFF_FFFF),
        call::WRITE => write(slot, a[0], a[1], a[2]),
        call::SLEEP => sleep(slot, a[0]),
        call::YIELD => {
            threads::yield_now();
            Ok(0)
        }
        call::BRK => crate::process::grow_heap(slot, a[0]),
        call::TIME => Ok(hpet::nanos()),
        call::ARGS => {
            let process = crate::process::identity(slot);
            let args = process.args();
            let len = args.len().min(usize::try_from(a[1]).unwrap_or(MAX_ARGS));
            uaccess::copy_to_user(slot, a[0], &args[..len])?;
            Ok(args.len() as u64)
        }
        call::METRICS => {
            let metrics = crate::metrics::snapshot();
            // SAFETY: Metrics is plain old data.
            let bytes = unsafe {
                core::slice::from_raw_parts(
                    (&raw const metrics).cast::<u8>(),
                    core::mem::size_of::<kabi::Metrics>(),
                )
            };
            // The caller's size; none is ABI 1.3's, before `ram_frames`.
            let size = match usize::try_from(a[1]).unwrap_or(usize::MAX) {
                0 => kabi::METRICS_1_3_BYTES,
                size => size.min(bytes.len()),
            };
            uaccess::copy_to_user(slot, a[0], &bytes[..size])?;
            Ok(0)
        }
        // `a[0]` 1: the caller starts a new unit of work and clears its own flag
        // first (the shell, for a panel line or `take_effects`).
        call::INTERRUPTED => {
            let own = match a[0] {
                0 => crate::process::interrupt_pending(slot),
                1 => crate::process::take_interrupt(slot),
                _ => return Err(Error::Invalid),
            };
            Ok(u64::from(own || crate::process::caller_stopped(slot)))
        }
        call::MODEL_MAP => {
            need(slot, cap::MODEL)?;
            crate::model::map(slot)
        }
        call::THREAD_SPAWN => {
            need(slot, cap::THREADS)?;
            crate::process::workers::spawn(slot, a[0], a[1], a[2], a[3])
        }
        call::THREAD_PIN => {
            need(slot, cap::THREADS)?;
            let cpu = match a[0] {
                u64::MAX => None,
                cpu => Some(usize::try_from(cpu).map_err(|_| Error::Invalid)?),
            };
            crate::threads::pin_current(cpu).map_err(|_| Error::Invalid)?;
            Ok(0)
        }
        call::THREAD_EXIT => crate::process::workers::exit_worker(),
        call::FUTEX_WAIT => crate::process::futex::wait(slot, a[0], a[1], a[2]),
        call::FUTEX_WAKE => crate::process::futex::wake(slot, a[0], a[1]),
        _ => Err(Error::NotFound),
    }
}

/// Prints the process's text, without control characters, one prefixed line at a
/// time. Lines start with `[name] `, which no kernel line does, so a program can
/// never imitate kernel output. With [`call::WRITE_LOG_ONLY`] they go to the log
/// only, not the screen. With [`WRITE_LOG_MASK`] the text is a prefix instead:
/// the process's log lines that start with it are masked ([`crate::logbook::mask`]).
fn write(slot: usize, ptr: u64, len: u64, flags: u64) -> Result<u64, Error> {
    if flags & !(call::WRITE_LOG_ONLY | WRITE_LOG_MASK | WRITE_LOG_MASK_KEPT) != 0 {
        return Err(Error::Invalid);
    }
    // KEPT says which lines a mask hides: alone it asks for nothing.
    if flags & (WRITE_LOG_MASK | WRITE_LOG_MASK_KEPT) == WRITE_LOG_MASK_KEPT {
        return Err(Error::Invalid);
    }
    let log_only = flags & call::WRITE_LOG_ONLY != 0;
    let len = usize::try_from(len).unwrap_or(usize::MAX).min(MAX_WRITE);
    let mut buf = [0u8; MAX_WRITE];
    uaccess::copy_from_user(slot, ptr, &mut buf[..len])?;
    let process = crate::process::identity(slot);
    let name = process.name.as_str();
    if flags & WRITE_LOG_MASK != 0 {
        let keep = match flags & WRITE_LOG_MASK_KEPT != 0 {
            true => termcore::logbook::Keep::Kept,
            false => termcore::logbook::Keep::ToCome,
        };
        return mask(process.pid, name, &buf[..len], keep);
    }
    // Each piece is printed in one go (each print keeps interrupts off), and with
    // its `[name] ` fits one row, so ring-3 text never starts a row of its own.
    let piece = crate::terminal::PIECE_CHARS.saturating_sub(name.chars().count() + 3);
    // A character cut by the size cap drops only that character, not the text.
    let text = match core::str::from_utf8(&buf[..len]) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() => {
            core::str::from_utf8(&buf[..error.valid_up_to()]).unwrap_or("")
        }
        Err(_) => "(not UTF-8)",
    };
    let clean = llmproto::text::printable(text, MAX_WRITE, 64);
    // In the log book, every piece after the write's first goes on it, so a
    // mask that hides the first hides the write whole.
    let mut first = true;
    for line in clean.lines() {
        let mut rest = line;
        loop {
            let cut = rest
                .char_indices()
                .nth(piece.max(1))
                .map_or(rest.len(), |(at, _)| at);
            // While a question waits for its answer, no process's text
            // reaches the screen, looked at piece by piece, so a write begun
            // before the question opened cannot scroll it away either: its
            // menu would still take `y` (the console audit; #1126's review).
            // It goes to the log, as WRITE_LOG_ONLY's does.
            if log_only || crate::terminal::awaiting_answer() {
                let text = format_args!("[{name}] {}\n", &rest[..cut]);
                crate::serial::print_quiet_from(process.pid, !first, text);
                first = false;
            } else {
                log!("[{name}] {}", &rest[..cut]);
            }
            rest = &rest[cut..];
            if rest.is_empty() {
                break;
            }
        }
    }
    // After the text is out, so whoever waits on it sees it printed.
    crate::process::mark_wrote(slot);
    Ok(len as u64)
}

/// [`WRITE_LOG_MASK`]: `prefix`, after the process's `[name] `, masks its log
/// lines; one printable line, refused when empty or too long for a mask, or
/// when no place is left for one to come.
fn mask(pid: u64, name: &str, prefix: &[u8], keep: termcore::logbook::Keep) -> Result<u64, Error> {
    let prefix = core::str::from_utf8(prefix).map_err(|_| Error::Invalid)?;
    if prefix.is_empty() || prefix.chars().any(char::is_control) {
        return Err(Error::Invalid);
    }
    // Formatted, and the live pids read, first: nothing allocates or takes
    // the process table under the line lock.
    let whole = alloc::format!("[{name}] {prefix}");
    // The pids only, read by reference: a copy of the table would not fit the
    // syscall stack. A process started since is taken for dead when every
    // place is taken, and may lose its masks: for the moment between the read
    // and the lock, with 4 masks a writer, that is accepted.
    let mut live = [0u64; crate::process::MAX_PROCESSES];
    crate::process::with_table(|table| {
        for (pid, process) in live.iter_mut().zip(table.iter()) {
            *pid = if process.live() { process.pid } else { 0 };
        }
    });
    let alive = |writer: u64| writer != 0 && live.contains(&writer);
    crate::serial::mask_quiet(pid, &whole, keep, alive).map_err(|_| Error::Invalid)?;
    Ok(prefix.len() as u64)
}

fn sleep(slot: usize, ms: u64) -> Result<u64, Error> {
    let deadline = hpet::nanos().saturating_add(ms.min(MAX_SLEEP_MS) * 1_000_000);
    while hpet::nanos() < deadline && !crate::process::killed(slot) {
        threads::sleep_until_unless(deadline, || crate::process::killed(slot));
    }
    Ok(0)
}
