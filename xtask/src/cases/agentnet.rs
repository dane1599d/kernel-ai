//! P5 task 14, `kai:agent@0.1.1`: a packaged agent's own component on the
//! network, through `fetch`, on its own `NetDest` record.

use super::agent::{DATA, KEEP_RUNNING_MIB};
use super::{Https, TestCase, case};
use crate::mock_https::{Content, REPO};
use std::time::Duration;

/// What agentfix fetches past its two refusals, again and again: within
/// `kai:net`'s 64 KiB body, so about 16 spend its 1 MiB day.
const DAY_BYTES: usize = 60 * 1024;

/// The mock's file on agentfix's network, and a path on it that redirects
/// off that network (`apps/agent-fixture`'s URLs).
fn content() -> Content {
    Content::new()
        .file(REPO, "/day", vec![b'k'; DAY_BYTES])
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
    // no ask; the mock's file comes back until the day's bytes, TLS
    // included, are spent, and then a request is refused by the host's name
    // and the kernel logs the agent's name. Ended, its record goes with it
    // (`kernel/src/agent_net_fetch_tests.rs`).
    TestCase {
        dns: true,
        https: Some(Https {
            content,
            faults: &[],
        }),
        expect: &[
            "agent-pkg-run: wrote /home/user/agentfix.kpkg",
            "comphost: the agent's network is its own record, asking no one",
            "agent-net-fetch: agentfix fetches on its manifest's proto:tcp,ports:443,hosts:kai.test, not its line's, counted at 1 MiB a day",
            "comphost: the agent's network does not reach example.org: refused",
            "agentfix: fetch 0 https://example.org/agentfix: refused example.org",
            "comphost: the agent's redirect to example.org is held to its network",
            "agentfix: fetch 1 https://updates.kai.test/away: refused example.org",
            "agentfix: fetch 2 https://updates.kai.test/day: 200 with 61440 bytes",
            "net: agent agentfix (pid ",
            " has spent its day's bytes: resolve refused",
            "https://updates.kai.test/day: refused updates.kai.test",
            "agentfix: refused after ",
            "agent-net-fetch: agentfix's own fetches spent its 1 MiB day on its record",
            "agent-net-fetch: once agentfix ended, no handle named its record",
        ],
        forbid: FETCH_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(900)),
        ..case("agent-net-fetch", "test=agent-net-fetch")
    },
];
