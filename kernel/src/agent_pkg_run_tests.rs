//! `agent-pkg-run` (row P3): a packaged agent runs in comphost under the badge
//! the shell's roster minted, and the effect it asks for outside its
//! manifest's `actions` is refused at the one door, before any tier.
//!
//! The plan is `pkg` (with `test.boot`), llm, `cc`, the shell (with
//! `test.agent=agentfix.kpkg` and its route to `pkg`) and the agent's line
//! (`agent=pkg`, comphost's `agent` word). The kernel passes the `test.` words
//! on because this is a test boot. Once `pkg` is ready this writes the test
//! image's agent package into `/home/user`; the shell then installs it
//! (roster, `agent-add`, `install-agent`), `pkg` adds and runs it, and the
//! agent's `process_stop` comes to the shell as `agent-step effect`, which
//! the door refuses. The serial lines (xtask's case) show the refusal reach
//! the agent, and no card, ask or stop.

use crate::agent_desk_tests::printed;
use crate::files_tests::ask;
use crate::pkg_tests::{Step, wait_for};
use crate::{ipc, log, threads};
use alloc::format;
use alloc::string::String;
use fsproto::{How, Reply, Request};
use kabi::handle::Rights;

/// The agent's plan line: a package's comphost, its badge given at run.
/// Its `netdest=` and `net_mib=` are the ceiling its manifest's `net` line is
/// held within (P5 task 14, `agent-net-budget`).
pub const AGENT: &str = "agentfix program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg netdest=proto:tcp,ports:443+8443,hosts:kai.test+example.org net_mib=64 pages=8192 stack_pages=512 burst_ms=20000 agent";
/// Its package, as the test image carries it and `/home/user` then holds it.
const PACKAGE: &str = "agentfix.kpkg";
const BOOT_FILE: &str = "test/agentfix.kpkg";
const UP_MS: u64 = 180_000;
const POLL_MS: u64 = 100;
const CASE: &str = "agent-pkg-run";
/// agentfix's last line, once a fetch was refused for good.
pub const LAST_LINE: &str = "agentfix: refused after ";

/// How long a Kai line may take: its turn, and the rows it asks the apps for.
const TURN_MS: u64 = 30_000;

pub fn plan() -> String {
    plan_with(AGENT)
}

/// [`plan`] with `agent` as the agent's line.
pub fn plan_with(agent: &str) -> String {
    let shell = format!("{} test.agent={PACKAGE}", kabi::plan::SHELL_BUILD);
    format!(
        "{} test.boot\n{}\n{}\n{}\n{agent}",
        crate::pkg_tests::plan(Step::Image),
        crate::llm::plan_line(),
        kabi::plan::CC,
        kabi::plan::with_updated(&shell, kabi::plan::ON_DEMAND)
    )
}

pub fn check() -> Result<(), &'static str> {
    // Its effect refused, then every fetch: it has no network here.
    started(LAST_LINE)?;
    kai_turns()
}

/// agentfix written, installed and started, until it printed `line`
/// (`agent-net-fetch` runs this alone: its agent's slow request must still be
/// in flight after it, within `fetch`'s 30 s).
pub fn started(line: &'static str) -> Result<(), &'static str> {
    written()?;
    let mut up = false;
    for _ in 0..UP_MS / POLL_MS {
        if running("agentfix") {
            up = true;
            break;
        }
        threads::sleep_ms(POLL_MS);
    }
    if !up {
        return Err("agent-pkg-run: the agent did not start");
    }
    log!("agent-pkg-run: agentfix runs in comphost under its badge");
    printed(CASE, line)
}

fn kai_turns() -> Result<(), &'static str> {
    // Two Kai turns with the agent running: the shell asks it for its rows, and
    // comphost's agent mode answers at once. A reply that waited out its call
    // timeout would be logged by the supervisor, which the case forbids.
    for line in ["show me the cpus", "how much memory is free"] {
        let reply = ipc::call("shell", line.as_bytes(), TURN_MS)
            .map_err(|_| "agent-pkg-run: the shell gave no reply to a Kai line")?;
        log!(
            "agent-pkg-run: a Kai line with agentfix running got {} bytes",
            reply.len()
        );
    }
    Ok(())
}

/// Once `pkg` is ready, the test image's agent package written into
/// `/home/user`, where the shell's test install finds it.
pub fn written() -> Result<(), &'static str> {
    wait_for(&format!("case/{}.done", Step::Image.name()))
        .map_err(|_| "agent-pkg-run: pkg did not finish its image step")?;
    threads::sleep_ms(crate::cc_build_tests::SYNC_MS);
    let package = crate::bootfiles::find(BOOT_FILE)
        .ok_or("agent-pkg-run: this image carries no test agent package")?;
    write_package(package)?;
    log!(
        "agent-pkg-run: wrote /home/user/{PACKAGE}, {} bytes",
        package.len()
    );
    Ok(())
}

/// Whether a process named `name` is live.
pub fn running(name: &str) -> bool {
    let mut found = false;
    crate::process::services(|_, service| found |= service.as_str() == name);
    found
}

/// `/home/user/agentfix.kpkg` holding `bytes`, in one action.
fn write_package(bytes: &[u8]) -> Result<(), &'static str> {
    let home = kabi::fs::HOME_USER;
    let done = |reply: Reply| match reply {
        Reply::Done => Ok(()),
        _ => Err("agent-pkg-run: fs refused a request"),
    };
    done(ask(home, Request::Begin { action: 31 })?)?;
    let open = Request::Open {
        path: PACKAGE.into(),
        rights: (Rights::READ | Rights::WRITE).bits(),
        how: How::CreateFile,
    };
    let Reply::Opened(_, file) = ask(home, open)? else {
        return Err("agent-pkg-run: the package cannot be made");
    };
    for (at, chunk) in bytes.chunks(fsproto::MAX_DATA).enumerate() {
        let write = Request::Write {
            off: (at * fsproto::MAX_DATA) as u64,
            data: chunk.to_vec(),
        };
        done(ask(file, write)?)?;
    }
    match ask(home, Request::Commit)? {
        Reply::Committed { .. } => Ok(()),
        _ => Err("agent-pkg-run: the package did not commit"),
    }
}
