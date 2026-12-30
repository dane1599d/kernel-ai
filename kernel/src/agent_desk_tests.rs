//! `test=desk-agent` and `test=desk-takeover` (P3 task 10's exit cases, ADR
//! 0005 §6): the agent opens an app and acts inside it, and the user takes
//! over. Lines are typed in `term`'s window, where an ask shows on `desktop`'s
//! card; the mock model answers each by its line (`xtask/src/mock_llm/`).
//!
//! `desk-agent`: "open notes" runs `ui_open`, which starts Notes' window
//! service, `notes-window`, through the supervisor's `app-call` and waits for
//! its window; "search notes for milk" calls `ui_view`, the shell hands the view back for a second round,
//! and the model's `ui_act` on the search field asks; `y` on the card sends the
//! app an AccessKit action; "add a note saying buy milk" runs Notes' declared
//! `notes_add`, which the shell loads from `notes-window` (the window fronts
//! Notes' rows) and calls over the app route. `desk-takeover`: "switch to notes" runs
//! `ui_focus`, which gives Notes the agent's outline, and a key typed in Notes
//! stops the run and the panel says so. `desk-reopen` (the founder-walk,
//! #922): Notes opened by "open notes" is closed from its window's control,
//! which comphost hides, and "open notes" again shows it, through the
//! supervisor's `app-call` and the kernel's APP_CALL. Each step shows in
//! `desktop`'s, comphost's and the shell's log lines, which the host checks.

use crate::desk_tests::report;
use crate::display::claim;
use crate::ui_tests::{APP_FRAME_W, DESK as POINTS};
use crate::{ask_box, console, input, ipc, log, process, terminal, threads};
use alloc::format;
use alloc::string::String;

/// `desktop` as `desk-term` runs it, with the ask card (`ask`). Planned before
/// the shell, whose route to it is the shell's third.
pub const DESK: &str =
    "desktop caps=display+input+serve+ask pages=8192 stack_pages=512 burst_ms=10000";
/// The terminal's window, and Notes' window as an app that starts only when
/// `ui_open` asks for it.
pub const APPS: &str = "term uses=desktop caps=call+term pages=4096 stack_pages=512\n\
     notes-window program=comphost caps=serve+component+call uses=desktop pages=8192 stack_pages=512 burst_ms=20000 version=1 start=demand";
const WAIT_MS: u64 = 60_000;
/// Where `desktop` starts the pointer: the middle of 1280x800.
pub(crate) const START: (i32, i32) = POINTS.screen_centre();
/// The Terminal's title bar: it is the first window, and Notes' the second,
/// below it.
pub(crate) const TERM_TITLE: (i32, i32) = POINTS.window_title(0, 102);
/// Time for the last layout of a window that has just opened to be drawn.
const DRAWN_MS: u64 = 1_000;
/// Time for `desktop` to draw a card it took, before the harness's keys: the
/// card pushes back a key that comes too early.
pub(crate) const CARD_MS: u64 = 1_000;
/// Notes' own count, asked of its window while the agent's `notes_add` runs.
const COUNT: &str = "kai-call 1\nfunc app:notes/actions@1.0.0#count\nargs {}\n";
/// Between counts: each is a call into comphost, so not every 50 ms.
const COUNT_MS: u64 = 1_000;
const CALL_MS: u64 = 10_000;
/// Notes' close control: its window is the second, at the second cascade
/// spot, as wide as `ui-window` finds it (deskgeom's points).
const NOTES_CLOSE: (i32, i32) = POINTS.close(1, APP_FRAME_W);

pub(crate) fn wait(
    case: &str,
    what: &'static str,
    mut done: impl FnMut() -> bool,
) -> Result<(), &'static str> {
    for _ in 0..WAIT_MS / 50 {
        if done() {
            return Ok(());
        }
        threads::sleep_ms(50);
    }
    log!("{case}: timed out waiting for {what}");
    Err(what)
}

/// Waits until a program printed `line`: the console still holds its last
/// rows, so wait for a line soon after it can come.
pub(crate) fn printed(case: &str, line: &'static str) -> Result<(), &'static str> {
    wait(case, line, || console::shows(line))
}

/// Waits until `app`, just started by comphost, has its window open and laid
/// out in the desktop's look, the last thing comphost says of a start.
pub(crate) fn window_up(case: &str, app: &str) -> Result<(), &'static str> {
    let line = format!("[{app}] comphost: laying out at text size");
    wait(case, "the app's window to open", || console::shows(&line))?;
    threads::sleep_ms(DRAWN_MS);
    match console::suspended() {
        true => Ok(()),
        false => Err("the desktop never took the screen"),
    }
}

/// `desktop`'s line for the window `term` opens with its first call. `term`'s
/// own goes to the log only, never to the console.
pub(crate) const TERM_OPENED: &str = "\"Terminal\" opened at ";

/// Waits for `desktop` and for the terminal's window, opened by `term`'s
/// first call.
pub(crate) fn terminal_up(case: &str) -> Result<(), &'static str> {
    wait(case, "desktop and term", || {
        claim::showing() && !process::named("term").is_empty()
    })?;
    printed(case, TERM_OPENED)
}

/// Clicks at `to`, moving there from `at`.
pub(crate) fn click(at: &mut (i32, i32), to: (i32, i32)) {
    report(to.0 - at.0, to.1 - at.1, 0);
    *at = to;
    report(0, 0, 1);
    report(0, 0, 0);
}

/// Gives the Terminal window the keys, and asks the host for the next line.
pub(crate) fn terminal_keys(case: &str, at: &mut (i32, i32)) -> Result<(), &'static str> {
    click(at, TERM_TITLE);
    wait(
        case,
        "desktop to lend the keys to the terminal",
        input::leased,
    )?;
    log!("{case}: ready for keys");
    Ok(())
}

/// [`terminal_keys`] for one line, and the wait for the shell's answer to it.
pub(crate) fn terminal_line(case: &str, at: &mut (i32, i32)) -> Result<(), &'static str> {
    let replies = terminal::replies_shown();
    terminal_keys(case, at)?;
    wait(case, "the shell's answer to the line", || {
        terminal::replies_shown() > replies
    })
}

/// Waits for an ask on `desktop`'s card, then for the harness's `y` on it and
/// the shell's answer to that.
pub(crate) fn yes_on_the_card(case: &str) -> Result<(), &'static str> {
    wait(case, "the ask on desktop's card", ask_box::shown)?;
    threads::sleep_ms(CARD_MS);
    let replies = terminal::replies_shown();
    // "y" on the card.
    log!("{case}: ready for keys");
    wait(case, "the card's answer", || !ask_box::shown())?;
    wait(case, "the shell's answer to the card", || {
        terminal::replies_shown() > replies
    })
}

/// The desktop, the terminal's window, and Notes opened by `ui_open`.
fn open_notes(case: &str, at: &mut (i32, i32)) -> Result<(), &'static str> {
    threads::spawn("terminal", terminal::run, 0)?;
    terminal_up(case)?;
    if !process::named("notes-window").is_empty() {
        return Err("notes-window ran before ui_open asked for it");
    }
    // "open notes"
    terminal_line(case, at)?;
    window_up(case, "notes-window")?;
    log!("{case}: ui_open started Notes and its window opened");
    Ok(())
}

pub fn agent_check() -> Result<(), &'static str> {
    const CASE: &str = "desk-agent";
    let mut at = START;
    open_notes(CASE, &mut at)?;
    // "search notes for milk": a view, then an act that asks.
    terminal_keys(CASE, &mut at)?;
    yes_on_the_card(CASE)?;
    log!("desk-agent: the agent opened Notes, read its view and typed in it after a yes");
    // "add a note saying buy milk": Notes' own action, through its window.
    terminal_keys(CASE, &mut at)?;
    let added = (0..WAIT_MS / COUNT_MS).any(|_| {
        threads::sleep_ms(COUNT_MS);
        ipc::call("notes-window", COUNT.as_bytes(), CALL_MS)
            .is_ok_and(|reply| String::from_utf8_lossy(&reply).contains("notes: 1,"))
    });
    if !added {
        log!("{CASE}: timed out waiting for notes_add to add the note");
        return Err("notes_add to add the note");
    }
    log!("desk-agent: Notes' notes_add, loaded from its window, added the note");
    Ok(())
}

pub fn takeover_check() -> Result<(), &'static str> {
    const CASE: &str = "desk-takeover";
    let mut at = START;
    open_notes(CASE, &mut at)?;
    // "switch to notes": Notes takes the focus and the outline.
    terminal_line(CASE, &mut at)?;
    wait(CASE, "the focus to leave the terminal", || !input::leased())?;
    // A key typed in Notes, the window the agent drives.
    log!("{CASE}: ready for keys");
    printed(CASE, "desktop: the user took over")?;
    if input::leased() {
        return Err("desk-takeover: the key went to the terminal, not Notes");
    }
    log!("desk-takeover: a key in the window the agent drove stopped it");
    Ok(())
}

pub fn reopen_check() -> Result<(), &'static str> {
    const CASE: &str = "desk-reopen";
    let mut at = START;
    open_notes(CASE, &mut at)?;
    // Notes, just opened, is in front: its close control hides it.
    click(&mut at, NOTES_CLOSE);
    printed(CASE, "comphost: window 1 hidden until it is shown")?;
    log!("{CASE}: Notes' window was closed from its control");
    // "open notes" again: `ui_open` finds no window and asks the running app
    // to show it (`kai-show 1`), which APP_CALL used to refuse.
    terminal_line(CASE, &mut at)?;
    // A show of our own finds it open; had the shell's failed, this one
    // would bring the window back and answer `ok shown`.
    let again = ipc::call("notes-window", kabi::live::SHOW.as_bytes(), CALL_MS)
        .map(|reply| String::from_utf8_lossy(&reply).into_owned())
        .map_err(|_| "desk-reopen: notes-window did not reply")?;
    log!("{CASE}: a show after the second open answered {again}");
    if !again.contains("its window is open") {
        return Err("desk-reopen: the second open did not show Notes' window");
    }
    log!("desk-reopen: Notes closed from its control opened again");
    Ok(())
}
