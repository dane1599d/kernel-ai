//! `test=app-build`, `test=app-build-again` and `test=app-build-deny` ("Kai
//! builds apps", end to end with the mock model): a typed line builds an app in
//! the background, its install card wakes the terminal by itself, and the
//! person's key on `desktop`'s card decides. The first two boot the shipped
//! plan, with no line of the case's own.
//!
//! 1. "build me an app called shopping": the mock model's act answer is
//!    `app_build("shopping", "a shopping list")` (`xtask/src/mock_llm/acts.rs`).
//!    llm runs the `c-app-1` round as a job on its server backend, so the line
//!    answers at once ("Building shopping"); the mock answers the round with
//!    the card's worked example (`xtask/src/mock_llm/app.rs`). Between lines
//!    the shell keeps it as `/home/user/apps/shopping/main.c`, `cc` builds
//!    0.0.1 (`local-next`), and the trial passes. Nothing is installed.
//! 2. The build's end leaves its install card waiting: the shell says so
//!    (CARD_READY), and the terminal, blocked at its prompt, takes it and posts
//!    it to `desktop`'s card: the card for `app_install("shopping", "0.0.1",
//!    ...)`. Packages are still generation 1.
//! 3. `app-build`: the host's `y` on the card (the case logs `ready for
//!    keys`) is the person's Allow. `pkg` installs the build's exact bytes from
//!    `local` as generation 2 and starts the app on the plan's `start=local`
//!    line, and its window, "Shopping", opens. `undo` puts packages back to
//!    generation 1, which ends the app; the source stays. `install it` opens
//!    that build's card again, and a second `y` installs it until the next
//!    `undo`. Then `cc build`
//!    fills the line with [`APPS`]: one named like a service of the system's
//!    and a fifth are each refused with what to do, and nothing of them runs.
//!    A new version of chess still fits: it runs in the old one's place, and
//!    `undo` runs the old one again, while snake, which was stopped, stays so.
//! 4. `app-build-again`, the next boot on that disk: the four start by
//!    themselves. `remove chess` ends chess, and `undo` starts it again.
//! 5. `app-build-deny`: the host's `n` is the person's Deny. Nothing starts,
//!    packages stay at generation 1, and the source stays. Its plan has the
//!    `start=local` line and none for the image's packages, which the
//!    repository signed: none of them starts on it.
//!
//! The host checks comphost's, `desktop`'s and `pkg`'s lines.

use crate::agent_desk_tests::{CARD_MS, DESK, window_up};
use crate::cc_build_tests::{BUILD_MS, SYNC_MS};
use crate::display::claim;
use crate::files_tests::ask;
use crate::pkg_tests::{Step, generation, wait_for};
use crate::{ask_box, ipc, log, process, terminal, threads};
use alloc::format;
use alloc::string::String;
use core::sync::atomic::{AtomicBool, Ordering};
use fsproto::{How, Reply, Request};
use kabi::handle::Rights;

/// The line, as the mock model answers it.
// No telling word in it: "a shopping list app" opens the build on Deny, since
// consent reads the noun "list" as asking to be told (#1214, held).
const LINE: &str = "build me an app called shopping";
const NAME: &str = "shopping";
/// As many apps as the `start=local` line takes, built after the undo.
const APPS: [&str; supervise::MAX_LOCAL] = ["chess", "snake", "dice", "sudoku"];
/// Two it refuses, each with the words that say what to do.
const REFUSED: [(&str, &str); 2] = [
    ("pkgs", "give the app another name"),
    ("puzzle", "remove one first"),
];
/// What the mock's source holds, read back at the end.
const SOURCE_MARK: &str = "const char TITLE[] = \"Shopping\";";
/// Longest wait for a step that is not a build: `desktop`, the card's answer,
/// the app's start or end, under TCG too.
const STEP_MS: u64 = 120_000;
/// After the Deny: how long nothing may start.
const QUIET_MS: u64 = 10_000;
const POLL_MS: u64 = 50;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boot {
    Allow,
    Again,
    Deny,
}

/// `app-build-deny`'s: `pkg`'s image step and `fs`, the model, `cc`, `desktop`
/// with its card, the line built apps run on, and the shell with `updated`
/// just before it, started on demand, with routes to `desktop` and `pkg`.
pub fn plan() -> String {
    format!(
        "{}\n{}\n{}\n{DESK}\n{}\n{}",
        crate::pkg_tests::plan(Step::Image),
        crate::llm::plan_line(),
        kabi::plan::CC,
        kabi::plan::system::LOCAL_APPS,
        kabi::plan::with_updated(kabi::plan::SHELL_DESK_BUILD, kabi::plan::ON_DEMAND),
    )
}

pub fn check(boot: Boot) -> Result<(), &'static str> {
    let case = match boot {
        Boot::Allow => "app-build",
        Boot::Again => return again("app-build-again"),
        Boot::Deny => "app-build-deny",
    };
    if boot == Boot::Allow {
        crate::default_tests::system_up()?;
    } else {
        wait_for(&format!("case/{}.done", Step::Image.name()))
            .map_err(|_| "app-build: pkg did not finish its image step")?;
        // The marker is durable once written, but `pkg` syncs it next, and an
        // action of the kernel's begun first would make that sync Busy.
        threads::sleep_ms(SYNC_MS);
    }
    threads::spawn("terminal", terminal::run, 0)?;
    until(case, "desktop to read its ask box", STEP_MS, || {
        claim::showing() && ask_box::alive()
    })?;
    until(case, "the shell", STEP_MS, || {
        ipc::server_of("shell").is_some()
    })?;
    build(case)?;
    if boot == Boot::Deny {
        return denied(case);
    }
    allowed(case)?;
    allowed_again(case)?;
    full(case)?;
    replaced(case)
}

/// The line, the build in the background, and its install card on
/// `desktop`, opened by itself; nothing is installed yet.
fn build(case: &str) -> Result<(), &'static str> {
    let started = line(case, LINE)?;
    if !started.contains(&format!("Building {NAME}:")) {
        log!("{case}: {LINE:?}: {started:?}");
        return Err("app-build: the line did not start building shopping");
    }
    log!("{case}: the line started building {NAME} in the background");
    until(
        case,
        "the terminal to take the install card",
        BUILD_MS,
        || terminal::cards_taken().0 == 1,
    )?;
    until(case, "the install card on desktop", STEP_MS, ask_box::shown)?;
    let question = ask_box::question().unwrap_or_default();
    if !question.contains(&format!("app_install(\"{NAME}\", \"0.0.1\", ")) {
        log!("{case}: the card asks {question:?}");
        return Err("app-build: the card is not shopping 0.0.1's install card");
    }
    if generation()? != 1 {
        return Err("app-build: a package was installed before the card was answered");
    }
    log!(
        "{case}: {NAME} 0.0.1 was built and tried, and its install card opened by itself on desktop; nothing is installed"
    );
    Ok(())
}

/// `y` on the card: `pkg` installs the app and starts it, and `undo` takes
/// it away while its source stays.
fn allowed(case: &str) -> Result<(), &'static str> {
    threads::sleep_ms(CARD_MS);
    // "y" on the card: the person's Allow.
    log!("{case}: ready for keys");
    until(case, "the card's answer", STEP_MS, || !ask_box::shown())?;
    until(case, "the app to run", STEP_MS, || {
        !process::named(NAME).is_empty()
    })?;
    // The host waits for its window's "shown at" and "opened at" lines, so
    // `undo` must not take the app away before it paints: under TCG comphost
    // takes seconds to load the app after its process starts.
    window_up(case, NAME)?;
    let installed = generation()?;
    if installed != 2 {
        log!("{case}: packages are generation {installed}");
        return Err("app-build: the Allow did not install generation 2");
    }
    log!("{case}: the Allow installed {NAME} 0.0.1 from local as generation 2, and it runs");
    let undone = line(case, "undo")?;
    if !undone.contains("packages back to generation 1") {
        log!("{case}: undo: {undone:?}");
        return Err("app-build: undo did not switch back to generation 1");
    }
    until(case, "the app to end", STEP_MS, || {
        process::named(NAME).is_empty()
    })?;
    source_stays(case)?;
    log!("{case}: undo removed {NAME}, and its source stays in /home/user/apps/{NAME}/");
    Ok(())
}

static ANSWERED: AtomicBool = AtomicBool::new(false);

/// Types `install it`, whose card is answered as the terminal has it answered.
fn install_it(_: usize) {
    terminal::shell_line_answered("install it");
    ANSWERED.store(true, Ordering::Release);
}

/// The undone build installs again, though `local` holds it already, and
/// `undo` takes it out again.
fn allowed_again(case: &str) -> Result<(), &'static str> {
    threads::spawn("install it", install_it, 0)?;
    until(case, "the second install card", STEP_MS, ask_box::shown)?;
    threads::sleep_ms(CARD_MS);
    // "y" on the card again.
    log!("{case}: ready for keys");
    until(case, "the second card's answer", STEP_MS, || {
        ANSWERED.load(Ordering::Acquire)
    })?;
    runs(case, NAME)?;
    let undone = line(case, "undo")?;
    if !undone.contains("packages back to generation ") {
        log!("{case}: undo: {undone:?}");
        return Err("app-build: undo did not take the second install out");
    }
    until(case, "the app to end again", STEP_MS, || {
        process::named(NAME).is_empty()
    })?;
    log!("{case}: install it put the undone {NAME} 0.0.1 back in, and undo took it out again");
    Ok(())
}

/// The line takes [`APPS`] and neither of [`REFUSED`].
fn full(case: &str) -> Result<(), &'static str> {
    let refused = REFUSED.map(|(name, _)| name);
    crate::cc_build_tests::write_sources(&[&APPS[..], &refused].concat())?;
    for name in APPS {
        let built = line(case, &format!("cc build {name}"))?;
        if !built.starts_with("ok ") || built.contains("did not start") {
            log!("{case}: cc build {name}: {built:?}");
            return Err("app-build: an app was not installed and started");
        }
        runs(case, name)?;
    }
    let before = generation()?;
    for (name, why) in REFUSED {
        let said = line(case, &format!("cc build {name}"))?;
        if !said.starts_with("err ") || !said.contains(why) {
            log!("{case}: cc build {name}: {said:?}");
            return Err("app-build: an app that may not run was not refused with why");
        }
        if generation()? != before || !process::named(name).is_empty() {
            return Err("app-build: a refused app was installed or runs");
        }
    }
    log!(
        "{case}: four built apps run, and a fifth and one named like pkg were refused with what to do"
    );
    Ok(())
}

/// A new version of an app takes the running one's place on the full line, and
/// `undo` gives it back, without opening an app the person stopped.
fn replaced(case: &str) -> Result<(), &'static str> {
    let up = crate::cc_build_tests::wait_up;
    let [name, stopped, ..] = APPS;
    crate::stop_tests::stop(stopped)?;
    until(case, "the stopped app to end", STEP_MS, || {
        process::named(stopped).is_empty()
    })?;
    up(name, "0.0.1")?;
    let built = line(case, &format!("cc build {name}"))?;
    if !built.starts_with(&format!("ok built {name} 0.0.2 (")) || built.contains("did not start") {
        log!("{case}: cc build {name} again: {built:?}");
        return Err("app-build: a new version of an app did not take its place");
    }
    up(name, "0.0.2")?;
    let undone = line(case, "undo")?;
    if !undone.contains("packages back to generation ") {
        log!("{case}: undo: {undone:?}");
        return Err("app-build: undo did not switch back to the version before");
    }
    up(name, "0.0.1")?;
    if !process::named(stopped).is_empty() {
        return Err("app-build: a build or its undo opened an app the person stopped");
    }
    log!(
        "{case}: {name} 0.0.2 ran in 0.0.1's place, undo ran 0.0.1 again, and {stopped}, stopped, stayed closed"
    );
    Ok(())
}

/// The next boot, on [`replaced`]'s disk.
fn again(case: &str) -> Result<(), &'static str> {
    until(case, "the shell", STEP_MS, || {
        ipc::server_of("shell").is_some()
    })?;
    for name in APPS {
        runs(case, name)?;
    }
    log!("{case}: the four apps installed before the reboot run again");
    let name = APPS[0];
    let removed = line(case, &format!("remove {name}"))?;
    if !removed.starts_with(&format!("ok Removed {name}: it is closed")) {
        log!("{case}: remove {name}: {removed:?}");
        return Err("app-build: remove did not take the app out");
    }
    until(case, "the removed app to end", STEP_MS, || {
        process::named(name).is_empty()
    })?;
    let undone = line(case, "undo")?;
    if !undone.contains("packages back to generation ") {
        log!("{case}: undo: {undone:?}");
        return Err("app-build: undo did not bring the removed app back");
    }
    runs(case, name)?;
    log!("{case}: remove ended {name}, and undo started it again");
    Ok(())
}

/// Waits until built app `name` serves.
fn runs(case: &str, name: &str) -> Result<(), &'static str> {
    until(case, "a built app to serve", STEP_MS, || {
        ipc::server_of(name).is_some()
    })
}

/// `n` on the card: nothing starts, and packages stay at generation 1.
fn denied(case: &str) -> Result<(), &'static str> {
    threads::sleep_ms(CARD_MS);
    // "n" on the card: the person's Deny.
    log!("{case}: ready for keys");
    until(case, "the card's answer", STEP_MS, || !ask_box::shown())?;
    for _ in 0..QUIET_MS / POLL_MS {
        if !process::named(NAME).is_empty() {
            return Err("app-build: the app runs after a Deny");
        }
        threads::sleep_ms(POLL_MS);
    }
    let current = generation()?;
    if current != 1 {
        log!("{case}: packages are generation {current}");
        return Err("app-build: the Deny installed a package");
    }
    source_stays(case)?;
    log!(
        "{case}: the Deny installed nothing: packages are still generation 1, and {NAME}'s source stays in /home/user/apps/{NAME}/"
    );
    Ok(())
}

/// Waits up to `ms` for `done`.
fn until(
    case: &str,
    what: &'static str,
    ms: u64,
    mut done: impl FnMut() -> bool,
) -> Result<(), &'static str> {
    for _ in 0..ms / POLL_MS {
        if done() {
            return Ok(());
        }
        threads::sleep_ms(POLL_MS);
    }
    log!("{case}: timed out waiting for {what}");
    Err(what)
}

/// `text` sent to the shell as the terminal sends it: the reply.
fn line(case: &str, text: &str) -> Result<String, &'static str> {
    let reply = ipc::call("shell", text.as_bytes(), BUILD_MS).map_err(|error| {
        log!("{case}: no reply to {text:?}: {error:?}");
        "app-build: a line got no reply"
    })?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

/// `/home/user/apps/shopping/main.c`, read as `fs`'s kernel client, still
/// holds what the model wrote.
fn source_stays(case: &str) -> Result<(), &'static str> {
    let open = Request::Open {
        path: format!("apps/{NAME}/main.c"),
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    let Reply::Opened(_, file) = ask(kabi::fs::HOME_USER, open)? else {
        return Err("app-build: the app's source is gone");
    };
    let source = match ask(file, Request::Read { off: 0, len: 4096 })? {
        Reply::Data(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        _ => return Err("app-build: the app's source cannot be read"),
    };
    if !source.contains(SOURCE_MARK) {
        log!("{case}: main.c holds {source:?}");
        return Err("app-build: the app's source is not what the model wrote");
    }
    Ok(())
}
