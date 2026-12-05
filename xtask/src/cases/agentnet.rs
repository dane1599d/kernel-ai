//! P5 task 14: a packaged agent's network, its manifest's `net` line as its
//! own counted `NetDest` record (`agent-net-budget`, `agent-net-wide`), and
//! its own component on it through `fetch` (`kai:agent@0.1.1`,
//! `agent-net-fetch`).

use super::agent::{DATA, KEEP_RUNNING_MIB};
use super::{Https, TestCase, case};
use crate::mock_https::{Content, Fault, REPO};
use std::time::Duration;

/// What agentfix fetches past its two refusals, again and again: within
/// `kai:net`'s 64 KiB body, so about 16 spend its 1 MiB day.
const DAY_BYTES: usize = 60 * 1024;

/// How fast the slow file's body comes: about a minute for it, past
/// `fetch`'s 30 s for a request, so no instance reads it to the end; the
/// kernel ends the first agentfix 3 s into it.
const SLOW_BPS: usize = 1024;

/// The mock's files on agentfix's network, one slow, and a path on it that
/// redirects off that network (`apps/agent-fixture`'s URLs).
fn content() -> Content {
    Content::new()
        .file(REPO, "/day", vec![b'k'; DAY_BYTES])
        .file(REPO, "/slow", vec![b's'; DAY_BYTES])
        .redirect(REPO, "/away", "https://example.org/away")
}

/// What goes wrong in `agent-pkg-run`'s boot, and what would mean agentfix
/// was asked about a host, reached past its record, or was refused its
/// manifest's network.
const FETCH_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "agent badge",
    "agent net refused",
    "the agent faulted",
    "agentfix: effect 1 ran",
    "on the person's card",
    "build-3 stopped",
    "asked about by its own name",
    "comphost: the shell refused",
    "comphost: no answer came for",
    "comphost: the agent has no network",
    "agentfix: fetch 0 https://example.org/agentfix: 200",
    "agentfix: fetch 1 https://updates.kai.test/away: 200",
];

pub(super) const CASES: &[TestCase] = &[
    // agentfix's line takes `net` and a route to `fetch`, as an `agent=pkg`
    // line with a ceiling may; the kernel makes its manifest's `net` line its
    // record, and comphost narrows each request from that alone, asking no
    // one (P5 plan question 10: its install card named the hosts and bytes).
    // A host off the record, and a redirect off it, are refused by name with
    // no ask. Ended while `fetch` reads its slow file, no record or stream
    // counts on its meter after (r268). Started again by the supervisor, its
    // slow fetch is cut at `fetch`'s deadline, whatever it answers, and then
    // the mock's file comes back until the day's bytes, TLS included, are
    // spent: a request is refused by the host's name and the kernel logs the
    // agent's name, under whichever kind met the spent day first; the kernel
    // waits for that refusal before it ends agentfix. The day is the name's, so an instance started after that
    // finds it spent. Ended, its record goes with it
    // (`kernel/src/agent_net_fetch_tests.rs`).
    TestCase {
        dns: true,
        https: Some(Https {
            content,
            faults: &[(REPO, "/slow", Fault::Slow(SLOW_BPS))],
        }),
        expect: &[
            "agent-pkg-run: wrote /home/user/agentfix.kpkg",
            "comphost: the agent's network is its own record, asking no one",
            "agent-net-fetch: agentfix fetches on its manifest's proto:tcp,ports:443,hosts:kai.test, not its line's, counted at 1 MiB a day",
            "comphost: the agent's network does not reach example.org: refused",
            "agentfix: fetch 0 https://example.org/agentfix: refused example.org",
            "comphost: the agent's redirect to example.org is held to its network",
            "agentfix: fetch 1 https://updates.kai.test/away: refused example.org",
            "[supervisor] agentfix killed (0x0); restart 1 in ",
            "agent-net-fetch: agentfix ended mid-request, and no record or stream held its meter after",
            "agentfix: fetch 2 https://updates.kai.test/slow: ",
            "agentfix: fetch 3 https://updates.kai.test/day: 200 with 61440 bytes",
            "agent-net-fetch: agentfix's own fetches spent its 1 MiB day on its record",
            // Which kind is refused first, send, receive, connect or resolve,
            // is timing's: each is logged once a day.
            "net: agent agentfix (pid ",
            "agent-net-fetch: a request past agentfix's day was refused and logged under its name",
            "https://updates.kai.test/day: refused updates.kai.test",
            "agentfix: refused after ",
            "agent-net-fetch: once agentfix ended, no handle named its record",
        ],
        forbid: FETCH_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(900)),
        ..case("agent-net-fetch", "test=agent-net-fetch")
    },
    // P5 task 14: agentfix's manifest's `net` line is its own `NetDest`,
    // passed at SPAWN and checked again by the kernel under its line's wider
    // ceiling, counted at the manifest's 1 MiB a day, lookups too; past it, a
    // send, a resolve and a connect are refused and logged by the agent's
    // name (`kernel/src/agent_net_budget_tests.rs`).
    TestCase {
        dns: true,
        expect: &[
            "agentfix: wants process_stop as effect 1",
            "agent-net-budget: agentfix's NetDest is its manifest's proto:tcp,ports:443,hosts:kai.test, not its line's, counted at 1 MiB a day",
            "agent-net-budget: the kernel's plan copy refuses a wider host, a shared suffix and 65 MiB for agentfix's line",
            "net: agent agentfix (pid ",
            " is over its day's 1048576 bytes (1048476 used): send refused",
            "[agentnet-a] an 8 KiB send past the agent's day's bytes was refused whole",
            " has spent its day's bytes: resolve refused",
            " has spent its day's bytes: connect refused",
            "[agentnet-b] past its day's bytes, the agent's resolve and connect were refused",
            "agent-net-budget: agentfix past its 1 MiB day was refused a send, a resolve and a connect, by name",
            "agent-net-budget: once agentfix ended, no handle named its NetDest's record",
            "agent-net-budget: agentfix started again counts on its spent day, not a fresh one",
        ],
        forbid: AGENT_NET_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(600)),
        ..case("agent-net-budget", "test=agent-net-budget")
    },
    // r261: the same install under a line whose `netdest=` does not cover the
    // manifest's network: the supervisor refuses it by name and agentfix
    // never runs, and the kernel refuses it by name on its own plan copy.
    TestCase {
        expect: &[
            "agent-pkg-run: wrote /home/user/agentfix.kpkg",
            "[supervisor] agentfix: agent net refused: the destination is wider than its line's netdest=",
            "supervision: agentfix: agent net refused: the destination is wider than its line's netdest=",
            "agent-net-wide: agentfix's network, wider than its line, never ran and the kernel refused it",
        ],
        forbid: AGENT_NET_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(600)),
        ..case("agent-net-wide", "test=agent-net-wide")
    },
];

/// `agent-net-budget` and `agent-net-wide`: what goes wrong in either. A
/// refused network is the point of `agent-net-wide`, so only
/// `agent-pkg-run`'s list (`agent.rs`) forbids it.
const AGENT_NET_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "agent badge",
    "the agent faulted",
    "agentfix: effect 1 ran",
    "on the person's card",
    "build-3 stopped",
];
