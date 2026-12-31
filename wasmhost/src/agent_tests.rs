//! `kai:agent` for an agent package's component (row P3), through a
//! hand-written canonical-ABI guest: only the agent grant links it, an agent
//! links nothing past its world, the WIT's traps hold, a call that traps
//! queues nothing, and `on-event` gets each answer.

extern crate std;

use crate::agent::{AgentRequest, Event, MAX_LIMIT, MAX_MEMORY_TEXT, MAX_PROMPT, MAX_WAITING};
use crate::link::CoreTy;
use crate::{CoreInstance, Grants, IMPORTS, Limits, load_core, load_core_granted};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use appabi::{Func, Ty, Val};
use livecore::{Fault, Instance, Reason};

const LIMITS: Limits = Limits {
    fuel_call: 5_000_000,
    fuel_life: 20_000_000,
    memory_bytes: 2 * 1024 * 1024,
};

const AGENT: Grants = Grants {
    settings: false,
    shell_line: false,
    open_file: false,
    system: false,
    models: false,
    edit: false,
    files: false,
    net: false,
    agent: true,
};

/// The agent guest: `prompt(len, max)`, `search(len, limit)`, `remember(len)`
/// and `forget(id)` call the imports on the bytes at 1024 (`len` of them:
/// `x`s, or `\xff`s past 60000); `run` exports keep the last event's case,
/// ticket and result case, which `seen` reads back.
fn guest() -> Vec<u8> {
    let source = String::from(
        r#"(module
  (import "kai:agent/model@0.1.0" "prompt" (func $prompt (param i32 i32 i32) (result i32)))
  (import "kai:agent/model@0.1.0" "tokens-left" (func $left (result i64)))
  (import "kai:agent/memory@0.1.0" "search" (func $search (param i32 i32 i32) (result i32)))
  (import "kai:agent/memory@0.1.0" "remember" (func $remember (param i32 i32) (result i32)))
  (import "kai:agent/memory@0.1.0" "forget" (func $forget (param i64) (result i32)))
  (memory (export "memory") 3)
  (global $top (mut i32) (i32.const 140000))
  (global $case (mut i32) (i32.const -1))
  (global $ticket (mut i32) (i32.const -1))
  (global $result (mut i32) (i32.const -1))
  (global $started (mut i32) (i32.const 0))
  (func $fill (param $at i32) (param $byte i32) (param $len i32)
    local.get $at
    local.get $byte
    local.get $len
    memory.fill)
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $at i32)
    global.get $top
    local.set $at
    global.get $top
    local.get 3
    i32.add
    global.set $top
    local.get $at)
  (func (export "prompt") (param $len i32) (param $max i32) (result i32)
    (call $fill (i32.const 1024) (i32.const 120) (local.get $len))
    (call $prompt (i32.const 1024) (local.get $len) (local.get $max)))
  (func (export "bad-prompt") (result i32)
    (call $fill (i32.const 1024) (i32.const 255) (i32.const 4))
    (call $prompt (i32.const 1024) (i32.const 4) (i32.const 8)))
  (func (export "search") (param $len i32) (param $limit i32) (result i32)
    (call $fill (i32.const 1024) (i32.const 120) (local.get $len))
    (call $search (i32.const 1024) (local.get $len) (local.get $limit)))
  (func (export "remember") (param $len i32) (result i32)
    (call $fill (i32.const 1024) (i32.const 120) (local.get $len))
    (call $remember (i32.const 1024) (local.get $len)))
  (func (export "forget") (param $id i64) (result i32)
    (call $forget (local.get $id)))
  (func (export "prompt-then-trap")
    (call $fill (i32.const 1024) (i32.const 120) (i32.const 4))
    (drop (call $prompt (i32.const 1024) (i32.const 4) (i32.const 8)))
    unreachable)
  (func (export "left") (result i64) (call $left))
  (func (export "kai:agent/run@0.1.0#start")
    i32.const 1
    global.set $started)
  (func (export "kai:agent/run@0.1.0#stop")
    (call $fill (i32.const 1024) (i32.const 120) (i32.const 4))
    (drop (call $prompt (i32.const 1024) (i32.const 4) (i32.const 8))))
  (func (export "kai:agent/run@0.1.0#on-event") (param i32 i32 i32 i64 i32)
    local.get 0
    global.set $case
    local.get 1
    global.set $ticket
    local.get 2
    global.set $result)
  (func (export "seen") (result i32)
    global.get $case
    i32.const 16
    i32.shl
    global.get $ticket
    i32.const 8
    i32.shl
    i32.or
    global.get $result
    i32.or)
  (func (export "started") (result i32) global.get $started))"#,
    );
    wat::parse_str(source).unwrap()
}

fn agent() -> CoreInstance {
    load_core_granted(&guest(), LIMITS, None, AGENT).unwrap()
}

/// Calls the guest's own export `export` with `args`, each a `u32` or `u64`.
fn run(
    agent: &mut CoreInstance,
    export: &str,
    args: &[Val],
    result: Option<Ty>,
) -> Result<Option<Val>, Fault> {
    let params = args
        .iter()
        .map(|a| match a {
            Val::U64(_) => Ty::U64,
            _ => Ty::U32,
        })
        .collect();
    let func = Func {
        export: export.into(),
        params,
        result,
    };
    agent.call(&func, args)
}

fn ticket(agent: &mut CoreInstance, export: &str, args: &[Val]) -> Result<u32, Fault> {
    match run(agent, export, args, Some(Ty::U32))? {
        Some(Val::U32(ticket)) => Ok(ticket),
        other => panic!("{export} gave {other:?}"),
    }
}

fn seen(agent: &mut CoreInstance) -> (i32, i32, i32) {
    let Some(Val::U32(packed)) = run(agent, "seen", &[], Some(Ty::U32)).unwrap() else {
        panic!("seen");
    };
    let packed = packed as i32;
    (packed >> 16, (packed >> 8) & 0xff, packed & 0xff)
}

fn refused(result: Result<CoreInstance, Fault>) -> Fault {
    match result {
        Err(fault) => fault,
        Ok(_) => panic!("expected a fault"),
    }
}

#[test]
fn only_the_agent_grant_links_kai_agent() {
    let fault = refused(load_core(&guest(), LIMITS, None));
    assert_eq!(fault.reason, Reason::Link);
    assert!(
        fault.detail.contains("not loaded as one"),
        "{}",
        fault.detail
    );
    for other in [
        Grants {
            system: true,
            ..Grants::default()
        },
        Grants {
            models: true,
            ..Grants::default()
        },
        Grants {
            net: true,
            ..Grants::default()
        },
        Grants {
            settings: true,
            edit: true,
            files: true,
            shell_line: true,
            ..Grants::default()
        },
    ] {
        let fault = refused(load_core_granted(&guest(), LIMITS, None, other));
        assert_eq!(fault.reason, Reason::Link, "{other:?}");
    }
    let mut agent = agent();
    agent.agent_start().unwrap();
    assert_eq!(
        run(&mut agent, "started", &[], Some(Ty::U32)).unwrap(),
        Some(Val::U32(1))
    );
}

fn wat_ty(ty: &CoreTy) -> &'static str {
    match ty {
        CoreTy::I32 => "i32",
        CoreTy::I64 => "i64",
        CoreTy::F32 => "f32",
        CoreTy::F64 => "f64",
    }
}

/// Every `kai:` import past the agent world's own, at its own type, fails
/// to link for an agent, whatever else it imports.
#[test]
fn an_agent_links_nothing_past_its_world() {
    // `kai:net/http` is the agent world's from 0.1.1 (P5 task 14).
    let allowed = [
        "kai:app/log",
        "kai:app/clock",
        "kai:app/effects",
        "kai:net/http",
    ];
    let mut checked = 0;
    for entry in IMPORTS.iter().filter(|f| !allowed.contains(&f.interface)) {
        let params: Vec<&str> = entry.core_params.iter().map(wat_ty).collect();
        let results: Vec<&str> = entry.core_results.iter().map(wat_ty).collect();
        let source = format!(
            r#"(module
  (import "{}@{}.0" "{}" (func (param {}) (result {})))
  (memory (export "memory") 1)
  (func (export "kai:agent/run@0.1.0#start")))"#,
            entry.interface,
            entry.version,
            entry.name,
            params.join(" "),
            results.join(" "),
        );
        let module = wat::parse_str(source).unwrap();
        let fault = refused(load_core_granted(&module, LIMITS, None, AGENT));
        assert_eq!(fault.reason, Reason::Link, "{}", entry.interface);
        assert!(
            fault.detail.contains("not in an agent's world"),
            "{}: {}",
            entry.interface,
            fault.detail
        );
        checked += 1;
    }
    assert!(checked >= 20, "{checked} imports");
}

#[test]
fn requests_queue_with_tickets_and_are_taken_once() {
    let mut agent = agent();
    let p = ticket(&mut agent, "prompt", &[Val::U32(5), Val::U32(64)]).unwrap();
    let s = ticket(&mut agent, "search", &[Val::U32(3), Val::U32(4)]).unwrap();
    let r = ticket(&mut agent, "remember", &[Val::U32(2)]).unwrap();
    assert_eq!(
        agent.take_agent(),
        [
            AgentRequest::Prompt {
                ticket: p,
                text: "xxxxx".into(),
                max_tokens: 64
            },
            AgentRequest::Search {
                ticket: s,
                query: "xxx".into(),
                limit: 4
            },
            AgentRequest::Remember {
                ticket: r,
                text: "xx".into()
            },
        ]
    );
    assert!(agent.take_agent().is_empty());
    agent.set_tokens_left(1234);
    assert_eq!(
        run(&mut agent, "left", &[], Some(Ty::U64)).unwrap(),
        Some(Val::U64(1234))
    );
}

fn traps(agent: &mut CoreInstance, export: &str, args: &[Val]) -> String {
    match ticket(agent, export, args) {
        Err(fault) => fault.detail,
        Ok(t) => panic!("{export}({args:?}) gave ticket {t}"),
    }
}

/// The WIT's traps: oversize text, 0 tokens, a limit out of range, text
/// that is not UTF-8, and a third waiting request of a kind.
#[test]
fn hostile_calls_trap_and_queue_nothing() {
    let mut agent = agent();
    let over = (MAX_PROMPT + 1) as u32;
    assert!(traps(&mut agent, "prompt", &[Val::U32(over), Val::U32(8)]).contains("bytes"));
    assert!(traps(&mut agent, "prompt", &[Val::U32(4), Val::U32(0)]).contains("max-tokens is 0"));
    let over = (MAX_MEMORY_TEXT + 1) as u32;
    assert!(traps(&mut agent, "search", &[Val::U32(over), Val::U32(4)]).contains("bytes"));
    assert!(traps(&mut agent, "remember", &[Val::U32(over)]).contains("bytes"));
    for limit in [0, MAX_LIMIT + 1, u32::MAX] {
        assert!(traps(&mut agent, "search", &[Val::U32(3), Val::U32(limit)]).contains("limit"));
    }
    assert!(traps(&mut agent, "bad-prompt", &[]).contains("UTF-8"));
    assert!(
        agent.take_agent().is_empty(),
        "a trapped call queues nothing"
    );
    // A prompt that a call then traps after is not sent, and holds no place.
    assert!(run(&mut agent, "prompt-then-trap", &[], None).is_err());
    assert!(agent.take_agent().is_empty());
    for _ in 0..MAX_WAITING {
        ticket(&mut agent, "prompt", &[Val::U32(4), Val::U32(8)]).unwrap();
        ticket(&mut agent, "forget", &[Val::U64(3)]).unwrap();
    }
    // Taken is not answered: they still wait.
    let taken = agent.take_agent();
    assert_eq!(taken.len(), 2 * MAX_WAITING);
    assert!(traps(&mut agent, "prompt", &[Val::U32(4), Val::U32(8)]).contains("wait for the host"));
    assert!(traps(&mut agent, "forget", &[Val::U64(3)]).contains("wait for the host"));
    // An answer frees its place, for its own kind only.
    agent
        .agent_event(Event::ModelDone(taken[0].ticket(), Ok("hi".into())))
        .unwrap();
    ticket(&mut agent, "prompt", &[Val::U32(4), Val::U32(8)]).unwrap();
    assert!(traps(&mut agent, "forget", &[Val::U64(3)]).contains("wait for the host"));
}

#[test]
fn each_answer_reaches_on_event_as_its_case() {
    let mut agent = agent();
    let found = vec![(3, String::from("the notes folder is tidy"))];
    for (event, case, ok) in [
        (Event::ModelDone(7, Ok("an answer".into())), 0, 0),
        (
            Event::ModelDone(7, Err("Over quota: helper used 100 tokens today".into())),
            0,
            1,
        ),
        (Event::MemoryFound(8, Ok(found)), 1, 0),
        (Event::MemoryRemembered(9, Ok(12)), 2, 0),
        (Event::MemoryForgotten(10, Err("no memory 4".into())), 3, 1),
        (
            Event::EffectDone(
                11,
                Err("refused: the agent's grants do not include that action".into()),
            ),
            4,
            1,
        ),
        (
            Event::EffectDone(12, Ok("x".repeat(kabi::MAX_MESSAGE + 1))),
            4,
            1,
        ),
    ] {
        let ticket = match &event {
            Event::ModelDone(t, _) | Event::MemoryFound(t, _) | Event::MemoryRemembered(t, _) => *t,
            Event::MemoryForgotten(t, _) | Event::EffectDone(t, _) => *t,
        };
        agent.agent_event(event).unwrap();
        assert_eq!(seen(&mut agent), (case, ticket as i32, ok));
    }
}

/// `stop`: nothing it queues is run.
#[test]
fn what_stop_queues_is_dropped() {
    let mut agent = agent();
    agent.agent_stop().unwrap();
    assert!(agent.take_agent().is_empty());
    // Nor does it hold a place among those waiting.
    for _ in 0..MAX_WAITING {
        ticket(&mut agent, "prompt", &[Val::U32(4), Val::U32(8)]).unwrap();
    }
}

/// What an agent may import is the agent world's, at its version: a new
/// version of `kai:agent` or `kai:app` comes in through the tables, and
/// this fails until the hand list is looked at again.
#[test]
fn may_import_is_the_agent_worlds_own_at_its_version() {
    for entry in crate::agent_tables::AGENT_IMPORTS {
        assert!(
            crate::agent::may_import(entry.interface),
            "{}",
            entry.interface
        );
        assert_eq!(entry.version, "0.1", "{}", entry.interface);
    }
    let app = IMPORTS
        .iter()
        .filter(|f| crate::agent::may_import(f.interface));
    let mut seen = 0;
    for entry in app {
        assert!(
            [
                "kai:app/log",
                "kai:app/clock",
                "kai:app/effects",
                "kai:net/http"
            ]
            .contains(&entry.interface),
            "{}",
            entry.interface
        );
        assert_eq!(entry.version, "0.1", "{}", entry.interface);
        seen += 1;
    }
    assert!(seen >= 4, "kai:net/http is the agent world's from 0.1.1");
}

/// rc47: a prompt over one message and within the frozen WIT's 16 KiB is
/// queued, not trapped: the host answers it with an error (`agentwire`).
#[test]
fn a_prompt_past_one_message_queues_and_only_past_16_kib_traps() {
    let mut agent = agent();
    let mid = (kabi::MAX_MESSAGE + 1) as u32;
    ticket(&mut agent, "prompt", &[Val::U32(mid), Val::U32(8)]).unwrap();
    assert_eq!(crate::agent::MAX_PROMPT, 16_384);
}
