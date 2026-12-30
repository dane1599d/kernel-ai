//! `test=ui-window` (P3 task 9, ADR 0005 section 4): an app's `kai:ui` window
//! on the desktop. comphost runs `notes-window` with a route to `desktop`; the
//! app opens its window when it starts, comphost lays it out and paints it with
//! the real fonts and sends it over `kai-surface 1`, and `desktop` shows it at
//! the first cascade spot. The case then clicks the window's close control:
//! `desktop` asks, the app hears `close-requested` through `on-ui` and closes
//! the window, and comphost ends its toplevel. Each step shows in comphost's
//! and `desktop`'s log lines.

use crate::pointer::{self, Event, Motion, Source};
use crate::{log, threads};

/// The plan lines this case adds.
pub const PLAN: &str = "desktop caps=display+input+serve pages=8192 stack_pages=512\n\
     notes-window program=comphost caps=serve+component+call uses=desktop pages=8192 stack_pages=512 burst_ms=20000 version=1";
/// Time for `desktop` to take each step in.
const STEP_MS: u64 = 400;
/// The desk's points at the selftests' 1280x800 (deskgeom), so a layout change
/// moves every selftest's clicks with it.
pub(crate) const DESK: deskgeom::Points = deskgeom::points(1280, 800);

/// Opens the Kai pane and focuses its input, wherever the pointer is:
/// Ctrl+Space, as set 1 make and break codes. A click on the Kai corner
/// ([`deskgeom::Points::focus_kai`]) does the same.
pub(crate) fn focus_kai() {
    const CTRL_SPACE: [u8; 4] = [0x1D, 0x39, 0xB9, 0x9D];
    crate::claim_tests::type_keys(&CTRL_SPACE);
}
/// A 640 px wide app's frame: Notes' and most apps'.
pub(crate) const APP_FRAME_W: i32 = 640 + 2 * deskgeom::FRAME;
/// Where `desktop` starts the pointer: the middle of 1280x800.
const START: (i32, i32) = DESK.screen_centre();
/// The window's close control: its 640x420 content in a 642x454 frame at the
/// first cascade spot, 48,52, the control 17 px in from the frame's right end
/// and down from its top, as `desk-windows` finds Left's.
const CLOSE: (i32, i32) = DESK.close(0, APP_FRAME_W);

/// A USB-style relative report with `buttons` held.
pub(crate) fn report(dx: i32, dy: i32, buttons: u8) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        pointer::push(Event {
            source: Source::UsbMouse,
            motion: Motion::Relative { dx, dy },
            buttons,
            wheel: 0,
        });
        crate::input::wake_pending();
    });
    threads::sleep_ms(STEP_MS);
}

pub fn check() -> Result<(), &'static str> {
    crate::agent_desk_tests::window_up("ui-window", "notes-window")?;
    report(CLOSE.0 - START.0, CLOSE.1 - START.1, 0);
    report(0, 0, 1);
    report(0, 0, 0);
    threads::sleep_ms(2_000);
    log!("ui-window: Notes opened its window and pressed its close control");
    Ok(())
}
