//! `agent-net-fetch` (P5 task 14, `kai:agent@0.1.1`): a packaged agent's own
//! component fetches over HTTPS on its own `NetDest` record, asking no one,
//! and is refused by name past its manifest's bytes a day.
//!
//! The boot is `agent-pkg-run`'s, with agentfix's line taking `net` and a
//! third route, to `fetch` (`uses=llm+shell+fetch`), as only an `agent=pkg`
//! line with a `netdest=` ceiling may. The shell installs agentfix, whose
//! manifest says `net proto:tcp,ports:443,hosts:kai.test bytes/day=1m`; the
//! kernel makes that its record under the line's wider ceiling, and comphost
//! narrows each request from the record alone (`comphost/net.rs`). Its
//! component (`apps/agent-fixture`) fetches a host the record leaves out,
//! then a path the mock redirects off it, both refused by the host's name
//! with no ask, then a slow file, then the mock's 60 KiB file until a request
//! is refused. The
//! serial lines (xtask's case) show each answer; this checks the kernel side:
//!
//! - agentfix holds its manifest's destination, not its line's, counted at
//!   1 MiB a day under its own name;
//! - ended, as a remove ends it (P4's one switch), while `fetch` reads its
//!   slow body, the grant node its record was given under is revoked, no
//!   handle names that record, and no stream connected under that node is
//!   open, the request in flight included (r268). The check is by that
//!   node, not by the meter: the supervisor starts agentfix again at once,
//!   and the new instance's record counts on the same meter, as meant;
//! - started again, its own fetches, TLS included, spend that day on the
//!   record, a request past it is refused and logged under its name, and
//!   ended then, no handle names its record.

use crate::agent_desk_tests::printed;
use crate::agent_pkg_run_tests::LAST_LINE;
use crate::handle::grant::Kernel;
use crate::{handle, log, net, process, threads};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use captable::grant::{GrantRef, Live};
use kabi::handle::Kind;

/// agentfix's line here: `agent-pkg-run`'s ceiling, with `net` and a route
/// to `fetch` for its component's requests.
pub const AGENT_FETCH: &str = "agentfix program=comphost caps=serve+component+call+net uses=llm+shell+fetch start=pkg agent=pkg netdest=proto:tcp,ports:443+8443,hosts:kai.test+example.org net_mib=64 pages=8192 stack_pages=512 burst_ms=20000 agent";
/// agentfix's manifest's destination (`apps/agent-fixture/agent.manifest`).
const MANIFEST_DEST: &str = "proto:tcp,ports:443,hosts:kai.test";
/// How long its fetches have to spend the day: about 16 of 60 KiB, each a
/// TLS connection of its own.
const SPEND_MS: u64 = 300_000;
const POLL_MS: u64 = 200;
/// How long the supervisor has to start agentfix again.
const RESTART_MS: u64 = 60_000;
/// How far into the slow body agentfix is ended.
const MID_BODY_MS: u64 = 3_000;
/// How long an ended agent's network has to go.
const GONE_MS: u64 = 5_000;

pub fn plan() -> String {
    crate::agent_pkg_run_tests::plan_with(AGENT_FETCH)
}

pub fn check() -> Result<(), &'static str> {
    // Not agent-pkg-run's Kai turns: agentfix's slow request is ended
    // mid-body below, and it must not have run into `fetch`'s 30 s first.
    crate::agent_pkg_run_tests::started("agentfix: fetch 1 https://updates.kai.test/away: ")?;
    let (pid, object, node) = record()?;
    let want = netdest::Dest::parse(MANIFEST_DEST)
        .map_err(|_| "agent-net-fetch: a bad test destination")?;
    if net::dest::dest(object) != Some(want) {
        return Err("agent-net-fetch: agentfix's NetDest is not its manifest's");
    }
    let meter =
        net::dest::meter_of(object).ok_or("agent-net-fetch: agentfix's NetDest is not counted")?;
    let budget = net::dest::with_meter(&meter, |m| m.budget());
    if meter.agent != "agentfix" || budget != netdest::meter::MIB {
        return Err("agent-net-fetch: agentfix's day is not its manifest's 1 MiB under its name");
    }
    log!(
        "agent-net-fetch: agentfix fetches on its manifest's {MANIFEST_DEST}, not its line's, counted at 1 MiB a day"
    );
    ended_mid_request(pid, object, node, &meter)?;
    // Started again by the supervisor, it fetches on and spends its day.
    let mut again = None;
    for _ in 0..RESTART_MS / POLL_MS {
        threads::sleep_ms(POLL_MS);
        if let Some(found) = record().ok().filter(|(p, _, _)| *p != pid) {
            again = Some(found);
            break;
        }
    }
    let (pid, object, again) = again.ok_or("agent-net-fetch: agentfix was not started again")?;
    if again == node {
        return Err("agent-net-fetch: agentfix started again on its ended instance's grant node");
    }
    // A lookup is refused once it does not fit what is left: the day is spent.
    let spent = || {
        net::dest::with_meter(&meter, |m| {
            m.used().saturating_add(net::dest::RESOLVE_BYTES) > m.budget()
        })
    };
    if !poll(SPEND_MS, spent) {
        return Err("agent-net-fetch: agentfix's own fetches did not spend its day");
    }
    log!("agent-net-fetch: agentfix's own fetches spent its 1 MiB day on its record");
    refused_past_its_day(&meter, again)?;
    process::kill(pid, kabi::ExitReason::Killed)
        .map_err(|_| "agent-net-fetch: agentfix could not be ended")?;
    if !poll(GONE_MS, || !handle::names(Kind::NetDest, object)) {
        return Err("agent-net-fetch: a handle still names the ended agent's record");
    }
    log!("agent-net-fetch: once agentfix ended, no handle named its record");
    Ok(())
}

/// r268: agentfix ended while `fetch` reads its slow body, on a narrowing
/// of its record moved there under the record's grant `node`: the node goes
/// with the process, so no handle names the record, none still usable
/// reaches its meter through that node, and no stream connected under it is
/// open. A revoke aborts those streams at once and a closed one lingers with
/// no meter, so nothing under the node counts after; the poll only waits for
/// the exit to reach the revoke. The supervisor's restart is left alone: its
/// record is another node's, and the rest of [`check`] holds it to the day.
fn ended_mid_request(
    pid: u64,
    object: u64,
    node: GrantRef,
    meter: &net::dest::Meter,
) -> Result<(), &'static str> {
    if !poll(SPEND_MS, || net::stream::open_under(node) > 0) {
        return Err("agent-net-fetch: agentfix's slow request never opened a stream");
    }
    threads::sleep_ms(MID_BODY_MS);
    if net::stream::open_under(node) == 0 {
        return Err("agent-net-fetch: the slow request ended before agentfix could be");
    }
    process::kill(pid, kabi::ExitReason::Killed)
        .map_err(|_| "agent-net-fetch: agentfix could not be ended")?;
    let gone = || {
        !Kernel.alive(node)
            && net::stream::open_under(node) == 0
            && !handle::names(Kind::NetDest, object)
            && usable_on(meter, node) == 0
    };
    if !poll(GONE_MS, gone) {
        return Err("agent-net-fetch: a record or a stream outlived agentfix mid-request");
    }
    log!(
        "agent-net-fetch: agentfix ended mid-request, and no record or stream held its meter after"
    );
    Ok(())
}

/// How many handles name a record counting on `meter` and are usable
/// through `node` or through no node at all: none once `node` is revoked,
/// since every counted record is given under one.
fn usable_on(meter: &net::dest::Meter, node: GrantRef) -> usize {
    // The handle tables first, then the records: never one lock under the
    // other (`dest::create_metered` asks the tables under its own).
    let mut held: Vec<(u64, Option<GrantRef>)> = Vec::new();
    for slot in 0..process::MAX_PROCESSES {
        let _ = handle::with(slot, |h| {
            held.extend(
                h.table
                    .iter()
                    .filter(|(_, e)| e.kind == Kind::NetDest)
                    .map(|(_, e)| (e.object, e.grant)),
            );
        });
    }
    held.into_iter()
        .filter(|&(_, grant)| grant.is_none_or(|g| g == node && Kernel.alive(g)))
        .filter(|&(object, _)| net::dest::meter_of(object).is_some_and(|m| Arc::ptr_eq(&m, meter)))
        .count()
}

/// The restarted agentfix, under grant `node`, has a request refused past
/// its day, logged under its name: whichever of send, receive, connect or
/// resolve met the spent day first, each logged once a day. It then makes no
/// more requests, so once no stream under `node` is open, its refusal is on
/// its way back to it, and it logs it before it is ended.
fn refused_past_its_day(meter: &net::dest::Meter, node: GrantRef) -> Result<(), &'static str> {
    let today = net::dest::today();
    if !poll(SPEND_MS, || meter.logged_on(today) != 0) {
        return Err("agent-net-fetch: no request past agentfix's day was refused");
    }
    if !poll(SPEND_MS, || net::stream::open_under(node) == 0) {
        return Err("agent-net-fetch: agentfix kept a stream open past its day");
    }
    log!("agent-net-fetch: a request past agentfix's day was refused and logged under its name");
    printed("agent-net-fetch", LAST_LINE)
}

/// Whether `done` came true within `ms`.
fn poll(ms: u64, done: impl Fn() -> bool) -> bool {
    for _ in 0..ms / POLL_MS {
        if done() {
            return true;
        }
        threads::sleep_ms(POLL_MS);
    }
    done()
}

/// agentfix's live process, its record (the `NetDest` it holds that is
/// counted) and the grant node the record was given under. A narrowing from
/// it on its way to `fetch` is counted on the same meter, so the record is
/// the one with the manifest's destination.
fn record() -> Result<(u64, u64, GrantRef), &'static str> {
    let running = process::named("agentfix");
    let [(pid, _)] = running.as_slice() else {
        return Err("agent-net-fetch: not one agentfix process");
    };
    let slot = process::slot_of_pid(*pid).ok_or("agent-net-fetch: agentfix has no slot")?;
    let want = netdest::Dest::parse(MANIFEST_DEST).ok();
    // Its table first, then the records, as in [`usable_on`].
    let held: Vec<(u64, Option<GrantRef>)> = handle::with(slot, |h| {
        h.table
            .iter()
            .filter(|(_, e)| e.kind == Kind::NetDest)
            .map(|(_, e)| (e.object, e.grant))
            .collect()
    })
    .map_err(|_| "agent-net-fetch: agentfix has no handle table")?;
    let (object, grant) = held
        .into_iter()
        .find(|&(object, _)| net::dest::dest(object) == want)
        .ok_or("agent-net-fetch: agentfix holds no record")?;
    let node = grant.ok_or("agent-net-fetch: agentfix's record is under no grant node")?;
    Ok((*pid, object, node))
}
