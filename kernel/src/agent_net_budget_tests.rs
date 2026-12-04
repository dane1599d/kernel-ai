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
//! - with 100 bytes of the day left, an 8 KiB send on the agent's record is
//!   refused whole, and with none left a connect is, each logged by the
//!   agent's name (`netcheck`'s `stream=agent-send` and `agent-connect`).
//!
//! The agent's own component cannot reach the network yet (the `kai:agent`
//! world imports no `kai:net`), so `netcheck` moves the bytes on a handle to
//! the agent's record, which counts on the agent's one meter.

use crate::net_tests::{netcheck, wait_for};
use crate::{handle, log, net, process};
use alloc::string::String;
use alloc::vec::Vec;
use kabi::handle::{Kind, Rights};
use supervise::agentnet::{self, AgentNet};

/// agentfix's manifest's destination (`apps/agent-fixture/agent.manifest`).
const MANIFEST_DEST: &str = "proto:tcp,ports:443,hosts:kai.test";
/// What the day leaves for `stream=agent-send`.
const LEFT: u64 = 100;

pub fn plan() -> String {
    crate::agent_pkg_run_tests::plan()
}

pub fn check() -> Result<(), &'static str> {
    crate::agent_pkg_run_tests::check()?;
    wait_for(|s| s.address.is_some())?;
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
    let [(object, rights)] = held.as_slice() else {
        return Err("agent-net-budget: agentfix holds not one NetDest");
    };
    let want = netdest::Dest::parse(MANIFEST_DEST)
        .map_err(|_| "agent-net-budget: a bad test destination")?;
    if net::dest::dest(*object) != Some(want) {
        return Err("agent-net-budget: agentfix's NetDest is not its manifest's");
    }
    let meter = net::dest::meter_of(*object)
        .ok_or("agent-net-budget: agentfix's NetDest is not counted")?;
    let budget = net::dest::with_meter(&meter, |m| m.budget());
    if meter.agent != "agentfix" || budget != netdest::meter::MIB {
        return Err("agent-net-budget: agentfix's day is not its manifest's 1 MiB under its name");
    }
    log!(
        "agent-net-budget: agentfix's NetDest is its manifest's {MANIFEST_DEST}, not its line's, counted at 1 MiB a day"
    );
    plan_copy_check()?;

    let today = net::dest::today();
    net::dest::with_meter(&meter, |m| m.try_send(m.budget() - m.used() - LEFT, today))
        .map_err(|_| "agent-net-budget: cannot spend agentfix's day")?;
    let entry = || captable::Entry::new(Kind::NetDest, *rights, *object);
    netcheck("agentnet-a", "stream=agent-send", Some(entry()))?;
    if net::dest::with_meter(&meter, |m| m.used()) != budget - LEFT {
        return Err("agent-net-budget: a refused send was counted");
    }
    net::dest::with_meter(&meter, |m| m.try_send(LEFT, today))
        .map_err(|_| "agent-net-budget: cannot spend the day's last bytes")?;
    netcheck("agentnet-b", "stream=agent-connect", Some(entry()))?;
    log!("agent-net-budget: agentfix past its 1 MiB day was refused a send and a connect, by name");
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
