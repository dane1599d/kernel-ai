//! Packaged agents from the shell's side (row P3): a test boot's install of
//! one, and keeping llm told of each.
//!
//! - **The test install** runs once, at start, only when the shell's plan
//!   line carries `test.agent=<file>`, a file beneath `/home/user`. The kernel
//!   passes a `test.` word on only in a test boot (`kabi::plan::test_args`),
//!   so a plan word alone opens nothing in a normal boot: both the plan and
//!   the kernel's flag must say so. Until P4's install ask, nothing else
//!   installs an agent.
//! - **The install** reads the package as hostile (`kaiagent::package::check`),
//!   puts its manifest on the roster, which mints the badge, tells llm
//!   (`agent-add`, which llm takes only on this route), and moves the package
//!   to `pkg` (`install-agent`, which `pkg` takes only from this process),
//!   which runs it under that badge.
//! - **At start** the roster file is reconciled with `pkg` (P4c-1,
//!   `Shell::reconcile_agents`), asked again every [`LLM_LOOK_NS`] until `pkg`
//!   answers; no agent installs before.
//! - **An llm that restarted** knows no packaged agent: when its pid changes,
//!   each live one's `agent-add` is sent again, in rising badge order, since
//!   llm refuses a badge below the highest it was given.

use crate::files;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use fsproto::{How, Reply, Request};
use kabi::handle::{Handle, Rights};
use shellcore::Shell;
use user::{println, sys};

/// The plan word that names the test install's package.
pub const TEST_AGENT: &str = "test.agent";
/// The most bytes an agent package may be: its component and a header.
const MAX_PACKAGE: usize = kabi::live::MAX_ARTIFACT + 64 * 1024;
/// How often the shell looks for an llm that restarted.
const LLM_LOOK_NS: u64 = 2_000_000_000;
const CALL_MS: u64 = 10_000;

/// llm's pid when it was last told, and when the shell last looked.
static LLM_PID: AtomicU64 = AtomicU64::new(0);
static LOOKED_NS: AtomicU64 = AtomicU64::new(0);
/// Whether an `agent-add` was not taken, and is to be sent again.
static UNTOLD: AtomicBool = AtomicBool::new(false);

/// Whether the test install is over (done, given up, or never asked for),
/// and when it was last tried.
static INSTALL_OVER: AtomicBool = AtomicBool::new(false);
static TRIED_NS: AtomicU64 = AtomicU64::new(0);
/// How long the test install looks for its package: the case writes it once
/// `pkg` is ready.
const INSTALL_FOR_NS: u64 = 600_000_000_000;

/// Installs the test boot's agent package, if the plan line names one: tried
/// again every [`LLM_LOOK_NS`] until it is there, for [`INSTALL_FOR_NS`].
pub fn test_install(shell: &mut Shell, files: &files::Files) {
    if INSTALL_OVER.load(Ordering::Relaxed) {
        return;
    }
    let args = user::args();
    let Some(path) = user::arg(&args, TEST_AGENT) else {
        INSTALL_OVER.store(true, Ordering::Relaxed);
        return;
    };
    let now = sys::time_ns();
    let tried = TRIED_NS.load(Ordering::Relaxed);
    if tried != 0 && now.saturating_sub(tried) < LLM_LOOK_NS {
        return;
    }
    TRIED_NS.store(now, Ordering::Relaxed);
    match install(shell, files, path) {
        Ok(said) => {
            INSTALL_OVER.store(true, Ordering::Relaxed);
            println!("agent: {said}");
        }
        Err(why) if now >= INSTALL_FOR_NS => {
            INSTALL_OVER.store(true, Ordering::Relaxed);
            println!("agent: {path} not installed: {why}");
        }
        Err(_) => {}
    }
}

fn install(shell: &mut Shell, files: &files::Files, path: &str) -> Result<String, String> {
    // The route first: a file opened is closed on every way out.
    let pkg = crate::pkg_route()?;
    let home = files.home_dir()?;
    let file = files::open(home, path, How::Existing, Rights::READ | Rights::TRANSFER)?;
    let read = read_bytes(file);
    let package = match read {
        Ok(package) => package,
        Err(why) => {
            files::close(file);
            return Err(why);
        }
    };
    let checked = match kaiagent::package::check(&package) {
        Ok(checked) => checked,
        Err(why) => {
            files::close(file);
            return Err(why);
        }
    };
    let name = checked.manifest.id.clone();
    let text = checked.manifest.format();
    // Saved first with its package's hash (P4a, P4c-1): a restarted shell
    // mints past it, and gives it its badge back only for that package.
    let id = match shell.install_agent(checked.manifest, kaipkg::sha256(&package)) {
        Ok(id) => id,
        Err(why) => {
            files::close(file);
            return Err(why);
        }
    };
    let badge = u64::from(id.badge());
    let added = tell_llm(badge, &text);
    // Not taken (llm busy or restarting): told again until it is.
    if added != "ok" {
        UNTOLD.store(true, Ordering::Relaxed);
    }
    LLM_PID.store(llm_pid().unwrap_or(0), Ordering::Relaxed);
    let request = format!("install-agent {name} badge={badge}");
    let mut reply = [0u8; 256];
    let sent = sys::call_h(
        pkg,
        request.as_bytes(),
        &mut reply,
        CALL_MS,
        &[file],
        &mut [],
    );
    let ran = match sent {
        Ok((len, _)) => String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned(),
        Err(e) => {
            files::close(file);
            format!("err pkg did not answer: {e:?}")
        }
    };
    // pkg did not run it: no agent is left on the roster for it.
    if !ran.starts_with("ok ") {
        if let Err(why) = shell.retire_agent(id) {
            println!("agent: {name} stays on the roster: {why}");
        }
        return Err(format!("pkg did not run {name}: {ran}"));
    }
    Ok(format!("{name} is badge {badge}; llm: {added}; pkg: {ran}"))
}

/// The whole of `file`, at most [`MAX_PACKAGE`] bytes.
fn read_bytes(file: Handle) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    loop {
        if bytes.len() > MAX_PACKAGE {
            return Err(String::from("the package is too large"));
        }
        let request = Request::Read {
            off: bytes.len() as u64,
            len: fsproto::MAX_DATA as u32,
        };
        match files::ask(file, request)?.0 {
            Reply::Data(data) if data.is_empty() => return Ok(bytes),
            Reply::Data(data) => {
                let short = data.len() < fsproto::MAX_DATA;
                bytes.extend_from_slice(&data);
                if short {
                    return Ok(bytes);
                }
            }
            other => return Err(files::unexpected(&other)),
        }
    }
}

/// Whether the start's reconcile is done, and when it was last tried.
static RECONCILED: AtomicBool = AtomicBool::new(false);
static RECONCILE_NS: AtomicU64 = AtomicU64::new(0);

/// The start's reconcile of the roster with `pkg`, tried every
/// [`LLM_LOOK_NS`] until `pkg` answers; then a retire's file write and llm
/// `agent-retire`, at the same pace, until each is done.
pub fn reconcile(shell: &mut Shell) {
    let now = sys::time_ns();
    let tried = RECONCILE_NS.load(Ordering::Relaxed);
    if tried != 0 && now.saturating_sub(tried) < LLM_LOOK_NS {
        return;
    }
    RECONCILE_NS.store(now, Ordering::Relaxed);
    // Once done, what a retire left undone is tried again at the same pace.
    match RECONCILED.load(Ordering::Relaxed) {
        true => shell.retry_badges(),
        false => RECONCILED.store(shell.reconcile_agents(), Ordering::Relaxed),
    }
}

/// `pkg`'s answer to one of the shell's agent requests, as long as one
/// message (`Host::agent_pkg`).
pub fn ask_pkg(request: &str) -> Result<Result<String, String>, String> {
    let mut reply = alloc::vec![0u8; kabi::MAX_MESSAGE];
    let len = sys::call_route(crate::pkg_route()?, request.as_bytes(), &mut reply, CALL_MS)
        .map_err(|e| format!("pkg did not answer: {e:?}"))?;
    let text = core::str::from_utf8(&reply[..len.min(reply.len())])
        .map_err(|_| String::from("pkg's answer is not text"))?;
    Ok(match text.strip_prefix("ok") {
        Some(rest) => Ok(String::from(rest.strip_prefix(' ').unwrap_or(rest))),
        None => Err(String::from(text.strip_prefix("err ").unwrap_or(text))),
    })
}

/// llm's answer to the shell's `agent-retire` (`Host::agent_llm`).
pub fn ask_llm(request: &str) -> Result<String, String> {
    let mut reply = [0u8; 256];
    let len = sys::call_route(crate::llm(), request.as_bytes(), &mut reply, CALL_MS)
        .map_err(|e| format!("llm did not answer: {e:?}"))?;
    Ok(String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned())
}

/// `agent-add <badge>` and its manifest on llm's route: llm's answer.
fn tell_llm(badge: u64, manifest: &str) -> String {
    let request = format!("agent-add {badge}\n{manifest}");
    let mut reply = [0u8; 256];
    match sys::call_route(crate::llm(), request.as_bytes(), &mut reply, CALL_MS) {
        Ok(len) => String::from_utf8_lossy(&reply[..len.min(reply.len())]).into_owned(),
        Err(e) => format!("no answer ({e:?})"),
    }
}

/// The running llm's pid, from the kernel's METRICS.
fn llm_pid() -> Option<u64> {
    let metrics = sys::metrics().ok()?;
    metrics
        .processes
        .iter()
        .take(metrics.process_count as usize)
        .find(|p| p.name() == "llm")
        .map(|p| p.pid)
}

/// Tells an llm that restarted of every live packaged agent again, in rising
/// badge order, at most every [`LLM_LOOK_NS`].
pub fn tell_restarted_llm(shell: &mut Shell) {
    let now = sys::time_ns();
    if now.saturating_sub(LOOKED_NS.load(Ordering::Relaxed)) < LLM_LOOK_NS {
        return;
    }
    LOOKED_NS.store(now, Ordering::Relaxed);
    // No packaged agent: nothing to tell, and no METRICS read.
    let agents = readds(shell);
    if agents.is_empty() {
        return;
    }
    let Some(pid) = llm_pid() else {
        return;
    };
    let told = LLM_PID.load(Ordering::Relaxed);
    if pid == told && !UNTOLD.load(Ordering::Relaxed) {
        return;
    }
    let mut all = true;
    for (badge, manifest) in &agents {
        let said = tell_llm(*badge, manifest);
        println!("agent: llm told of badge {badge} again: {said}");
        all &= said == "ok";
    }
    // Until llm takes every one, they are told again on a later look.
    UNTOLD.store(!all, Ordering::Relaxed);
    LLM_PID.store(pid, Ordering::Relaxed);
}

/// Each live packaged agent's badge and manifest, in rising badge order.
fn readds(shell: &mut Shell) -> Vec<(u64, String)> {
    shellcore::agentstep::packaged_in_order(shell.roster_mut())
}
