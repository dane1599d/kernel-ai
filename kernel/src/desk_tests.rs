//! `test=desk-windows` (P3 task 6, ADR 0005): windows open, move and close.
//! `deskdemo` opens "Left" and "Right" through `kai-surface 1`; the case moves
//! the pointer to Left's title bar, presses, drags 200 px and lets go (Left
//! rises, takes focus and moves), then clicks Left's close control (`deskdemo`
//! destroys it and `desktop` closes it). Each step shows in `desktop`'s and
//! `deskdemo`'s log lines, which the host checks against `deskcore`'s
//! cascade: the first window's frame at 48,52, the second's at 80,84, each
//! 302x234 for 300x200 of content, on a 1280x800 screen.
//!
//! `test=desk-boot` (P3 task 6's exit case): `desktop` alone claims the screen
//! and draws the empty desk and the taskbar; once it has drawn and kept still
//! for a second the host takes a screendump, whose digest must be the golden
//! one (`deskcore::paint`'s host test paints the same), and presses Enter.

use crate::display::claim;
use crate::pointer::{self, Event, Motion, Source};
use crate::ui_tests::DESK;
use crate::{console, hpet, input, log, process, threads};

/// The plan lines this case adds.
pub const PLAN: &str = "desktop caps=display+input+serve+ask pages=8192 stack_pages=512\n\
     deskdemo uses=desktop caps=call";
/// The plan line `test=desk-boot` adds: the desktop, no client.
pub const BOOT_PLAN: &str = "desktop caps=display+input+serve+ask pages=8192 stack_pages=512";
const WAIT_MS: u64 = 60_000;
/// How long the screen must go without a flush before the screendump.
const STILL_MS: u64 = 1_000;
/// The longest a line at the console may take while `desktop` is off the screen:
/// one call the shell gives up on takes 5 s.
const CONSOLE_LINE_MS: u64 = 3_000;
/// Time for `desktop` to take each step in.
const STEP_MS: u64 = 400;
/// Where `desktop` starts the pointer: the middle of 1280x800.
const START: (i32, i32) = DESK.screen_centre();
/// A point on Left's title bar, clear of Right.
const LEFT_TITLE: (i32, i32) = DESK.window_title(0, 102);
/// Left's close control once it has moved 200 px right: its 302 px frame
/// opened at the first cascade spot.
const LEFT_CLOSE: (i32, i32) = (DESK.close(0, 302).0 + 200, DESK.close(0, 302).1);

/// A left click at `at` on a screen whose points are `desk`: the pointer
/// pinned to the bottom-right corner, wherever it was, then moved there.
pub(crate) fn click_at(desk: &deskgeom::Points, at: (i32, i32)) {
    let (dx, dy) = desk.pin();
    report(dx, dy, 0);
    let from = desk.pinned();
    report(at.0 - from.0, at.1 - from.1, 0);
    report(0, 0, 1);
    report(0, 0, 0);
}

/// The Kai pane closed for real, at every size: Ctrl+Space opens it, or
/// keeps it open with the keys in its input, then a click on its close item
/// closes it. (Esc there only leaves the pane at 1280 and up.) `settle_ms`
/// after each step.
pub(crate) fn close_pane(settle_ms: u64) -> Result<(), &'static str> {
    const CTRL_SPACE: [u8; 4] = [0x1D, 0x39, 0xB9, 0x9D];
    let surface = crate::display::surface().ok_or("close_pane: no display")?;
    let px = |n: usize| i32::try_from(n).map_err(|_| "close_pane: the screen is too big");
    let (width_mm, _) = crate::display::size_mm();
    let (w, h) = deskgeom::scale::logical_size(px(surface.width)?, px(surface.height)?, width_mm);
    let desk = deskgeom::points(w, h);
    crate::claim_tests::type_keys(&CTRL_SPACE);
    threads::sleep_ms(settle_ms);
    click_at(&desk, desk.pane_close());
    threads::sleep_ms(settle_ms);
    Ok(())
}

/// A USB-style relative report with `buttons` held.
pub(crate) fn report(dx: i32, dy: i32, buttons: u8) {
    report_wheel(dx, dy, buttons, 0);
}

/// A USB-style relative report with `buttons` held and the wheel turned by
/// `wheel` detents (positive toward the person).
pub(crate) fn report_wheel(dx: i32, dy: i32, buttons: u8, wheel: i32) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        pointer::push(Event {
            source: Source::UsbMouse,
            motion: Motion::Relative { dx, dy },
            buttons,
            wheel,
        });
        crate::input::wake_pending();
    });
    threads::sleep_ms(STEP_MS);
}

pub(crate) fn wait(what: &'static str, mut done: impl FnMut() -> bool) -> Result<(), &'static str> {
    for _ in 0..WAIT_MS / 50 {
        if done() {
            return Ok(());
        }
        threads::sleep_ms(50);
    }
    log!("desk-windows: timed out waiting for {what}");
    Err(what)
}

pub fn check() -> Result<(), &'static str> {
    wait("desktop and deskdemo", || {
        let desktop = process::named("desktop").first().map(|&(pid, _)| pid);
        let shows = desktop.and_then(|pid| {
            process::with_table(|t| t.iter().position(|p| p.live() && p.pid == pid))
        });
        shows.is_some_and(claim::shows) && !process::named("deskdemo").is_empty()
    })?;
    if !console::suspended() {
        return Err("desk-windows: the console still paints over the desktop");
    }
    // deskdemo's windows open with its first call; give it time to make it.
    threads::sleep_ms(2_000);
    let mut at = START;
    let mut go = |to: (i32, i32), buttons: u8| {
        report(to.0 - at.0, to.1 - at.1, buttons);
        at = to;
    };
    go(LEFT_TITLE, 0);
    go(LEFT_TITLE, 1);
    go((LEFT_TITLE.0 + 200, LEFT_TITLE.1), 1);
    go((LEFT_TITLE.0 + 200, LEFT_TITLE.1), 0);
    go(LEFT_CLOSE, 0);
    go(LEFT_CLOSE, 1);
    go(LEFT_CLOSE, 0);
    threads::sleep_ms(1_000);
    log!("desk-windows: dragged Left 200 px and pressed its close control");
    Ok(())
}

/// `test=desk-restart` (P3 task 6): `desktop` killed while it shows. The
/// console takes the screen back at once, the supervisor starts `desktop`
/// again, and `deskdemo` opens its windows again on the new one from the pool
/// it kept, without restarting.
pub fn restart() -> Result<(), &'static str> {
    let desktop = || process::named("desktop").first().map(|&(pid, _)| pid);
    let shows = |pid: u64| {
        process::with_table(|t| t.iter().position(|p| p.live() && p.pid == pid))
            .is_some_and(claim::shows)
    };
    wait("desktop and deskdemo", || {
        desktop().is_some_and(shows) && !process::named("deskdemo").is_empty()
    })?;
    threads::sleep_ms(2_000);
    let (Some(first), Some(&(demo, _))) = (desktop(), process::named("deskdemo").first()) else {
        return Err("desk-restart: desktop or deskdemo is gone");
    };
    if process::kill(first, kabi::ExitReason::Killed).is_err() {
        return Err("desk-restart: cannot kill desktop");
    }
    // The console has the screen only until the supervisor's restart claims it
    // again, 50 ms on, which a 50 ms poll can miss; the host checks the
    // console's line ("its holder ended; the console has the screen").
    wait("the killed desktop to be gone", || desktop() != Some(first))?;
    wait("a new desktop to claim the screen", || {
        desktop().is_some_and(|pid| pid != first && shows(pid))
    })?;
    // deskdemo notices the new connection on its next poll.
    threads::sleep_ms(2_000);
    if process::named("deskdemo").first().map(|&(pid, _)| pid) != Some(demo) {
        return Err("desk-restart: deskdemo restarted instead of reconnecting");
    }
    log!("desk-restart: desktop was killed and came back, and deskdemo kept running");
    Ok(())
}

/// Whether `desktop` holds the screen.
pub(crate) fn desktop_shows() -> bool {
    let desktop = process::named("desktop").first().map(|&(pid, _)| pid);
    let slot = desktop
        .and_then(|pid| process::with_table(|t| t.iter().position(|p| p.live() && p.pid == pid)));
    slot.is_some_and(claim::shows)
}

pub fn boot_check() -> Result<(), &'static str> {
    wait("desktop to draw", || {
        desktop_shows() && claim::flushes() > 0
    })?;
    if !console::suspended() {
        return Err("desk-boot: the console still paints over the desktop");
    }
    let mut last = claim::flushes();
    let mut still = 0;
    wait("the screen to keep still", || {
        let now = claim::flushes();
        still = if now == last { still + 50 } else { 0 };
        last = now;
        still >= STILL_MS
    })?;
    let keys = input::keys();
    log!("desk-boot: desktop drew the desk; ready for keys (a screendump, then Enter)");
    wait("the screendump's Enter", || input::keys() > keys)?;
    log!("desk-boot: desktop booted to the desk and the screendump was taken");
    Ok(())
}

/// `test=desk-panel-shell` (P3 task 7): a line typed in the panel reaches the
/// shell, which takes it from `desktop` and reports what came of it; `desktop`
/// logs both, which the host checks. The shell calls `desktop`, never the other
/// way. Then the console takes the screen: `desktop` still answers the shell, so
/// a line there is answered at once.
pub fn panel_shell_check() -> Result<(), &'static str> {
    const CTRL_SPACE: [u8; 4] = [0x1D, 0x39, 0xB9, 0x9D];
    const HI_ENTER: [u8; 6] = [0x23, 0xA3, 0x17, 0x97, 0x1C, 0x9C];
    wait("desktop to draw", || {
        desktop_shows() && claim::flushes() > 0
    })?;
    wait("the shell", || crate::ipc::server_of("shell").is_some())?;
    crate::claim_tests::type_keys(&CTRL_SPACE);
    threads::sleep_ms(STEP_MS);
    crate::claim_tests::type_keys(&HI_ENTER);
    // The shell looks every 250 ms; the mock model's words for a greeting are
    // no call, so the panel shows the line refused.
    crate::agent_desk_tests::printed("desk-panel-shell", "desktop: the panel shows refused")?;
    log!("desk-panel-shell: typed \"hi\" in the panel");
    crate::claim_tests::type_keys(&crate::claim_tests::CTRL_ALT_F12);
    wait("the console to take the screen", || {
        !desktop_shows() && !console::suspended()
    })?;
    // Past the shell's 2 s wait, so it has begun asking `desktop` for work.
    threads::sleep_ms(3_000);
    let asked = hpet::nanos();
    let reply = crate::ipc::call("shell", b"1 + 1", 60_000);
    let ms = (hpet::nanos() - asked) / 1_000_000;
    if !reply.is_ok_and(|reply| reply.starts_with(b"ok 2")) {
        return Err("desk-panel-shell: the shell did not answer the console's line");
    }
    log!("desk-panel-shell: with the console on the screen a line was answered in {ms} ms");
    if ms >= CONSOLE_LINE_MS {
        return Err("desk-panel-shell: the console's line waited on desktop");
    }
    Ok(())
}

/// `test=desk-wheel` (Kai Desk PR 9): Ctrl+Space, "apps" and Enter open
/// Start on All apps (the image's own apps, with no `pkg` in this plan); the
/// pointer starts in the screen's middle, on Start; one wheel detent toward
/// the person moves its list a row, which `desktop` logs. The host checks it.
pub fn wheel_check() -> Result<(), &'static str> {
    const CTRL_SPACE: [u8; 4] = [0x1D, 0x39, 0xB9, 0x9D];
    // "apps", then Enter: make and break codes.
    const APPS_ENTER: [u8; 10] = [0x1E, 0x9E, 0x19, 0x99, 0x19, 0x99, 0x1F, 0x9F, 0x1C, 0x9C];
    wait("desktop to draw", || {
        desktop_shows() && claim::flushes() > 0
    })?;
    crate::claim_tests::type_keys(&CTRL_SPACE);
    threads::sleep_ms(STEP_MS);
    crate::claim_tests::type_keys(&APPS_ENTER);
    // Start asks `pkg` first, which this plan has not: the image's apps.
    threads::sleep_ms(2_000);
    report_wheel(0, 0, 0, 1);
    threads::sleep_ms(1_000);
    log!("desk-wheel: opened All apps and turned the wheel over Start");
    Ok(())
}

/// `test=desk-panel` (P3 task 7): Ctrl+Space focuses the AI panel from the
/// desk, and a line typed there is queued for the shell on Enter. `desktop`
/// logs the focus and the queued line's length, which the host checks.
pub fn panel_check() -> Result<(), &'static str> {
    // Ctrl and Space down and up, "hi", Enter: set 1 make and break codes.
    const CTRL_SPACE: [u8; 4] = [0x1D, 0x39, 0xB9, 0x9D];
    const HI_ENTER: [u8; 6] = [0x23, 0xA3, 0x17, 0x97, 0x1C, 0x9C];
    wait("desktop to draw", || {
        desktop_shows() && claim::flushes() > 0
    })?;
    crate::claim_tests::type_keys(&CTRL_SPACE);
    threads::sleep_ms(STEP_MS);
    crate::claim_tests::type_keys(&HI_ENTER);
    threads::sleep_ms(1_000);
    log!("desk-panel: typed Ctrl+Space, \"hi\" and Enter");
    Ok(())
}
