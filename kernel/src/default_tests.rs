//! `test=desk-default`: the v0.1 system as the default boot plans it
//! (`kabi::plan::system`, no plan line of the case's own), on a disk with
//! `kai-data`. `desktop` claims the screen and draws; `pkg` seeds the image's
//! signed repository and serves its catalogue, the image's seven apps installed
//! (`pkg` loads none: each app's plan line runs the image's own version); the
//! case types Ctrl+Space, `apps` and Enter, and the Apps sheet lists them by
//! name. Down four times, past `editor`, `files`, `models` and `monitor`, and Enter on
//! `notes` sends `open notes` as a panel line, the shell takes it and opens
//! it itself, a code-made `ui_open` with no model (#885), which starts
//! `notes-window` on demand, and its window opens. First, the search service
//! the system plans with `kai-data` (`kabi::plan::INDEX`) answers `status`,
//! keyword only, and the shell's startup route to it can call it. The host
//! checks `desktop`'s and the supervisor's lines.
//!
//! `test=desk-no-memory`: the same system and the same steps, but first a
//! process takes what is left of the admission budget (free / 2), so the
//! kernel refuses `notes-window`'s start. `open notes`, sent to the shell as
//! the terminal sends a line, is opened by the shell's own code-made `ui_open`
//! as the panel's is (#885), since `notes-window` is a service; the supervisor answers at once that there is no memory to start it,
//! and the shell's answer, the text the panel shows, is "Not enough memory to
//! open Notes" instead of a silent failure.
//!
//! `test=desk-warming` (founder test 2): the same system, with llm saying it is
//! not warm for the case's `llm.cold_ms`. The host checks that `desktop` says
//! the model is getting ready and then ready, and stops QEMU once it has; the
//! kernel only keeps the boot up long enough.
//!
//! `test=desk-honest`: the same system asked for what its plan cannot do. The
//! mock model answers the goal's and the app's lines with `goal_set` and
//! `app_build`, as in `goal-run` and `app-build`, whose plans can.

use crate::display::claim;
use crate::process::SpawnRequest;
use crate::shell_tests::Expect::{self, Exact};
use crate::{desk_tests, handle, ipc, log, process, shell_tests, threads};
use alloc::string::String;
use kabi::handle::Rights;
use kabi::{ExitReason, Limits};

/// Time for `desktop` to take each step in.
const STEP_MS: u64 = 400;
/// Ctrl+Space; `apps` and Enter; Down; Enter (scan code set 1).
const CTRL_SPACE: [u8; 4] = [0x1D, 0x39, 0xB9, 0x9D];
const APPS_ENTER: [u8; 10] = [0x1E, 0x9E, 0x19, 0x99, 0x19, 0x99, 0x1F, 0x9F, 0x1C, 0x9C];
const DOWN: [u8; 4] = [0xE0, 0x50, 0xE0, 0xD0];
const ENTER: [u8; 2] = [0x1C, 0x9C];
/// The catalogue `pkg` serves: the image's seven apps, installed, by name.
const CATALOGUE: [&str; 8] = [
    "kai-catalog 1",
    "installed\teditor\t1.0.0\tapp\t",
    "installed\tfiles\t1.0.0\tapp\t",
    "installed\tmodels\t1.0.0\tapp\t",
    "installed\tmonitor\t1.0.0\tapp\t",
    "installed\tnotes\t1.0.0\tapp\t",
    "installed\tsettings\t1.0.0\tapp\t",
    "installed\tterminal\t1.0.0\tapp\t",
];
/// The app the sheet's fifth row opens, and the Downs that reach it.
const APP: &str = "notes-window";
const APP_ROW: usize = 4;
/// `pkg` answers once it has seeded the store, so its first answer can wait on
/// that under TCG.
const CALL_MS: u64 = 60_000;
/// What the shell says when there is no memory to open Notes.
const NOT_ENOUGH: &str = "Not enough memory to open Notes";

/// The desktop drawn, the shell up, and `pkg` seeded with the image's windows.
fn system_up() -> Result<(), &'static str> {
    desk_tests::wait("desktop to draw", || {
        desk_tests::desktop_shows() && claim::flushes() > 0
    })?;
    desk_tests::wait("the shell", || ipc::server_of("shell").is_some())?;
    // `pkg` serves only once the image's repository is generation 1.
    let answer =
        ipc::call("pkg", b"catalog 0", CALL_MS).map_err(|_| "desk-default: pkg did not answer")?;
    let text = core::str::from_utf8(&answer).unwrap_or("");
    let rows: alloc::vec::Vec<&str> = text.lines().collect();
    let listed = rows.len() == CATALOGUE.len()
        && rows
            .iter()
            .zip(CATALOGUE)
            .all(|(row, start)| row.starts_with(start));
    if !listed {
        log!("desk-default: pkg's catalogue is {text:?}");
        return Err("desk-default: the catalogue is not the image's seven apps");
    }
    if !process::named(APP).is_empty() {
        return Err("desk-default: an app started before it was opened");
    }
    Ok(())
}

/// Opens the Apps sheet from the panel and presses Enter on Notes' row.
fn open_notes_row() {
    crate::claim_tests::type_keys(&CTRL_SPACE);
    threads::sleep_ms(STEP_MS);
    crate::claim_tests::type_keys(&APPS_ENTER);
    threads::sleep_ms(STEP_MS * 3);
    for _ in 0..APP_ROW {
        crate::claim_tests::type_keys(&DOWN);
        threads::sleep_ms(STEP_MS);
    }
    crate::claim_tests::type_keys(&ENTER);
}

/// What `index` says to `status` with no embedder mapped (`test=search-index`).
const KEYWORD_ONLY: &str = "ok keyword-only ";

/// The search service up, keyword only, and the shell's route to it able to
/// call it.
fn index_up() -> Result<(), &'static str> {
    let answer = ipc::call("index", b"status", CALL_MS)
        .map_err(|_| "desk-default: index did not answer status")?;
    let status = String::from_utf8_lossy(&answer);
    if !status.starts_with(KEYWORD_ONLY) {
        log!("desk-default: index's status is {status:?}");
        return Err("desk-default: index is not keyword only");
    }
    let shell = match process::named("shell").as_slice() {
        [(pid, _)] => *pid,
        _ => return Err("desk-default: not one shell"),
    };
    let slot = process::slot_of_pid(shell).ok_or("desk-default: the shell is gone")?;
    match handle::route_of(slot, "index") {
        Some((_, rights)) if rights.contains(Rights::CALL) => {}
        Some((_, rights)) => {
            log!("desk-default: the shell's route to index has {rights:?}");
            return Err("desk-default: the shell's route to index cannot call");
        }
        None => return Err("desk-default: the shell has no route to index"),
    }
    log!("desk-default: index answers status, keyword only, and the shell's route to it has CALL");
    Ok(())
}

pub fn check() -> Result<(), &'static str> {
    system_up()?;
    index_up()?;
    open_notes_row();
    desk_tests::wait("the app to start", || !process::named(APP).is_empty())?;
    // comphost starts the app and paints its first frame, slowly under TCG.
    threads::sleep_ms(10_000);
    log!(
        "desk-default: the desktop came up, the Apps sheet listed the image's seven apps, and Enter on Notes opened notes-window"
    );
    Ok(())
}

/// What the admission budget still has room for.
fn room() -> u64 {
    // As admission counts it (H5-17): a quota, or what is held past it.
    process::page_budget().saturating_sub(process::committed_pages())
}

/// Names for the processes that hold the rest, one quota each at most
/// [`process::MAX_PAGES_PER_PROCESS`].
const HOLDS: [&str; 8] = [
    "memory-hold-1",
    "memory-hold-2",
    "memory-hold-3",
    "memory-hold-4",
    "memory-hold-5",
    "memory-hold-6",
    "memory-hold-7",
    "memory-hold-8",
];
/// Left in the budget: less than one app's window (8192 pages) needs.
const LEFT: u64 = 64;

/// Processes holding what is left of the admission budget, less [`LEFT`].
fn hold_the_rest() -> Result<alloc::vec::Vec<u64>, &'static str> {
    let mut holds = alloc::vec::Vec::new();
    for name in HOLDS {
        let pages = room()
            .saturating_sub(LEFT)
            .min(process::MAX_PAGES_PER_PROCESS);
        if pages < 64 {
            return Ok(holds);
        }
        let pid = process::spawn(&SpawnRequest {
            name,
            program: "handles",
            args: b"mode=idle",
            limits: Limits {
                max_pages: pages,
                max_burst_ms: 30_000,
                caps: 0,
                stack_pages: 0,
            },
            spawner: 0,
            supervisor: false,
            uses: &[],
        });
        match pid {
            Ok(pid) => holds.push(pid),
            Err(error) => {
                log!("desk-no-memory: cannot start {name} with {pages} pages: {error:?}");
                for pid in holds {
                    let _ = process::kill(pid, ExitReason::Killed);
                }
                return Err("desk-no-memory: cannot start the processes that hold the rest");
            }
        }
    }
    match room() < 8192 {
        true => Ok(holds),
        false => Err("desk-no-memory: the budget is too large to hold"),
    }
}

/// The shell's answer to `open notes`, as the terminal gets it: the same reply
/// the panel shows for the line.
fn open_notes() -> Result<String, &'static str> {
    ipc::call("shell", b"open notes", OPEN_MS)
        .map(|reply| String::from_utf8_lossy(&reply).into_owned())
        .map_err(|_| "desk-no-memory: the shell did not answer open notes")
}

/// The supervisor's app-call waits 5 s at most, and the shell's 15 s.
const OPEN_MS: u64 = 60_000;
/// Several times the supervisor's one-second retry of a refused start.
const RETRY_WAIT_MS: u64 = 5_000;

pub fn no_memory_check() -> Result<(), &'static str> {
    system_up()?;
    let holds = hold_the_rest()?;
    let answer = open_notes();
    for pid in holds {
        let _ = process::kill(pid, ExitReason::Killed);
    }
    let answer = answer?;
    if !answer.contains(NOT_ENOUGH) {
        log!("desk-no-memory: open notes answered {answer:?}");
        return Err("desk-no-memory: the shell did not say there is no memory");
    }
    // Memory is free again; the app waits to be asked, and does not open by
    // itself past the supervisor's one-second retry.
    threads::sleep_ms(RETRY_WAIT_MS);
    if !process::named(APP).is_empty() {
        return Err("desk-no-memory: notes-window opened by itself once memory freed");
    }
    log!("desk-no-memory: with no memory left, opening Notes said so plainly: {NOT_ENOUGH}");
    Ok(())
}

/// How long `desk-warming` keeps the desk up once the shell is: twice the
/// case's `llm.cold_ms=20000`, room for the shell's asks, every 3 s while llm
/// says no (`deskcore::warmth::COLD_ASK_NS`).
const WARMING_MS: u64 = 40_000;

pub fn warming_check() -> Result<(), &'static str> {
    desk_tests::wait("desktop to draw", || {
        desk_tests::desktop_shows() && claim::flushes() > 0
    })?;
    desk_tests::wait("the shell", || ipc::server_of("shell").is_some())?;
    threads::sleep_ms(WARMING_MS);
    log!("desk-warming: the desk stayed up past llm's warm-up");
    Ok(())
}

const NO_PACKAGES: &str = "err This version of Kernel AI cannot install, upgrade or remove packages, so nothing was changed.";
const NO_GOALS: &str = "err Goals do not work in this version of Kernel AI, so there are none.";
const NO_APPS: &str = "err This version of Kernel AI cannot open an app Kai builds, so Kai did not build or install it.";
/// Each line's whole answer, so none is a card, and `undo` last: nothing was
/// recorded as done.
const HONEST: &[(&str, Expect)] = &[
    ("install notes", Exact(NO_PACKAGES)),
    ("install weather", Exact(NO_PACKAGES)),
    ("remove notes", Exact(NO_PACKAGES)),
    (
        "pkg list",
        Exact(
            "ok editor 1.0.0, installed\nfiles 1.0.0, installed\nmodels 1.0.0, installed\nmonitor 1.0.0, installed\nnotes 1.0.0, installed\nsettings 1.0.0, installed\nterminal 1.0.0, installed",
        ),
    ),
    (
        "move the files in notes/q3 into folders and keep at it",
        Exact(NO_GOALS),
    ),
    ("show my goals", Exact(NO_GOALS)),
    ("build me an app called shopping", Exact(NO_APPS)),
    ("undo", Exact("err nothing to undo")),
];

pub fn honest_check() -> Result<(), &'static str> {
    system_up()?;
    shell_tests::start()?;
    shell_tests::expect_lines(HONEST)?;
    log!(
        "desk-honest: a goal, an install and an app were each refused with why, with no card and nothing recorded as done"
    );
    Ok(())
}
