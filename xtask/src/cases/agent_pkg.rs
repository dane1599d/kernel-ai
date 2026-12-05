//! M, packaged agents (P4d): an agent the image's repository offers,
//! installed on the person's card, removed, and each undone. Only this
//! table's case boots with that repository (`offers_agents`), so every
//! other case's catalogue is the image's apps alone.

use super::{TestCase, case};
use crate::blklog::Data;
use std::time::Duration;

/// A fresh `kai-data` disk, for `pkg`'s store and the shell's
/// `/system/state`.
const DATA: Data = Data {
    nvme: false,
    log: None,
    gpt: true,
};

/// fs, pkg, desktop, the Terminal and the agent's comphost together:
/// `agent-quota`'s plan, which boots in 1024 MiB, with `pkg` and the agent's
/// 32 MiB added, and room to spare.
const MIB: u64 = 1536;

pub const CASES: &[TestCase] = &[
    // P4d (`kernel/src/agent_pkg_install_tests.rs`): `install agentask`
    // typed in the Terminal asks on desktop's card, and `n` installs
    // nothing. Typed again, `y` installs it as badge 5, and its one effect
    // asks on the card; `undo` stops it and drops the ask. A second Allow
    // installs it as badge 6, a fresh one; `remove` stops it and drops its
    // ask; `undo` brings the same package back as badge 7. Start, opened
    // with a Super tap, finds it by name under Ask Kai, and Enter on its
    // row removes it (P4d-2).
    TestCase {
        expect: &[
            "agent-pkg-install: the install asked on the card, and its Deny installed nothing",
            "; agent agentask is badge 5",
            "agent-pkg-install: the Allow installed agentask; it runs, and its process_stop asks on the card",
            "agent-pkg-install: after the install's undo, the shell's log holds 1 of agentask's asks dropped",
            "agent-pkg-install: the card's y on the dropped ask ran nothing; build-3 still runs",
            "agent-pkg-install: \"undo\" answered \"ok Undone: agent agentask removed",
            "agent-pkg-install: undo took the install back: agentask stopped, and its ask was dropped",
            "; agent agentask is badge 6",
            "agent-pkg-install: installed again on the Allow; it runs, and its process_stop asks again",
            "agent-pkg-install: \"remove agentask\" answered \"ok Removed agent agentask: it is stopped at the door",
            "agent-pkg-install: after the remove, the shell's log holds 2 of agentask's asks dropped",
            "agent-pkg-install: remove stopped agentask, and its ask was dropped",
            "agent agentask back as badge 7",
            "agent-pkg-install: a Deny installed nothing; an Allow ran agentask, undo took it back; another Allow ran it again, remove stopped it, and undo brought it back",
            // P4d-2: Start lists it under Agents, and its row removes it.
            "desktop: Start lists agent agentask under Agents, installed: its row removes it: \"1 action",
            "desktop: the Apps sheet sent \"remove agentask\"",
            "agent-pkg-install: Start's Agents row asked on the card, and agentask still runs",
            "agent-pkg-install: Start's Agents row removed agentask, and it stopped",
        ],
        forbid: &[
            "pkg: FAIL",
            "cannot ask yet",
            "dropped a result",
            "did not reach the app",
            "supervision: supervisor died",
            super::ROOM_WARNING,
            "agent badge",
            "the agent faulted",
            // Each comphost run of the fixture makes one effect, ticket 1, so
            // this forbids any of them running. A refused one may be logged
            // (`effect 1 refused`), as the retire tells the agent.
            "agentfix: effect 1 ran",
            "is badge 8",
            // The process the effect stops is in the plan, so the shell asks
            // on the card rather than ask the agent which one it meant.
            "No service or process named build-3",
            "pkg did not remove",
            "the image's agent agentask is refused",
            // Step 7's Start search: the name typed where the Terminal had
            // the keys goes to the model, which asks agentask for its rows.
            "requested: agentask",
            "agentask's rows were not asked for",
        ],
        data: Some(DATA),
        offers_agents: true,
        memory_mib: Some(MIB),
        min_timeout: Some(Duration::from_secs(900)),
        ..case("agent-pkg-install", "test=agent-pkg-install")
    },
];
