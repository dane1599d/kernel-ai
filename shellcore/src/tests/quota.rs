//! The agent rows (F5): `agent_list` reads each agent's class, use today,
//! quota and state from llm; `agent_quota_set` lowering runs, raising asks on
//! the card, and undo puts the quota back.

use super::act::with_calls;
use super::memory::call;
use super::*;
use alloc::format;
use alloc::vec;
use termcore::menu::Menu;

/// llm's `quota-set` and `quota-list`, as the fake holds the quotas.
pub(super) fn fake_llm(host: &FakeHost, command: &str) -> Result<String, String> {
    let word = |q: Option<u32>| q.map_or_else(|| String::from("none"), |t| format!("{t}"));
    let mut quotas = host.quotas.borrow_mut();
    match command.split_once(' ') {
        None if command == "quota-list" => Ok(quotas
            .iter()
            .map(|(a, q)| format!("{a} background 0 {} idle", word(*q)))
            .collect::<Vec<_>>()
            .join("\n")),
        Some(("quota-set", rest)) => {
            let (agent, tokens) = rest.split_once(' ').ok_or("out of shape")?;
            let tokens = (tokens != "none").then(|| tokens.parse::<u32>().unwrap());
            let slot = quotas.get_mut(agent).ok_or("no such agent")?;
            Ok(word(core::mem::replace(slot, tokens)))
        }
        _ => Err(format!("unknown request {command:?}")),
    }
}

fn set(agent: &str, tokens: u32) -> Result<Call, ActError> {
    call(&format!(
        r#"{{"name":"agent_quota_set","arguments":{{"agent":"{agent}","tokens":{tokens}}}}}"#
    ))
}

fn quota(host: &FakeHost, agent: &str) -> Option<u32> {
    host.quotas.borrow()[agent]
}

#[test]
fn agent_list_reads_each_agents_class_use_quota_and_state() {
    let (host, mut shell) = with_calls(vec![call(r#"{"name":"agent_list","arguments":{}}"#)]);
    host.quotas
        .borrow_mut()
        .insert(String::from("goals"), Some(500));
    let listed = shell.eval("which agents are running");
    assert!(listed.ok, "{listed:?}");
    assert_eq!(
        listed.text,
        "goals (background): 0 tokens today, 500 tokens a day, idle\n\
         index (background): 0 tokens today, no quota, idle\n\
         maint (background): 0 tokens today, no quota, idle"
    );
}

#[test]
fn a_lowering_runs_a_raise_asks_and_undo_puts_each_back() {
    let (host, mut shell) = with_calls(vec![set("goals", 0), set("goals", 50_000)]);
    // From no quota, any quota lowers it: it runs.
    let lowered = shell.eval("set the quota of goals to 0 tokens a day");
    assert!(lowered.ok && lowered.confirm.is_none(), "{lowered:?}");
    assert_eq!(quota(&host, "goals"), Some(0));
    assert!(shell.log.text().contains("agent_quota_set"));
    // Up from 0: it asks on the card, and nothing changes until its yes.
    let asked = shell.eval("set the quota of goals to 50000 tokens a day");
    let id = asked.confirm.expect("a raise asks");
    assert_eq!(quota(&host, "goals"), Some(0));
    let menu = Menu::decode(&asked.to_wire()).expect("a card");
    assert_eq!(
        menu.question(),
        "Raise goals from 0 tokens a day with agent_quota_set(\"goals\", 50000)?"
    );
    // Only the card's Allow, its ONCE checked, sets it.
    let once = host.mint(id, menu.call());
    let done = shell.eval_console(&format!("answer {id} allow once={once}"));
    assert!(done.ok, "{done:?}");
    assert_eq!(quota(&host, "goals"), Some(50_000));
    // Undo puts the 0 back; undo again redoes the raise, from its inverse.
    assert!(shell.eval("undo").ok);
    assert_eq!(quota(&host, "goals"), Some(0));
    assert!(shell.eval("undo").ok);
    assert_eq!(quota(&host, "goals"), Some(50_000));
}

#[test]
fn a_denied_raise_changes_nothing() {
    let (host, mut shell) = with_calls(vec![set("maint", 10), set("maint", 20)]);
    let lowered = shell.eval("set the quota of maint to 10 tokens a day");
    assert!(lowered.ok && lowered.confirm.is_none(), "{lowered:?}");
    let asked = shell.eval("set the quota of maint to 20 tokens a day");
    let id = asked.confirm.expect("a raise asks");
    shell.eval_console(&format!("answer {id} deny"));
    assert_eq!(quota(&host, "maint"), Some(10));
}

/// An agent's step never sets or reads a quota, its own or another's, even
/// when its manifest names the rows: the quotas are the person's.
#[test]
fn an_agents_step_reaches_no_quota() {
    use super::agentstep::step;
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let manifest = kaiagent::Manifest::parse(
        "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions agent_list agent_quota_set\n\
         memory none\nnet none\n",
    )
    .unwrap();
    let badge = u64::from(shell.roster_mut().install(manifest).unwrap().badge());
    for row in [
        r#"{"name":"agent_list","arguments":{}}"#,
        r#"{"name":"agent_quota_set","arguments":{"agent":"goals","tokens":10000000}}"#,
    ] {
        let wire = step(&mut shell, badge, row);
        assert!(!wire.starts_with("ok "), "{wire}");
    }
    assert_eq!(quota(&host, "goals"), None);
}

/// A quota's undo reads back from the log's word.
#[test]
fn a_quota_undo_reads_back_from_its_word() {
    use crate::undo::{Inverse, Name, inverse_word, parse_inverse};
    for tokens in [None, Some(0), Some(50_000)] {
        let inverse = Inverse::Quota {
            agent: Name::new("goals").unwrap(),
            tokens,
        };
        let word = inverse_word(Some(inverse));
        assert_eq!(parse_inverse(&word), Some(Some(inverse)), "{word}");
    }
}
