//! `test=display-claim` (P3 task 2, ADR 0005 §2): the screen changes hands.
//! - `desktop` claims the screen: the console stops painting, and a key goes to
//!   the input queue, which `desktop` reports.
//! - Ctrl+Alt+F12 revokes the claim: the console repaints and takes keys again,
//!   and `desktop` hears it lost the screen. Until the second press nobody may
//!   claim it, and no process but `desktop` holds a `Display` handle: the plan's
//!   `fakedesk`, which asks for the screen under another name, never starts.
//! - A second Ctrl+Alt+F12 gives the screen back, and `desktop` claims it again.
//! - On the shadow (forced here: QEMU's GOP is `0x00RRGGBB`), a flush that
//!   Ctrl+Alt+F12 interrupts leaves no pixel of the window on the console.
//! - A line typed in the Kai pane before the first press is there again once
//!   the screen is back (H3-25): `desktop` says so.

use crate::display::{self, claim};
use crate::{console, input, ipc, log, process, threads};
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use x86_64::instructions::interrupts::without_interrupts;

/// The plan lines this case adds. `desktop` logs the first key it is given (`key_log=on`,
/// which only a test image's plan has), and the case's expected lines read it.
pub const PLAN: &str = "desktop caps=display+input+serve+ask pages=8192 stack_pages=512 key_log=on\nfakedesk program=desktop caps=display+input";
const WAIT_MS: u64 = 60_000;
/// Ctrl, Alt, F12 down; F12, Alt, Ctrl up: set 1 make and break codes.
pub(crate) const CTRL_ALT_F12: [u8; 6] = [0x1D, 0x38, 0x58, 0xD8, 0xB8, 0x9D];
/// `a` down and up.
const KEY_A: [u8; 2] = [0x1E, 0x9E];

/// Keys as if the keyboard sent them. The case types nothing else, so the
/// ring's one producer is this thread for the moment.
pub(crate) fn type_keys(bytes: &[u8]) {
    let waiter = without_interrupts(|| {
        let waiter = crate::i8042::inject(bytes);
        crate::input::wake_pending();
        waiter
    });
    if let Some(tid) = waiter {
        without_interrupts(|| threads::wake(tid));
    }
}

/// Left Shift's set-1 make code.
const SHIFT: u8 = 0x2A;
/// The pause after each typed character, about a fast typist's.
const TYPE_PACE_MS: u64 = 30;

/// Set-1 make code of `c`, and whether it needs Shift (a US layout).
fn scan(c: char) -> Option<(u8, bool)> {
    const LETTERS: &[u8; 26] = &[
        0x1E, 0x30, 0x2E, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18,
        0x19, 0x10, 0x13, 0x1F, 0x14, 0x16, 0x2F, 0x11, 0x2D, 0x15, 0x2C,
    ];
    Some(match c {
        'a'..='z' => (LETTERS[c as usize - 'a' as usize], false),
        '1'..='9' => (0x02 + (c as u8 - b'1'), false),
        '0' => (0x0B, false),
        ' ' => (0x39, false),
        '\n' => (0x1C, false),
        '-' => (0x0C, false),
        '=' => (0x0D, false),
        '+' => (0x0D, true),
        '*' => (0x09, true),
        '.' => (0x34, false),
        '/' => (0x35, false),
        _ => return None,
    })
}

/// Types `text` as a keyboard would, a character at a time.
pub(crate) fn type_text(text: &str) {
    for c in text.chars() {
        let Some((code, shift)) = scan(c) else {
            log!("no key for {c:?}");
            continue;
        };
        match shift {
            true => type_keys(&[SHIFT, code, code | 0x80, SHIFT | 0x80]),
            false => type_keys(&[code, code | 0x80]),
        }
        threads::sleep_ms(TYPE_PACE_MS);
    }
}

fn wait(what: &'static str, mut done: impl FnMut() -> bool) -> Result<(), &'static str> {
    for _ in 0..WAIT_MS / 20 {
        if done() {
            return Ok(());
        }
        threads::sleep_ms(20);
    }
    log!("display-claim: timed out waiting for {what}");
    Err(what)
}

fn desktop_slot() -> Option<usize> {
    let pid = process::named("desktop").first()?.0;
    process::with_table(|table| table.iter().position(|p| p.live() && p.pid == pid))
}

/// A colour the console never draws, which the flusher paints the shadow with.
const MARK: u32 = 0x00FF_00FF;
static FLUSHER_SLOT: AtomicUsize = AtomicUsize::new(0);
static FLUSHER_DONE: AtomicBool = AtomicBool::new(false);
static FLUSHER_PRESENTS: AtomicU64 = AtomicU64::new(0);

/// Fills the shadow with [`MARK`] and presents it as `desktop`'s flush, until
/// the screen is no longer `desktop`'s.
fn flusher(_: usize) {
    let slot = FLUSHER_SLOT.load(Ordering::Acquire);
    if let Some(shadow) = display::surface() {
        let screen = gfxcore::Rect::screen(shadow.width as u32, shadow.height as u32);
        loop {
            for y in 0..shadow.height {
                let row = shadow.base.as_ptr().wrapping_add(y * shadow.stride);
                for x in 0..shadow.width {
                    // SAFETY: the shadow is `height` rows of `stride` pixels.
                    unsafe { row.add(x).write_volatile(MARK) };
                }
            }
            if claim::present(slot, screen).is_err() {
                break;
            }
            FLUSHER_PRESENTS.fetch_add(1, Ordering::Relaxed);
        }
    }
    FLUSHER_DONE.store(true, Ordering::Release);
}

/// Ctrl+Alt+F12 while a full-screen flush packs bands onto the screen: when the
/// console has the screen again, none of the flush's pixels are on it.
fn switch_mid_flush() -> Result<(), &'static str> {
    if !display::shadowed() {
        return Err("display-claim: the shadow was not made, so no flush to interrupt");
    }
    let slot = desktop_slot().ok_or("display-claim: desktop is gone")?;
    FLUSHER_SLOT.store(slot, Ordering::Release);
    threads::spawn("claim-flusher", flusher, 0)?;
    wait("the flusher's first full present", || {
        FLUSHER_PRESENTS.load(Ordering::Relaxed) > 0
    })?;
    type_keys(&CTRL_ALT_F12);
    wait("the console to take the screen back", || {
        !console::suspended() && !input::taking()
    })?;
    wait("the flusher to be refused", || {
        FLUSHER_DONE.load(Ordering::Acquire)
    })?;
    let screen = display::screen().ok_or("display-claim: no screen")?;
    let mut marked = 0usize;
    for y in 0..screen.height {
        let row = screen.base.as_ptr().wrapping_add(y * screen.stride);
        for x in 0..screen.width {
            // SAFETY: the screen is `height` rows of `stride` pixels.
            marked += usize::from(unsafe { row.add(x).read_volatile() } == MARK);
        }
    }
    if marked != 0 {
        log!("display-claim: {marked} pixels of a flush the switch should have stopped");
        return Err("display-claim: a band of a flush landed on the console");
    }
    log!(
        "display-claim: Ctrl+Alt+F12 stopped a flush after {} full presents; none of it is on the console",
        FLUSHER_PRESENTS.load(Ordering::Relaxed)
    );
    // The second press: desktop gets the screen back for the rest of the case.
    type_keys(&CTRL_ALT_F12);
    wait("desktop to claim the screen again", || {
        desktop_slot().is_some_and(claim::shows) && console::suspended()
    })
}

pub fn check() -> Result<(), &'static str> {
    // The queue's overflow tells `desktop` input was lost (checked on a
    // queue of its own: a boot cannot make desktop fall behind on purpose).
    input::lost_check()?;
    log!("display-claim: a full input queue starts the next read with INPUT_LOST");
    wait("desktop to claim the screen", || {
        desktop_slot().is_some_and(claim::shows) && ipc::server_of("shell").is_some()
    })?;
    if !console::suspended() || !input::taking() {
        return Err("display-claim: the console still holds the screen after the claim");
    }
    type_keys(&KEY_A);
    // Ctrl+Alt+F12 clears the queue, so the key must be read first: desktop may
    // still be painting its first frame, slowly under TCG.
    wait("desktop to read the key", || !input::pending())?;
    // "abc" typed in the Kai pane, not sent: it must outlive the console.
    type_keys(&crate::catalog_tests::CTRL_SPACE);
    type_text("abc");
    wait("desktop to read the pane's keys", || !input::pending())?;
    // Ctrl+Alt+F12: back to the console.
    type_keys(&CTRL_ALT_F12);
    wait("the console to take the screen back", || {
        !console::suspended() && !input::taking()
    })?;
    if desktop_slot().is_some_and(claim::shows) {
        return Err("display-claim: desktop still shows after Ctrl+Alt+F12");
    }
    // Nobody may claim it now, desktop included; fakedesk never started.
    let refused = desktop_slot().map(|slot| {
        let mut info = kabi::display::DisplayInfo::default();
        claim::claim(slot, &mut info)
    });
    if refused != Some(Err(kabi::Error::Busy)) {
        log!("display-claim: a claim after Ctrl+Alt+F12 gave {refused:?}");
        return Err("display-claim: the screen was claimable before the second press");
    }
    if !process::named("fakedesk").is_empty() {
        return Err("display-claim: a process not named desktop got the screen's handles");
    }
    // The second press: desktop claims again.
    type_keys(&CTRL_ALT_F12);
    wait("desktop to claim the screen again", || {
        desktop_slot().is_some_and(claim::shows) && console::suspended()
    })?;
    switch_mid_flush()?;
    log!(
        "display-claim: desktop claimed the screen, Ctrl+Alt+F12 gave it to the console and back, and only desktop could hold it ({} input events dropped)",
        input::dropped()
    );
    Ok(())
}
