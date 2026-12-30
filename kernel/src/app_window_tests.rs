//! The cases for the P4 apps that are components (`test=ui-monitor`, and the
//! other apps' as they come): each boots the app's plan line on the desktop,
//! lets it open its window (and, for the Monitor, be given its first sample), and
//! presses the window's close control, as `ui-window` does for Notes. What each
//! step did shows in comphost's and `desktop`'s log lines, which the case in
//! `xtask/src/cases/apps.rs` expects.
//!
//! `ui-monitor`: comphost runs `monitor-window` with a route to `desktop` for its
//! window and one to `llm` for `health`; the app, granted `kai:system` by its name
//! in the plan line, opens its window and asks for a sample, and comphost reads
//! `METRICS` and gives it one (it says so once in its log).
//!
//! `ui-models`: comphost runs `models-window` with a route to `desktop` for its
//! window and one to `updated`, which this boot starts at boot on `kai-data`;
//! the app, granted `kai:models` by its name, opens its window and asks for the
//! list, and comphost gives it `updated`'s (it says so once in its log).

use crate::agent_desk_tests::{printed, window_up};
use crate::ui_tests::DESK;
use crate::ui_tests::report;
use crate::{log, threads};
use alloc::format;
use alloc::string::String;

/// The plan lines `test=ui-monitor` adds, after the `llm` line every case has:
/// `desktop` first, as the app's route to it must be listed before it.
pub fn monitor_plan() -> String {
    format!(
        "desktop caps=display+input+serve pages=8192 stack_pages=512\n{}",
        kabi::plan::MONITOR_WINDOW
    )
}

/// The plan lines `test=ui-files` adds: `desktop`, then the Files app with its
/// route to it. No shell runs, so the listing the app asks for waits unanswered;
/// the case shows the window, not the files in it.
pub fn files_plan() -> String {
    format!(
        "desktop caps=display+input+serve pages=8192 stack_pages=512\n{}",
        kabi::plan::FILES_WINDOW
    )
}

/// The plan lines `test=ui-models` adds after the shell, whose `updated` is
/// planned just before it: `desktop` first, then the app, whose routes are
/// `desktop` and `updated`.
pub fn models_plan() -> String {
    format!(
        "desktop caps=display+input+serve pages=8192 stack_pages=512\n{}",
        kabi::plan::MODELS_WINDOW
    )
}

/// Where `desktop` starts the pointer: the middle of 1280x800.
const START: (i32, i32) = DESK.screen_centre();
/// An app window's close control: the window is at the first cascade spot, as
/// `ui-window` finds Notes'. A wider app has it further right.
const fn close_at(content_width: i32) -> (i32, i32) {
    DESK.close(0, content_width + 2 * deskgeom::FRAME)
}

/// Waits for `process_name`'s window to open, and for what comphost says of the
/// data the app was `given` if it gets any, and presses the close control of the
/// window, `content_width` px wide. `done` is what it logs.
fn window_check(
    case: &str,
    process_name: &str,
    content_width: i32,
    given: Option<&'static str>,
    done: &'static str,
) -> Result<(), &'static str> {
    window_up(case, process_name)?;
    if let Some(given) = given {
        printed(case, given)?;
    }
    let close = close_at(content_width);
    report(close.0 - START.0, close.1 - START.1, 0);
    report(0, 0, 1);
    report(0, 0, 0);
    threads::sleep_ms(2_000);
    log!("{done}");
    Ok(())
}

pub fn monitor_check() -> Result<(), &'static str> {
    window_check(
        "ui-monitor",
        "monitor-window",
        640,
        Some("comphost: the first system sample reached the monitor"),
        "ui-monitor: the Monitor's window was shown, and its close control pressed",
    )
}

pub fn files_check() -> Result<(), &'static str> {
    window_check(
        "ui-files",
        "files-window",
        720,
        None,
        "ui-files: the Files window was shown, and its close control pressed",
    )
}

pub fn models_check() -> Result<(), &'static str> {
    window_check(
        "ui-models",
        "models-window",
        640,
        Some("comphost: the first model list reached the window"),
        "ui-models: the model manager's window was shown, and its close control pressed",
    )
}
