//! `test=app-files` (P4 task 5's exit case): the agent changes the person's files
//! and the Files window shows each state. The Files app runs on the desktop, its
//! effects answered by the shell, on a `kai-data` disk; the mock model answers
//! each request line with its call (`xtask/src/mock_llm/acts.rs`).
//!
//! The OS's own rows change the files, so their tiers and `undo` are the OS's: a
//! create, a move and a trash are all logged and undoable, so each runs at once and
//! asks nothing. The window is the app's, so the agent has it show the folder
//! (`files_reveal`, which lists the folder again) and asks it what it lists
//! (`files_select` answers only for a name the window lists):
//!
//! 1. "create notes.txt saying hello": the window lists `notes.txt`;
//! 2. "move notes.txt to plan.txt": it lists `plan.txt` and no longer `notes.txt`;
//! 3. `undo`: `notes.txt` is back, and `plan.txt` is not;
//! 4. "trash notes.txt": it lists neither;
//! 5. `undo`: `notes.txt` is back;
//! 6. "open the docs folder": a second folder, which the case made before the agent
//!    started (the agent has no row that makes one), and the window lists its
//!    `todo.txt` and not `notes.txt`; showing `notes.txt` again brings home back.
//!
//! The sixth step is a row that moves the folder shown (`files_open`): the host
//! refuses a read-only row that changes the app's checkpoint, so the folder is not in
//! the app's (see `apps/files-window`), and this step proves it on a boot.
//!
//! 7. "move notes.txt to plan.txt" and `undo` again, but now nobody asks the window
//!    to list the folder (no `files_reveal`): it lists `plan.txt`, then `notes.txt`
//!    again, on its own. The OS tells an app that lists files when they change (a
//!    notice, `kabi::live::NOTICE_FILES`), whoever changed them: the AI, the
//!    Terminal or an undo all go through the shell.
//! 8. a click on Open with `notes.txt` selected: the Editor, not running before, shows
//!    the file and takes the focus (`desktop`'s line, in the case's table).
//!
//! Each change is undone right after it: a plain `undo` reverts the newest live
//! entry and is an entry of its own, so `undo` again would redo it (ADR 0002 D7).
//! The shell's log (`log`) shows the move, the trash and each undo (`undo of #N`, N
//! the entry undone), asked right after each: it keeps its last 64 entries, and the
//! polling adds some.

use crate::agent_desk_tests::{START, click, printed, window_up};
use crate::app_editor_files_tests::showing_file;
use crate::files_tests::ask;
use crate::ui_tests::DESK as POINTS;
use crate::{app_editor_tests as editor, ipc, log, process, threads};
use alloc::format;
use alloc::string::String;
use fsproto::{How, Reply, Request};
use kabi::handle::Rights;

const NAME: &str = "files-window";
/// The Files window's Open button (`apps/files-ui`), the first in its row.
const OPEN: (i32, i32) = POINTS.content(0, 260, 398);

/// The plan lines this case adds, after the shell's `cc` and before the shell,
/// whose route to `desktop` (`SHELL_DESK_FILES`) the app's effects take: `desktop`
/// as the other agent cases run it, the Files app's own line, and the Editor's.
pub fn plan() -> String {
    format!(
        "{}\n{}\n{}",
        crate::agent_desk_tests::DESK,
        kabi::plan::FILES_WINDOW,
        kabi::plan::system::EDITOR_APP
    )
}

const CALL_MS: u64 = 60_000;
/// How long the window may take to show a change the agent asked for: the shell
/// runs the app's listing and the answer comes back through comphost.
const SHOW_MS: u64 = 120_000;
const POLL_MS: u64 = 1_000;

/// The requests the mock model answers (`xtask/src/mock_llm/acts.rs`).
const CREATE: &str = "create notes.txt saying hello";
const MOVE: &str = "move notes.txt to plan.txt";
const TRASH: &str = "trash notes.txt";
const SHOW: &str = "show notes.txt in the files app";
const PICK_NOTES: &str = "pick notes.txt in the files app";
const PICK_PLAN: &str = "pick plan.txt in the files app";
const OPEN_DOCS: &str = "open the docs folder in the files app";
const PICK_TODO: &str = "pick todo.txt in the files app";

/// The shell's raw reply to `line`.
fn reply_to(line: &str) -> Result<String, &'static str> {
    let reply = ipc::call("shell", line.as_bytes(), CALL_MS)
        .map_err(|_| "app-files: the shell did not reply")?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// Runs `line`, whose answer must be exactly `done`.
fn does(line: &str, done: &str) -> Result<(), &'static str> {
    let said = reply_to(line)?;
    if said != done {
        log!("app-files: {line:?} answered {said:?}, not {done:?}");
        return Err("app-files: a change did not run as it should");
    }
    log!("app-files: {line:?} answered {done:?}");
    Ok(())
}

/// The shell's log (`log`) has an entry with `needed` in it, and its number
/// (`#12 move notes.txt to plan.txt: ran`). It keeps only its last entries, and the
/// agent's polling adds some, so this is asked right after the change it shows.
fn logged(needed: &str) -> Result<u64, &'static str> {
    let history = reply_to("log")?;
    let number = history
        .lines()
        .rev()
        .find(|line| line.contains(needed))
        .and_then(|line| line.strip_prefix('#'))
        .and_then(|line| {
            let digits: String = line.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        });
    let Some(number) = number else {
        log!(
            "app-files: the log has no {needed:?}: {:?}",
            history.replace('\n', "; ")
        );
        return Err("app-files: the log does not show a change or its undo");
    };
    log!("app-files: the log shows {needed:?} as #{number}");
    Ok(number)
}

/// Whether the window lists the name `pick` selects: `files_select` is `ok` for a
/// name in the folder the window shows, and says there is none here for another.
/// Anything else is the app not answering, which no wait will mend.
fn lists(pick: &str) -> Result<bool, &'static str> {
    let said = reply_to(pick)?;
    if said.starts_with("ok ") && said.contains("Selected ") {
        return Ok(true);
    }
    if said.contains("There is no ") {
        return Ok(false);
    }
    log!("app-files: {pick:?} answered {said:?}");
    Err("app-files: the Files app did not answer a select")
}

/// Has the window list the folder again, then waits until it lists `notes` and
/// `plan` as given: the shell answers the listing the app asks for, so the window
/// takes a moment to show it.
fn shows(notes: bool, plan: bool, what: &'static str) -> Result<(), &'static str> {
    let said = reply_to(SHOW)?;
    if !(said.starts_with("ok ") && said.contains("Showing notes.txt")) {
        log!("app-files: {SHOW:?} answered {said:?}");
        return Err("app-files: the Files app did not show the folder");
    }
    waits(notes, plan, what)
}

/// Waits until the window lists `notes` and `plan` as given, asking it only what
/// it lists: a change nobody told the window of shows only if the OS did.
fn waits(notes: bool, plan: bool, what: &'static str) -> Result<(), &'static str> {
    for _ in 0..SHOW_MS / POLL_MS {
        if lists(PICK_NOTES)? == notes && lists(PICK_PLAN)? == plan {
            log!("app-files: the window lists {}", describe(notes, plan));
            return Ok(());
        }
        threads::sleep_ms(POLL_MS);
    }
    log!(
        "app-files: after {what} the window never listed {}",
        describe(notes, plan)
    );
    Err(what)
}

fn describe(notes: bool, plan: bool) -> &'static str {
    match (notes, plan) {
        (true, true) => "notes.txt and plan.txt",
        (true, false) => "notes.txt only",
        (false, true) => "plan.txt only",
        (false, false) => "neither file",
    }
}

/// `/home/user/docs/todo.txt`, in one action of the kernel's own: the agent has no
/// row that makes a folder.
fn make_docs() -> Result<(), &'static str> {
    let home = kabi::fs::HOME_USER;
    let done = |reply: Reply| match reply {
        Reply::Done => Ok(()),
        _ => Err("app-files: fs refused a request"),
    };
    done(ask(home, Request::Begin { action: 9_000 })?)?;
    let open = Request::Open {
        path: "docs".into(),
        rights: (Rights::READ | Rights::ENUMERATE).bits(),
        how: How::Mkdir,
    };
    if !matches!(ask(home, open)?, Reply::Opened(..)) {
        return Err("app-files: the docs folder cannot be made");
    }
    let open = Request::Open {
        path: "docs/todo.txt".into(),
        rights: (Rights::READ | Rights::WRITE).bits(),
        how: How::CreateFile,
    };
    let Reply::Opened(_, file) = ask(home, open)? else {
        return Err("app-files: docs/todo.txt cannot be made");
    };
    let write = Request::Write {
        off: 0,
        data: b"todo".to_vec(),
    };
    done(ask(file, write)?)?;
    match ask(home, Request::Commit)? {
        Reply::Committed { .. } => Ok(()),
        _ => Err("app-files: the docs folder did not commit"),
    }
}

/// The agent opens the second folder: the row moves the folder shown, which only a
/// row that is read-only and leaves the checkpoint alone may do. The window then
/// lists the folder's file and not the home folder's.
fn visits_docs() -> Result<(), &'static str> {
    let said = reply_to(OPEN_DOCS)?;
    if !(said.starts_with("ok ") && said.contains("Opening docs")) {
        log!("app-files: {OPEN_DOCS:?} answered {said:?}");
        return Err("app-files: the Files app did not open a second folder");
    }
    for _ in 0..SHOW_MS / POLL_MS {
        if lists(PICK_TODO)? && !lists(PICK_NOTES)? {
            log!("app-files: the window lists docs/todo.txt and not notes.txt");
            return Ok(());
        }
        threads::sleep_ms(POLL_MS);
    }
    Err("app-files: the window never listed the second folder")
}

/// A change made outside the window, then an undo of it, show in the window with
/// no `files_reveal`: the shell tells the OS's apps that list files when the
/// files change, and the window lists its folder again. Starts and ends with the
/// window at home listing `notes.txt` alone.
fn shows_without_being_asked() -> Result<(), &'static str> {
    does(
        MOVE,
        "ok Done: file notes.txt moved to plan.txt (was there). undo",
    )?;
    waits(
        false,
        true,
        "app-files: the window never listed the move on its own",
    )?;
    log!("app-files: after a move the window listed plan.txt on its own, with no files_reveal");
    does("undo", "ok Undone: files back as they were")?;
    waits(
        true,
        false,
        "app-files: the window never listed the undo on its own",
    )?;
    log!("app-files: after undo the window listed notes.txt on its own, with no files_reveal");
    Ok(())
}

/// A person's click on Open has the Editor, started for it, show the file.
fn opens_in_the_editor() -> Result<(), &'static str> {
    if !lists(PICK_NOTES)? || !process::named(editor::NAME).is_empty() {
        return Err("app-files: no notes.txt to open, or the Editor ran already");
    }
    click(&mut { START }, OPEN);
    window_up("app-files", editor::NAME)?;
    editor::until("the Editor to show notes.txt", SHOW_MS, |said| {
        showing_file(said, "notes.txt")
    })?;
    log!("app-files: a click on Open showed notes.txt in the Editor");
    Ok(())
}

pub fn check() -> Result<(), &'static str> {
    window_up("app-files", NAME)?;
    // Its first list of the home folder.
    printed("app-files", "files window: ticket 1 came back")?;
    make_docs()?;

    does(CREATE, "ok Done: file notes.txt created (was absent). undo")?;
    shows(
        true,
        false,
        "app-files: the window did not list the new file",
    )?;
    log!("app-files: the Files window lists the file the agent made");

    // A plain `undo` reverts the newest live entry, and is an entry of its own, so
    // a second `undo` would redo the first: each change is undone right after it.
    does(
        MOVE,
        "ok Done: file notes.txt moved to plan.txt (was there). undo",
    )?;
    let moved = logged("move notes.txt to plan.txt: ran")?;
    shows(
        false,
        true,
        "app-files: the window did not list the moved file",
    )?;
    log!("app-files: after the move the window lists plan.txt and no longer notes.txt");

    does("undo", "ok Undone: files back as they were")?;
    logged(&format!("undo of #{moved}"))?;
    shows(
        true,
        false,
        "app-files: the window did not list the moved-back file",
    )?;
    log!("app-files: undo put the move back, and the window lists notes.txt and not plan.txt");

    does(
        TRASH,
        "ok Done: file notes.txt in the trash (was there). undo",
    )?;
    let trashed = logged("trash notes.txt: ran")?;
    shows(
        false,
        false,
        "app-files: the window did not drop the trashed file",
    )?;
    log!("app-files: after the trash the window lists neither file");

    does("undo", "ok Undone: files back as they were")?;
    logged(&format!("undo of #{trashed}"))?;
    shows(
        true,
        false,
        "app-files: the window did not list the restored file",
    )?;

    visits_docs()?;
    shows(
        true,
        false,
        "app-files: the window did not come back to the home folder",
    )?;
    if lists(PICK_TODO)? {
        return Err("app-files: the window still lists the second folder's file");
    }
    log!("app-files: the window went to a second folder and came back to the home folder");
    shows_without_being_asked()?;
    opens_in_the_editor()?;
    log!(
        "app-files: the agent made, moved and trashed a file at once, the Files window showed each state and a second folder, and undo put each back; the log showed each change and each undo"
    );
    Ok(())
}
