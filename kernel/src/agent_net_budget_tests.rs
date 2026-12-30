//! `agent-net-budget` (P5 task 14): a packaged agent's manifest's `net` line
//! becomes its own `NetDest`, counted by the kernel at the manifest's bytes a
//! day, and the agent past them is refused by name.
//!
//! The boot is `agent-pkg-run`'s: the shell installs `agentfix`, whose
//! manifest says `net proto:tcp,ports:443,hosts:kai.test bytes/day=1m`, and
//! `pkg` tells the supervisor that network with its badge; the supervisor
//! passes it at SPAWN (ABI 1.8) and the kernel checks it again on its own plan
//! copy, under the line's wider `netdest=` and `net_mib=64`. Then:
//!
//! - agentfix holds one `NetDest`: the manifest's destination, not its line's,
//!   counted at 1 MiB a day under its own name;
//! - the kernel's plan copy refuses a wider network for its line, a shared
//!   suffix, and more bytes than the line's;
//! - a lookup counts against the day; with 100 bytes of the day left after
//!   one, an 8 KiB send on the agent's record is refused whole, and with
//!   none left a resolve and a connect are, each logged by the agent's name
//!   (`netcheck`'s `stream=agent-send` and `agent-connect`);
//! - ended, as a remove ends it, no handle names its record, and started
//!   again it counts on the same spent day.
//!
//! Here `netcheck` moves the bytes on a handle to the agent's record, which
//! counts on the agent's one meter, so each refusal is reached exactly: its
//! line gives its component no route to `fetch`. `agent-net-fetch`
//! (`kai:agent@0.1.1`) has the component spend its day itself.

use crate::net_tests::{netcheck, wait_for};
use crate::{handle, log, net, process, threads};
use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::{Kind, Rights};
use supervise::agentnet::{self, AgentNet};

/// agentfix's manifest's destination (`apps/agent-fixture/agent.manifest`).
const MANIFEST_DEST: &str = "proto:tcp,ports:443,hosts:kai.test";
/// What the day leaves for `stream=agent-send` after its lookup.
const LEFT: u64 = 100;
/// How long the supervisor has to start agentfix again.
const RESTART_MS: u64 = 60_000;
const POLL_MS: u64 = 100;

pub fn plan() -> String {
    crate::agent_pkg_run_tests::plan()
}

pub fn check() -> Result<(), &'static str> {
    crate::agent_pkg_run_tests::check()?;
    wait_for(|s| s.address.is_some())?;
    let (pid, object, rights) = agent_netdest()?;
    let want = netdest::Dest::parse(MANIFEST_DEST)
        .map_err(|_| "agent-net-budget: a bad test destination")?;
    if net::dest::dest(object) != Some(want) {
        return Err("agent-net-budget: agentfix's NetDest is not its manifest's");
    }
    let meter =
        net::dest::meter_of(object).ok_or("agent-net-budget: agentfix's NetDest is not counted")?;
    let budget = net::dest::with_meter(&meter, |m| m.budget());
    if meter.agent != "agentfix" || budget != netdest::meter::MIB {
        return Err("agent-net-budget: agentfix's day is not its manifest's 1 MiB under its name");
    }
    log!(
        "agent-net-budget: agentfix's NetDest is its manifest's {MANIFEST_DEST}, not its line's, counted at 1 MiB a day"
    );
    plan_copy_check()?;

    let today = net::dest::today();
    let before = LEFT + net::dest::RESOLVE_BYTES;
    net::dest::with_meter(&meter, |m| {
        m.try_send(m.budget() - m.used() - before, today)
    })
    .map_err(|_| "agent-net-budget: cannot spend agentfix's day")?;
    let entry = || captable::Entry::new(Kind::NetDest, rights, object);
    netcheck("agentnet-a", "stream=agent-send", Some(entry()))?;
    if net::dest::with_meter(&meter, |m| m.used()) != budget - LEFT {
        return Err("agent-net-budget: the lookup was not counted, or a refused send was");
    }
    net::dest::with_meter(&meter, |m| m.try_send(LEFT, today))
        .map_err(|_| "agent-net-budget: cannot spend the day's last bytes")?;
    netcheck("agentnet-b", "stream=agent-connect", Some(entry()))?;
    log!(
        "agent-net-budget: agentfix past its 1 MiB day was refused a send, a resolve and a connect, by name"
    );
    restart_check(pid, object, &meter)
}

/// agentfix's live process, and its one `NetDest`'s object and rights.
fn agent_netdest() -> Result<(u64, u64, Rights), &'static str> {
    let running = process::named("agentfix");
    let [(pid, _)] = running.as_slice() else {
        return Err("agent-net-budget: not one agentfix process");
    };
    let slot = process::slot_of_pid(*pid).ok_or("agent-net-budget: agentfix has no slot")?;
    let held: Vec<(u64, Rights)> = handle::with(slot, |h| {
        h.table
            .iter()
            .filter(|(_, e)| e.kind == Kind::NetDest)
            .map(|(_, e)| (e.object, e.rights))
            .collect()
    })
    .map_err(|_| "agent-net-budget: agentfix has no handle table")?;
    match held.as_slice() {
        [(object, rights)] => Ok((*pid, *object, *rights)),
        _ => Err("agent-net-budget: agentfix holds not one NetDest"),
    }
}

/// agentfix ended, as a remove ends it: no handle names its record any
/// more. Started again by the supervisor, it counts on the same spent day:
/// an agent that ends itself buys no fresh bytes.
fn restart_check(pid: u64, object: u64, meter: &net::dest::Meter) -> Result<(), &'static str> {
    process::kill(pid, kabi::ExitReason::Killed)
        .map_err(|_| "agent-net-budget: agentfix could not be ended")?;
    let mut again = None;
    for _ in 0..RESTART_MS / POLL_MS {
        threads::sleep_ms(POLL_MS);
        if let Some(found) = agent_netdest().ok().filter(|(p, ..)| *p != pid) {
            again = Some(found);
            break;
        }
    }
    if handle::names(Kind::NetDest, object) {
        return Err("agent-net-budget: a handle still names the ended agent's record");
    }
    log!("agent-net-budget: once agentfix ended, no handle named its NetDest's record");
    let (_, object, _) = again.ok_or("agent-net-budget: agentfix was not started again")?;
    let now =
        net::dest::meter_of(object).ok_or("agent-net-budget: the new NetDest is not counted")?;
    let today = net::dest::today();
    if !alloc::sync::Arc::ptr_eq(&now, meter) || net::dest::with_meter(&now, |m| m.has_room(today))
    {
        return Err("agent-net-budget: agentfix started again with a fresh day");
    }
    log!("agent-net-budget: agentfix started again counts on its spent day, not a fresh one");
    Ok(())
}

/// The kernel's own plan copy holds agentfix's line: a wider network, a
/// shared suffix and more bytes than the line's are refused, as a SPAWN that
/// passed them would be.
fn plan_copy_check() -> Result<(), &'static str> {
    let line = process::supervision::plan_grants("agentfix", "comphost")
        .map_err(|_| "agent-net-budget: no plan line for agentfix")?;
    let check = |dest, mib| {
        agentnet::check(
            AgentNet { dest, mib },
            line.agent_pkg,
            line.netdest.as_ref(),
            line.net_mib,
        )
    };
    if check(MANIFEST_DEST, 1).is_err() {
        return Err("agent-net-budget: the plan copy refuses agentfix's own network");
    }
    let refused = [
        check("proto:tcp,ports:443,hosts:elsewhere.test", 1),
        check("proto:tcp,ports:443,hosts:github.io", 1),
        check(MANIFEST_DEST, 65),
    ];
    if refused.iter().any(Result::is_ok) {
        return Err("agent-net-budget: the plan copy let a network past agentfix's line");
    }
    log!(
        "agent-net-budget: the kernel's plan copy refuses a wider host, a shared suffix and 65 MiB for agentfix's line"
    );
    Ok(())
}

/// `agent-net-wide`: agentfix's line whose `netdest=` does not cover its
/// manifest's `kai.test`.
pub const AGENT_WIDE: &str = "agentfix program=comphost caps=serve+component+call uses=llm+shell start=pkg agent=pkg netdest=proto:tcp,ports:443,hosts:example.org net_mib=64 pages=8192 stack_pages=512 burst_ms=20000 agent";
/// How long agentfix is watched for, never to start.
const WIDE_MS: u64 = 30_000;

pub fn wide_plan() -> String {
    crate::agent_pkg_run_tests::plan_with(AGENT_WIDE)
}

/// `agent-net-wide`: the same install, under a line whose ceiling does not
/// cover the manifest's network. The supervisor refuses it by name (the
/// serial line), so agentfix never starts; and the kernel, given that
/// network as SPAWN would pass it, refuses it by name on its own plan copy.
pub fn wide_check() -> Result<(), &'static str> {
    crate::agent_pkg_run_tests::written()?;
    for _ in 0..WIDE_MS / POLL_MS {
        if crate::agent_pkg_run_tests::running("agentfix") {
            return Err("agent-net-wide: agentfix ran with a network its line does not allow");
        }
        threads::sleep_ms(POLL_MS);
    }
    let mut line = process::supervision::plan_grants("agentfix", "comphost")
        .map_err(|_| "agent-net-wide: no plan line for agentfix")?;
    let before = line.clone();
    let net = alloc::format!("{MANIFEST_DEST} 1");
    if process::agent_net::grant("agentfix", &mut line, Some(&net)) != Err(kabi::Error::Permission)
    {
        return Err("agent-net-wide: the kernel let a network past agentfix's line");
    }
    if line != before {
        return Err("agent-net-wide: a refused network changed agentfix's grants");
    }
    log!(
        "agent-net-wide: agentfix's network, wider than its line, never ran and the kernel refused it"
    );
    Ok(())
}
