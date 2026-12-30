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
            let before = word(core::mem::replace(slot, tokens));
            match host.quota_late.get() {
                true => Err(String::from("llm did not answer (Timeout)")),
                false => Ok(before),
            }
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

/// llm forgetting every quota, as when it restarts.
fn llm_restarts(host: &FakeHost) {
    for quota in host.quotas.borrow_mut().values_mut() {
        *quota = None;
    }
}

/// A lowering is saved, and llm is told it again once it has lost it; undo
/// saves the quota it put back.
#[test]
fn a_lowering_survives_llms_restart_and_undo_is_saved_too() {
    let (host, mut shell) = with_calls(vec![set("goals", 0)]);
    assert!(shell.eval("set the quota of goals to 0 tokens a day").ok);
    let saved = host.quotas_file.borrow().clone();
    assert_eq!(saved.as_deref(), Some("kai-quotas 1\ngoals 0\n"));
    llm_restarts(&host);
    shell.replay_quotas();
    assert_eq!(quota(&host, "goals"), Some(0));
    // Within REPLAY_NS nothing is asked again; past it, it is.
    llm_restarts(&host);
    shell.replay_quotas();
    assert_eq!(quota(&host, "goals"), None);
    host.clock
        .set(host.clock.get() + crate::quotastore::REPLAY_NS);
    shell.replay_quotas();
    assert_eq!(quota(&host, "goals"), Some(0));
    // A new shell reads the file, as at boot.
    let mut again = super::shell(&host);
    *host.quotas_file.borrow_mut() = saved;
    llm_restarts(&host);
    again.replay_quotas();
    assert_eq!(quota(&host, "goals"), Some(0));
    assert!(shell.eval("undo").ok);
    let lifted = host.quotas_file.borrow().clone();
    assert_eq!(lifted.as_deref(), Some("kai-quotas 1\n"));
}

/// With no quota saved, llm is not asked, and a quota it holds is left alone.
#[test]
fn with_nothing_saved_replay_changes_nothing() {
    let (host, mut shell) = with_calls(vec![]);
    host.quotas
        .borrow_mut()
        .insert(String::from("maint"), Some(7));
    shell.replay_quotas();
    assert_eq!(quota(&host, "maint"), Some(7));
    // A file out of shape is no quota, never a guess.
    *host.quotas_file.borrow_mut() = Some(String::from("kai-quotas 1\ngoals lots\n"));
    let mut again = super::shell(&host);
    llm_restarts(&host);
    again.replay_quotas();
    assert_eq!(quota(&host, "goals"), None);
}

/// A lowering that could not be saved still holds, and says until when.
#[test]
fn an_unsaved_lowering_says_it_holds_until_llm_restarts() {
    let (host, mut shell) = with_calls(vec![set("goals", 0)]);
    host.quotas_write_fails.set(true);
    let lowered = shell.eval("set the quota of goals to 0 tokens a day");
    assert!(lowered.ok, "{lowered:?}");
    assert!(
        lowered.text.contains("it holds until llm restarts"),
        "{lowered:?}"
    );
    assert_eq!(quota(&host, "goals"), Some(0));
}

/// A file that could not be read is never written over: the lowerings in it
/// are kept, and the new one says it holds until llm restarts.
#[test]
fn a_quota_file_that_could_not_be_read_is_never_written_over() {
    let (host, mut shell) = with_calls(vec![set("goals", 0)]);
    let saved = Some(String::from("kai-quotas 1\nmaint 100\n"));
    *host.quotas_file.borrow_mut() = saved.clone();
    host.quotas_read_fails.set(true);
    let lowered = shell.eval("set the quota of goals to 0 tokens a day");
    assert!(lowered.ok, "{lowered:?}");
    assert!(
        lowered.text.contains("it holds until llm restarts"),
        "{lowered:?}"
    );
    assert_eq!(*host.quotas_file.borrow(), saved);
    assert_eq!(quota(&host, "goals"), Some(0));
}

/// An agent llm does not know keeps its line, unreplayed; a file out of
/// shape is told to the person.
#[test]
fn an_unknown_agents_line_is_kept_and_a_bad_file_is_told() {
    let (host, mut shell) = with_calls(vec![set("goals", 0)]);
    *host.quotas_file.borrow_mut() =
        Some(String::from("kai-quotas 1\nweather-agent 300\nmaint 100\n"));
    llm_restarts(&host);
    shell.replay_quotas();
    assert_eq!(quota(&host, "maint"), Some(100));
    assert!(shell.eval("set the quota of goals to 0 tokens a day").ok);
    let file = host.quotas_file.borrow().clone().unwrap();
    assert_eq!(
        file,
        "kai-quotas 1\ngoals 0\nmaint 100\nweather-agent 300\n"
    );
    // Out of shape: the person hears of it.
    *host.quotas_file.borrow_mut() = Some(String::from("kai-quotas 1\ngoals lots\n"));
    let mut again = super::shell(&host);
    again.replay_quotas();
    assert!(
        again.notices.iter().any(|n| n.contains("out of shape")),
        "{:?}",
        again.notices
    );
}
/// r226: the model's own `undo` never raises or lifts a quota; the person's
/// typed `undo` may.
#[test]
fn the_models_undo_never_raises_a_quota() {
    let (host, mut shell) = with_calls(vec![
        set("goals", 0),
        call(r#"{"name":"undo","arguments":{"steps":1}}"#),
    ]);
    assert!(shell.eval("set the quota of goals to 0 tokens a day").ok);
    let refused = shell.eval("never mind that");
    assert!(!refused.ok, "{refused:?}");
    assert!(refused.text.contains("only you may undo"), "{refused:?}");
    assert_eq!(quota(&host, "goals"), Some(0));
    assert!(shell.eval("undo").ok);
    assert_eq!(quota(&host, "goals"), None);
}

/// r226 and rc49: a goal's scope never takes in an agent row, which its
/// ceiling would refuse, and a goal line that says "tokens" or "quota" still
/// gets its card: the words are a goal's budget, not the quota row.
#[test]
fn a_goal_that_says_tokens_or_quota_gets_its_card_and_no_agent_row() {
    for line in [
        "keep tidying the files in notes/q3 for the next two hours, at most 5000 tokens",
        "keep tidying the files in notes/q3 within my quota",
    ] {
        let scope = crate::goalscope::scope(line, |_| Ok(()));
        let scope = scope.unwrap_or_else(|why| panic!("{line}: {why}"));
        assert!(
            !scope.rows.iter().any(|r| r.starts_with("agent_")),
            "{line}: {scope:?}"
        );
    }
    let (_, mut shell) = with_calls(vec![call(
        r#"{"name":"goal_set","arguments":{"text":"tidy the files in notes/q3","steps":10,"tokens":5000,"wall":"2h"}}"#,
    )]);
    let asked = shell
        .eval("keep tidying the files in notes/q3 for the next two hours, at most 5000 tokens");
    assert!(asked.text.starts_with("menu 1 added\nGoal: "), "{asked:?}");
}

/// r226: undo puts a quota back only while llm still holds what the change
/// left; moved since (llm's restart), it asks first.
#[test]
fn undo_of_a_quota_moved_since_asks_first() {
    let (host, mut shell) = with_calls(vec![set("goals", 0)]);
    assert!(shell.eval("set the quota of goals to 0 tokens a day").ok);
    host.quotas
        .borrow_mut()
        .insert(String::from("goals"), Some(77));
    let asked = shell.eval("undo");
    assert!(asked.text.ends_with("y/n"), "{asked:?}");
    assert_eq!(quota(&host, "goals"), Some(77));
}

/// r226: a lowering that asks says so, not "Raise".
#[test]
fn an_asked_lowering_is_worded_as_one() {
    let (_, mut shell) = with_calls(vec![set("goals", 10)]);
    let asked = shell.eval("make goals use less");
    let menu = Menu::decode(&asked.to_wire()).expect("a vague line asks");
    assert!(
        menu.question().starts_with("Lower goals from no quota"),
        "{}",
        menu.question()
    );
}

/// r226: a `quota-set` llm took but answered too late is logged, with its
/// undo, once llm is seen to hold it.
#[test]
fn a_late_answer_is_logged_once_llm_holds_it() {
    let (host, mut shell) = with_calls(vec![set("goals", 0)]);
    host.quota_late.set(true);
    let lowered = shell.eval("set the quota of goals to 0 tokens a day");
    assert!(lowered.ok, "{lowered:?}");
    assert!(shell.log.text().contains("agent_quota_set"));
    host.quota_late.set(false);
    assert!(shell.eval("undo").ok);
    assert_eq!(quota(&host, "goals"), None);
}
