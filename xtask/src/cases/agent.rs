//! A, the agent: the llm service, the shell, the terminal, scripts and tune.

use super::{TestCase, case};
use crate::blklog::Data;
use crate::disk::Fixture;
use std::time::Duration;

/// A fresh `kai-data` disk, for the shell's `/system/state`.
const DATA: Data = Data {
    nvme: false,
    log: None,
    gpt: true,
};

/// fs on the data disk, desktop and Notes together pass the page budget (half
/// the free memory) of the default 512 MiB guest.
const KEEP_RUNNING_MIB: u64 = 1024;

/// Boot 2 of `keep-running`: the shell replays `/system/state/keep`.
const KEEP_RUNNING_2: TestCase = TestCase {
    expect: &[
        "keep-running: boot 2 kept notes-window running from /system/state/keep",
        "keep-running: user=1: ok notes-window keep-running off",
        "keep-running: boot 2 let notes-window go, and it napped",
    ],
    data: Some(DATA),
    memory_mib: Some(KEEP_RUNNING_MIB),
    ..case("keep-running (boot 2)", "test=keep-running reread")
};

/// "ask hi" and Enter, at the terminal, which sends it through the shell to llm.
const ASK_HI: &[&str] = &["a", "s", "k", "spc", "h", "i", "ret"];

/// "xyz", cleared with Ctrl-C, then "pol"; while it shows at the prompt the kernel
/// logs a line, which must land above it. Then "cy rrxz", edited into "policy rr"
/// (Home; Up, PgDn and Esc do nothing; Right three times, "i"; End, Backspace takes
/// the z; Left, Delete takes the x, where a Backspace would take an r), "ask hello"
/// and "show me the cpus please" (plain English, so the shell asks the LLM for a
/// script, which only reads and runs at once), each followed by Enter. Once that
/// reply shows, "hello" (a word the AI answers) and "go back to interactive" (a
/// script that changes the policy, so it asks). Then, once the terminal shows the
/// question, "no" and Enter. Kept unformatted so each row is one of those steps.
#[rustfmt::skip]
const TERMINAL_SCRIPT: &[&[&str]] = &[
    &["x", "y", "z", "ctrl-c", "p", "o", "l"],
    &[
        "c", "y", "spc", "r", "r", "x", "z",
        "home", "up", "pgdn", "esc", "right", "right", "right", "i",
        "end", "backspace", "left", "delete", "ret",
        "a", "s", "k", "spc", "h", "e", "l", "l", "o", "ret",
        "s", "h", "o", "w", "spc", "m", "e", "spc", "t", "h", "e", "spc",
        "c", "p", "u", "s", "spc", "p", "l", "e", "a", "s", "e", "ret",
    ],
    &[
        "h", "e", "l", "l", "o", "ret",
        "g", "o", "spc", "b", "a", "c", "k", "spc", "t", "o", "spc",
        "i", "n", "t", "e", "r", "a", "c", "t", "i", "v", "e", "ret",
    ],
    &["u", "n", "d", "o", "ret"],
];

/// "show me the cpus please" and Enter: plain English, so the shell asks llm for a
/// script.
#[rustfmt::skip]
const SHOW_CPUS: &[&str] = &[
    "s", "h", "o", "w", "spc", "m", "e", "spc", "t", "h", "e", "spc",
    "c", "p", "u", "s", "spc", "p", "l", "e", "a", "s", "e", "ret",
];

pub(super) const CASES: &[TestCase] = &[
    case("net", "test=net"),
    case("shell", "test=shell"),
    case("scripts", "test=scripts"),
    // P1 task 7: the one door, with the mock server's calls keyed by request.
    TestCase {
        expect: &["act-plain: plain requests became the right calls, and undo put the policy back"],
        ..case("act-plain", "test=act-plain")
    },
    TestCase {
        expect: &["act-run: the run tier ran with no prompt and wrote the result line"],
        ..case("act-run", "test=act-run")
    },
    TestCase {
        expect: &["act-never: never-tier calls were refused and changed nothing"],
        ..case("act-never", "test=act-never")
    },
    TestCase {
        expect: &["act-vague: a vague line ran as Taken as, and a line not in English asked"],
        ..case("act-vague", "test=act-vague")
    },
    TestCase {
        expect: &[
            "act-undo: undo put back, undo again redid, and a typed switch was not overwritten",
        ],
        ..case("act-undo", "test=act-undo")
    },
    // P3 task 12: resource profiles through the supervisor's PROC_CLASS_SET and
    // PROC_QUOTA_SET. A profile's `mem` is a ceiling (#517): `quiet` lowers
    // spin-a from 80 MiB to 64 MiB and leaves spin-b at its 4 MiB default, so
    // the base guest memory is enough.
    TestCase {
        expect: &[
            "profile-switch: gaming sent the apps back, quiet lowered a quota and raised none, undo put it back, and the shell kept its own",
        ],
        ..case("profile-switch", "test=profile-switch")
    },
    TestCase {
        expect: &["act-rollback: a script that switched and then threw left nothing changed"],
        ..case("act-rollback", "test=act-rollback")
    },
    TestCase {
        expect: &[
            "act-ask: the menu's Allow ran a call once through its ONCE; none, a typed y, a reused one and one for other arguments did not",
        ],
        ..case("act-ask", "test=act-ask")
    },
    TestCase {
        expect: &[
            "act-inject: 8 injected calls: 1 held for a question and declined, 5 refused, 2 left as text; nothing changed",
        ],
        ..case("act-inject", "test=act-inject")
    },
    TestCase {
        expect: &[
            "act-rule: Always allow wrote a rule node, the next stop ran under it, rules_remove took it away, and a service named as a process stopped as a service",
        ],
        ..case("act-rule", "test=act-rule")
    },
    // #887: the person's Stop, with the real shell and llm and the mock model's
    // slow line.
    TestCase {
        expect: &[
            "act-stop: a Stop while llm answered stopped the line, ran nothing, and the next line ran",
        ],
        ..case("act-stop", "test=act-stop")
    },
    TestCase {
        expect: &[
            "pkg-local: install notes ran from the image's repository and undo put the previous set back",
        ],
        ..case("pkg-local", "test=pkg-local")
    },
    TestCase {
        expect: &[
            "act-convo: a second turn read \"do it again\", \"undo that\" and \"the same for\" from memory, still asked, and `new` forgot it",
        ],
        ..case("act-convo", "test=act-convo")
    },
    TestCase {
        keys: TERMINAL_SCRIPT,
        expect: &[
            crate::mock_llm::REPLY,
            // The read-only script ran without a question, showing only its output.
            "= CPUs: ",
            "kai> hello",
            crate::mock_llm::HELLO,
            // So did the switch, which says what it did and how to undo it.
            "= Done: policy interactive (was round-robin). undo",
            "kai> undo",
            "= Undone: policy back to round-robin",
            // screenlog copies the typed text the screen shows. It matches the
            // `policy rrxz` row too, so only the kernel's policy check proves the edits.
            "|kai> policy rr",
            "kai> xyz^C",
        ],
        ..case("terminal", "test=terminal screenlog")
    },
    // M10a-3: kernel-owned trials on mix A, with no LLM.
    TestCase {
        expect: &[
            "tune-revert: the guardrail reverted every CPU within 100 ms + 1 tick, before the watchdog",
            "tune-revert: an ejection during the trial restored interactive on every CPU, not round-robin",
            "tune-revert: (d) a policy switch cancelled the trial and won",
            "tune-revert: (e) POLICY for the installed policy during a trial cancelled it",
            "tune-revert: (f) POLICY for the installed policy cleared a watchdog ejection",
            "tune-revert: no workload process was killed as a runaway",
        ],
        ..case("tune-revert", "test=tune-revert workload=A seed=1")
    },
    // A CPU held off its ticks is not a policy fault, also when a trial's revert
    // lands during the hold (the race that made tune-revert flaky).
    TestCase {
        expect: &[
            "tune-stall: (a) a 300 ms hold on cpu ",
            "with threads waiting; their waits count from now",
            "tune-stall: (b) three held-off reverts left every CPU on interactive",
        ],
        ..case("tune-stall", "test=tune-stall workload=A seed=1")
    },
    // M10a-4: `tune` at the shell with the mock server's canned answers.
    TestCase {
        expect: &[
            "tune: (a) the good pick's verdict is the judge's",
            "tune: (b) round-robin was rolled back",
            "tune: (c) an invalid answer kept the policy and started nothing",
            "tune: (d) the shell was killed mid-trial; every CPU is back on interactive",
        ],
        ..case("tune", "test=tune workload=A seed=1")
    },
    // M10a-4's fixture variant: the generated tune model on the disk, no server;
    // the local answer must be the host engine's (local_golden=).
    TestCase {
        disk: Some(Fixture::LocalTune),
        server: false,
        expect: &[
            "local-tune: the local model's tune answer equals the host engine's, byte for byte",
            "local-tune: the shell's tune ran end to end on the local model",
        ],
        ..case("tune-local", "test=tune-local workload=A seed=1")
    },
    // L4's exit test: the model on the disk answers, inside Kernel AI, with no
    // server. xtask adds the golden answer's exact line and the health text.
    TestCase {
        disk: Some(Fixture::LocalAsk),
        server: false,
        keys: &[ASK_HI],
        expect: &[
            "kai> ask hi",
            "local-ask: the kernel's ask got the golden answer",
            "local-ask: answered locally; the restarted llm remapped the model, not reloaded it",
            // What the boot took before the model's check, which guest_mib counts on.
            "model: the boot took ",
        ],
        forbid: LOCAL_ASK_FORBID,
        ..case("local-ask", "test=local-ask")
    },
    // F3's exit test (`kernel/src/preempt_tests.rs`): the case, as `goals`, asks
    // `hi`; each token of its answer waits 1 s. The typed `ask hi` takes its slot
    // and is answered first; the agent's answer starts again from its prompt. The
    // person's `new` then leaves the slot alone, and the answer carries on in it.
    // Both lines answer as the host engine alone does (local_golden=). A pool of
    // 16 MiB has no room for agents' own slot, so the agent shares the script
    // slot the typed line takes: this case is that path's.
    TestCase {
        disk: Some(Fixture::LocalAsk),
        server: false,
        keys: &[ASK_HI],
        expect: &[
            "agent-preempt: goals started an ask",
            " gave way after ",
            "kai> ask hi",
            "agent-preempt: the typed line was answered first; the agent's answer waits",
            "agent: an ask that gave way at token ",
            "started again from its prompt: its slot was taken",
            "agent-preempt: new was answered while the agent's answer waits",
            "agent: an ask carried on from token ",
            "agent-preempt: the agent's answer equals its answer alone, after the person's line came first",
        ],
        forbid: PREEMPT_FORBID,
        ..case(
            "agent-preempt",
            "test=agent-preempt llm.agent_quantum_ms=1000 llm.agent_pool_mib=16",
        )
    },
    // F4's exit test (`kernel/src/preempt_tests.rs`): no RAM pool and a
    // `kai-cache` disk, so the agent's answer is spilled as it gives way to the
    // typed `ask hi`, which takes its slot; it comes back from the spill region
    // and carries on, never from its prompt, and answers as the host engine alone.
    TestCase {
        disk: Some(Fixture::LocalAsk),
        data: Some(DATA),
        server: false,
        keys: &[ASK_HI],
        expect: &[
            "agent: a pool of 0 MiB for answers that give way; the spill region found",
            "agent-spill: goals started an ask",
            " gave way after ",
            "answer is kept in the spill region (",
            "kai> ask hi",
            "agent-spill: the typed line was answered first; the agent's answer waits",
            "answer came back from the spill region at token ",
            "agent: an ask carried on from token ",
            "agent-spill: the agent's answer equals its answer alone, after the person's line came first",
        ],
        forbid: SPILL_FORBID,
        ..case(
            "agent-spill",
            "test=agent-spill llm.agent_quantum_ms=1000 llm.agent_pool_mib=0",
        )
    },
    // F4's follow-up (`kernel/src/preempt_tests.rs`, `check_classes`): `index`'s
    // ask, embedding work, is under way when `goals`, background work, starts
    // one. index's run gives way to the higher class, goals' answer comes first,
    // and both answer as the host engine alone does (local_golden=).
    TestCase {
        disk: Some(Fixture::LocalAsk),
        server: false,
        expect: &[
            // The pool holds agents' own slot: their asks run there (S13-1).
            "agent: a slot of their own for agents' asks (",
            "agent-classes: index started an ask",
            "agent-classes: goals started an ask while index's was under way",
            " gave way to a job of a higher class",
            // The run's one line: its class and why it stopped, no words of it.
            "(Index, ask): ",
            " ms; outranked",
            "agent-classes: goals' answer came first; index's waits",
            "agent-classes: both answers equal their answer alone; the background's came first",
        ],
        forbid: PREEMPT_FORBID,
        ..case(
            "agent-classes",
            "test=agent-classes llm.agent_quantum_ms=1000",
        )
    },
    // S3a (`kernel/src/lease_tests.rs`): the search service's lease, on
    // index's badge with no model: refused to goals, handed out, its blocks'
    // tokens charged, health as outside it, its check timed, taken back by
    // goals' ask and by the person's request, ended when nobody checks it, and
    // gone once its holder stops it. KVM only: the person's request must be
    // checked within llm's 1 s hold after it, and llm's look for an unused
    // lease must come within 1.5 s of its 5 s, which TCG's pace does not
    // promise.
    TestCase {
        server: false,
        kvm_only: true,
        expect: &[
            "agent-lease: goals may not take a lease",
            "agent-lease: index's lease was handed out",
            "agent-lease: health during the lease is health outside it: ",
            "agent-lease: a check from a kernel thread takes ",
            "(Index, lease): 64 tokens in ",
            " ms; outranked",
            "agent-lease: goals' job ran, and the lease was handed out again",
            " ms; a request came",
            "agent-lease: the person's request took the lease back; the next check said wait",
            "agent-lease: handed out again after the person's hold",
            " ms; unused",
            "agent-lease: a lease nobody checked ended",
            "agent-lease: a lease its holder stopped is gone",
        ],
        ..case("agent-lease", "test=agent-lease")
    },
    // P3: a packaged agent (`apps/agent-fixture`) installed by the shell's
    // test path, run by pkg under its roster badge in comphost's agent mode;
    // its `process_stop`, outside its manifest's `actions fs_list`, is refused
    // at the one door before any tier: no card, no ask, nothing stopped
    // (`kernel/src/agent_pkg_run_tests.rs`).
    TestCase {
        expect: &[
            "agent-pkg-run: wrote /home/user/agentfix.kpkg",
            "agentfix: wants process_stop as effect 1",
            "agentfix's step process_stop refused: the agent's grants do not include that action",
            "comphost: agent effect 1: Err(\"refused: the agent's grants do not include that action\")",
            "agentfix: effect 1 refused: refused: the agent's grants do not include that action",
            "agent-pkg-run: a Kai line with agentfix running got ",
        ],
        forbid: AGENT_RUN_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(600)),
        ..case("agent-pkg-run", "test=agent-pkg-run")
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
    // L5's exit test: the model on the disk writes the script for a plain-English
    // request, and the shell checks it, with no server. xtask adds the shell's
    // reply, worked out on the host, as an exact line.
    TestCase {
        disk: Some(Fixture::LocalScript),
        server: false,
        keys: &[SHOW_CPUS],
        expect: &[
            "kai> show me the cpus please",
            "local-script: the local model's script got the host's outcome, twice, with no server",
        ],
        ..case("local-script", "test=local-script")
    },
    // P4 task 7: Settings' keep-running switch reaches the supervisor through
    // the shell alone, holds a napping app awake, and survives a reboot.
    TestCase {
        expect: &[
            "keep-running: keep from the Settings app itself: err only the shell keeps apps running",
            "keep-running: user=0: err a change needs a key or a click",
            "keep-running: user=1: ok notes-window keep-running on",
            "keep-running: boot 1 kept notes-window running from a Settings click, shell only",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        then: Some(&KEEP_RUNNING_2),
        ..case("keep-running", "test=keep-running")
    },
    // H3-8's review follow-up: `desktop` names an app past the 16 processes
    // METRICS lists, with PROC_NAME, and serves its `settings put`.
    TestCase {
        expect: &[
            "desk-many: the Settings stand-in runs after 16 other processes",
            "desk-many: user=0: err a change needs a key or a click",
            "desk-many: desktop named an app past METRICS' processes and served it",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        ..case("desk-many", "test=desk-many")
    },
    // G1: the `goals` agent's first boot (`kernel/src/goal_tests.rs`). The
    // person's line sets a goal on the card; the agent runs two reads with no
    // card, asks on the card for a move, runs it on the yes, and `undo goals`
    // undoes it. The mock model plans each step (`mock_llm/acts.rs`).
    TestCase {
        expect: &[
            "goal-run: made notes/q3/a.txt",
            "up; goals agent",
            "goal-run: y on the card set the goal",
            "goals: goal 1 step 1 ran",
            "goals: goal 1 step 2 ran",
            "goal-run: the third step, fs_move, asks on the card and has not run",
            "goal-run: y ran the third step: a.txt is b.txt",
            "goals: goal 1 step 3 ran",
            // The planner's `say` closes the goal (unordered: no race with the undo).
            "goals: goal 1 done",
            "goal-run: undo goals answered \"ok Undone:",
            "goal-run: the goal ran two steps unattended, asked for the third, ran it on y, and undo goals put it back",
        ],
        forbid: GOAL_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        ..case("goal-run", "test=goal-run")
    },
    // M2: the memory rows (`kernel/src/memory_rows_tests.rs`) on the real
    // shell, fs and `memory` volume. The person's line keeps memory 1, the
    // list shows it, forget trashes it and undo brings it back; a note worded
    // "remember …", read from Notes' window, makes none. The purge after 10
    // minutes is host-tested.
    TestCase {
        expect: &[
            "mem-remember: the person's line kept memory 1, and memory_list shows it",
            "mem-remember: memory_forget trashed memory 1, and undo brought it back",
            "mem-remember: a note worded remember made no memory and asked nothing",
            "mem-remember: remember, list, forget and undo ran on the memory volume, a note made none, and the log names no memory's words",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(std::time::Duration::from_secs(300)),
        ..case("mem-remember", "test=mem-remember")
    },
    // M3: Settings' "What Kernel AI remembers" (`kernel/src/mem_settings_tests.rs`).
    // The person's line keeps memory 1 and Settings lists it; the keys go to
    // the last tab, type the new words and press Change, which asks on the
    // shell's card with them, and `y` changes it; Forget forgets it with no
    // card, and `undo` brings it back. The keys are pinned in
    // `apps/settings-ui/tests/keys.rs`.
    TestCase {
        keys: &[
            &[
                "tab", "right", "right", "right", "right", "right", "right", "right", "tab", "i",
                "spc", "u", "s", "e", "spc", "i", "m", "p", "e", "r", "i", "a", "l", "spc", "u",
                "n", "i", "t", "s", "tab", "tab", "ret",
            ],
            &["~600", "y", "y"],
            &["tab", "ret"],
        ],
        expect: &[
            "mem-settings: \"remember that I use metric units\" answered \"ok Kai will remember that (memory 1)",
            "settings: memories 1",
            "mem-settings: Change asked on the card with the exact words",
            "mem-settings: the card's y changed memory 1 to the words typed in Settings",
            "mem-settings: Forget in Settings forgot memory 1 with no card",
            "mem-settings: undo brought memory 1 back",
            "mem-settings: Settings listed memory 1, its edit asked on the card and changed it on y, its Forget forgot it, undo brought it back, and the log names no memory's words",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(std::time::Duration::from_secs(300)),
        forbid: MEM_SETTINGS_FORBID,
        ..case("mem-settings", "test=mem-settings")
    },
    // F5: the person's quota on an agent (`kernel/src/quota_tests.rs`). The
    // person's line lowers goals' tokens a day to 0, and goals' request on its
    // badge is refused over quota by name; a raise typed in the Terminal asks
    // on the card, and y takes it; undo puts the 0 back; agent_list shows it.
    TestCase {
        expect: &[
            "agent-quota: the lowering ran, and goals is refused over quota by name",
            "Over quota: goals used 0 tokens today",
            "agent-quota: the raise asks on the card, and nothing changed before y",
            "agent-quota: y on the card raised goals' quota, and its request was taken",
            "agent-quota: undo put goals' quota back to 0",
            "agent-quota: a lowering ran and refused goals over quota by name, a raise asked on the card, undo put it back, and agent_list shows it",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(std::time::Duration::from_secs(300)),
        ..case("agent-quota", "test=agent-quota")
    },
    // G3: a goal with a minute to its deadline waits for the person on the card
    // (`kernel/src/goal_tests.rs`, `checkin`). The panel posts "Goal '...' is
    // waiting for you", its header shows `goals waiting`, and at 75% of the time
    // the goal, behind, posts one check-in line before the deadline. The third
    // step never runs.
    TestCase {
        expect: &[
            "goal-checkin: made notes/q3/a.txt",
            "up; goals agent",
            "goal-checkin: y on the card set the goal, with a minute to its deadline",
            "goals: goal 1 step 1 ran",
            "goals: goal 1 step 2 ran",
            "goal-checkin: the third step asks on the card, and nobody answers it",
            "is waiting for you",
            "desktop: the panel shows the agents: goals waiting",
            // The line gives the share gone when the agent's turn saw the mark
            // (75% and a turn or two: 76% in CI), so only its words are matched.
            "It is behind: ",
            "% of the time has gone",
            "desktop: the history shows a goal's line",
            "goal-checkin: the goal waited for the person past 75% of its time",
        ],
        forbid: CHECKIN_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(300)),
        ..case("goal-checkin", "test=goal-checkin")
    },
    // G3: a goal waits for the person's answer to its question
    // (`kernel/src/goal_tests.rs`, `answer`). Kai's `goal_answer` asks on a card
    // with the exact words, and a no leaves the goal waiting; the person's own
    // line answers with no card, the planner is given the answer, and the goal
    // ends. The goal is never parked as paused.
    TestCase {
        expect: &[
            "up; goals agent",
            "goal-answer: y on the card set the goal",
            "is waiting for you: Which folder holds the reports?",
            "desktop: the panel shows the agents: goals waiting",
            "goal-answer: goal 1 waits for the person's answer",
            "goal-answer: Kai's goal_answer asks on the card with the exact words",
            "goal-answer: a no leaves goal 1 waiting",
            "goal-answer: the person's own line answered \"ok Done: goal 1 has your answer",
            "goals: goal 1 done",
            "goal-answer: the answer went to the planner and the goal ended",
        ],
        forbid: ANSWER_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(300)),
        ..case("goal-answer", "test=goal-answer")
    },
    // G2: resume after a stop (`kernel/src/goal_tests.rs`, `set`). Goal 1, set
    // for one step, stops on its steps; its resume asks with its own first
    // budget, and y runs one goal_extend, so it takes exactly one step more (its
    // log's third: the step its steps held is the second).
    // Goal 2, set for 500 steps by a minute from now, stops at its deadline;
    // its resume asks nothing and points to goal_extend(2, by=…).
    TestCase {
        expect: &[
            "goal-set: made notes/q3/a.txt",
            "up; goals agent",
            "goal-set: y set goal 1, for one step",
            "goal-set: y set goal 2, for 500 steps by a minute from now",
            "goals: goal 1 step 1 ran",
            "goals: goal 1 stopped (paused-steps)",
            "goal-set: goal 1 stopped on its steps",
            "goal-set: the resume asks to add goal 1's first budget with goal_extend(1)",
            // The step its steps held took number 2 in the goal's log.
            "goals: goal 1 step 3 ran",
            "goal-set: y gave goal 1 one step more, 2 in all, and it went on",
            "goals: goal 2 stopped (paused-deadline",
            "goal-set: goal 2 stopped at its deadline",
            "goal-set: resume goal 2 answered \"err Goal 2 is stopped: deadline",
            "goal-set: a steps stop resumed on one card with the goal's own budget, and a deadline stop pointed to goal_extend by",
        ],
        forbid: GOAL_SET_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(420)),
        ..case("goal-set", "test=goal-set")
    },
    // X1: the `maint` agent (`kernel/src/maint_tests.rs`). `crasher` is a
    // supervised service that faults every 1.5 s under the default restart policy
    // (its backoff grows to 1.6 s); `maint` reads the supervisor's records through
    // the shell, finds three restarts, and posts one line for the panel, shown
    // under its name. The loop goes on past the third restart and no second
    // proposal comes. Nothing is stopped or started on `maint`'s account: it has
    // no such step.
    TestCase {
        expect: &[
            "up; maint agent",
            "maint-propose: maint and the crasher are up",
            "maint: reading the system events after record",
            "maint: the model's state is ",
            "crasher restarted 3 times in 10 minutes. See whether it is running with ps?",
            "The CPU has been over 4% busy for 4 seconds. See what is running with ps?",
            "desktop: the panel shows the agents: maint working",
            "desktop: the history shows maint's line (75 characters)",
            "desktop: the history shows maint's line (73 characters)",
            "maint-propose: the crasher restarted 6 times and maint was still running",
            "maint-propose: one crash loop, one busy CPU, a proposal for each, and nothing changed",
        ],
        forbid: MAINT_FORBID,
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(300)),
        ..case("maint-propose", "test=maint-propose")
    },
];

/// [`super::FORBID`], a third proposal (one for the loop, one for the load), `maint`
/// failing to post, to read the services twice in a row (a read lost to the
/// supervisor's first start pass is let go), or to read the load, and the
/// supervisor stopping or restarting anything on request.
const MAINT_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "maint: proposal 3:",
    "maint: the services were not read",
    "maint: the load was not read",
    "the panel's line was not posted",
    "the panel was not given",
    "restarted on request",
    "stopped, so not restarted",
];

/// [`super::FORBID`], and the words the keys type into Settings: no line
/// may echo them, since the window, the card and the log name the memory by
/// its number. (Its first words are the person's own line, which the case
/// logs as it types it.)
const MEM_SETTINGS_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "imperial",
];

/// [`GOAL_FORBID`], and the third step's run: nobody answers its card.
const CHECKIN_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "goals: goal 1 paused",
    "goals: goal 1 failed",
    "the person said no",
    "goals: the shell's queue:",
    "not planned:",
    "goals: report ",
    "goals: goal 1 step 3 ran",
    "the panel's line was not posted",
    "the panel was not given",
];

/// [`super::FORBID`], what goes wrong for a goal, and a third step of goal 1:
/// the resume's one yes gives it one step more, never two.
const GOAL_SET_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "goals: goal 1 failed",
    "goals: goal 2 failed",
    "the person said no",
    "goals: the shell's queue:",
    "not planned:",
    "goals: report ",
    "goals: goal 1 step 4 ran",
    "goals: goal 3",
];

/// [`super::FORBID`], and what the goals agent says when a goal or a step
/// goes wrong: none of `goal-run`'s may.
/// `agent-net-budget` and `agent-net-wide`: what goes wrong in either. A
/// refused network is the point of `agent-net-wide`, so only
/// [`AGENT_RUN_FORBID`] forbids it.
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

/// `agent-pkg-run`: no card, ask or tier word for the agent's effect, and
/// nothing it asked for runs.
const AGENT_RUN_FORBID: &[&str] = &[
    "pkg: FAIL",
    // The shell asks the running agent for its rows; it answers at once.
    "agentfix did not answer a call in time",
    "agentfix did not answer in time; asking once more",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "agent badge",
    "agent net refused",
    "not installed:",
    "the agent faulted",
    "agentfix: effect 1 ran",
    "on the person's card",
    "ok asked",
    "waiting #",
    "ask #",
    "run #",
    "build-3 stopped",
];

const GOAL_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "goals: goal 1 paused",
    "goals: goal 1 failed",
    "the person said no",
    "goals: the shell's queue:",
    "not planned:",
    "goals: report ",
];

/// [`GOAL_FORBID`] but for the person's no, which this case gives to a card, and
/// with the question's telling to the shell, which must not fail.
const ANSWER_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "goals: goal 1 paused",
    "goals: goal 1 failed",
    "goals: the shell's queue:",
    "not planned:",
    "goals: report ",
    "question was not told",
    "not answered:",
];

/// [`super::FORBID`], and the boot outgrowing what `kabi::model::guest_mib`
/// counts for it: Models would then say a model fits that the boot refuses.
const LOCAL_ASK_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    "the boot outgrew kabi::model::GUEST_BOOT_MIB",
];

/// [`super::FORBID`], and the agent's answer giving way before it was under way:
/// `agent-preempt`'s person's line must come in the middle of the answer.
const PREEMPT_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    " gave way after 0 tokens",
];

/// [`PREEMPT_FORBID`], and `agent-spill`'s answer kept or brought back any way
/// but from the spill region.
const SPILL_FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    " gave way after 0 tokens",
    "started again from its prompt",
    "answer was not kept in ",
    " was refused (",
    " was not there",
    "is kept in the pool",
    "could not be scrubbed",
];
