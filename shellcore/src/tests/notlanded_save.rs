//! A change made outside a typed line whose file action `fs` did not commit
//! (#1306's M5): the editor's save is an error, never a save; an agent's
//! asked step is told it did not land.

use super::agentstep::step;
use super::*;
use crate::door::DOOR_APP;

#[test]
fn an_editor_save_that_did_not_land_is_an_error() {
    let host = FakeHost::new();
    host.files
        .borrow_mut()
        .insert("todo.txt".into(), "old\n".into());
    let mut shell = shell(&host);
    host.one_action.set(true);
    host.commit_refused.set(true);
    let saved = shell.door_write(DOOR_APP, "/home/user/todo.txt", b"new\n", false, true);
    let why = saved.unwrap_err();
    assert!(
        why.starts_with("/home/user/todo.txt was not saved: "),
        "{why}"
    );
    assert!(why.contains("did not land"), "{why}");
    assert_eq!(host.files.borrow()["todo.txt"], "old\n");
    // Its entry names no file change: an undo of it restores nothing.
    let id = shell.log.last_id();
    let entry = shell.log.get(id).unwrap();
    assert!(entry.changes.is_empty(), "{entry:?}");
    assert!(entry.outcome.contains("did not land"), "{}", entry.outcome);
    // The next save lands, and says nothing of the last.
    host.commit_refused.set(false);
    shell
        .door_write(DOOR_APP, "/home/user/todo.txt", b"newer\n", false, true)
        .unwrap();
    assert_eq!(host.files.borrow()["todo.txt"], "newer\n");
}

#[test]
fn an_agents_asked_file_step_that_did_not_land_is_told_so() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let manifest = kaiagent::Manifest::parse(
        "kai-app 1\nid files-agent\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions fs_create\n\
         memory none\nnet none\n",
    )
    .unwrap();
    let badge = u64::from(shell.roster_mut().install(manifest).unwrap().badge());
    host.one_action.set(true);
    let create = r#"{"name":"fs_create","arguments":{"path":"a.txt","text":"x"}}"#;
    let asked = step(&mut shell, badge, create);
    assert!(asked.starts_with("ok asked "), "{asked}");
    let card = shell.eval_console(termcore::menu::TAKE_CARD);
    let menu = termcore::menu::Menu::decode(&card.to_wire()).expect("the agent's card");
    let once = host.mint(menu.id, menu.call());
    host.commit_refused.set(true);
    let ran = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert!(!ran.ok && ran.text.contains("did not land"), "{ran:?}");
    let told = step(&mut shell, badge, &format!("wait {}", menu.id));
    // Failed, not "not run": the refused write is no no of the person's.
    assert!(
        told.starts_with(&format!("err failed #{}:", menu.id)) && told.contains("did not land"),
        "{told}"
    );
    assert!(host.files.borrow().is_empty());
}

#[test]
fn a_save_whose_commit_got_no_answer_may_not_have_landed() {
    let host = FakeHost::new();
    host.files
        .borrow_mut()
        .insert("todo.txt".into(), "old\n".into());
    let mut shell = shell(&host);
    host.one_action.set(true);
    host.commit_unknown.set(true);
    let saved = shell.door_write(DOOR_APP, "/home/user/todo.txt", b"new\n", false, true);
    let why = saved.unwrap_err();
    assert!(
        why.starts_with("/home/user/todo.txt may not have been saved: "),
        "{why}"
    );
    assert!(why.contains("no answer"), "{why}");
    // Not a loss: the entry keeps its change, for an undo if it did land, and
    // its outcome says it is unconfirmed.
    let entry = shell.log.get(shell.log.last_id()).unwrap();
    assert!(!entry.changes.is_empty(), "{entry:?}");
    assert!(
        entry.outcome.contains("may not have landed"),
        "{}",
        entry.outcome
    );
    // The next save is its own: it lands and says nothing of the last.
    shell
        .door_write(DOOR_APP, "/home/user/todo.txt", b"newer\n", false, true)
        .unwrap();
}

#[test]
fn a_typed_line_whose_commit_got_no_answer_is_not_told_done() {
    let json = r#"{"name":"script","arguments":{"code":"fs_write(\"a.txt\", \"one\");"}}"#;
    let (host, mut shell) =
        super::act::with_calls(alloc::vec![Ok(llmproto::act::parse(json).unwrap())]);
    host.one_action.set(true);
    host.commit_unknown.set(true);
    let reply = shell.eval_console("write a.txt");
    assert!(!reply.ok, "{}", reply.text);
    assert!(reply.text.contains("may not have landed"), "{}", reply.text);
}

/// A Commit that got no answer and was really dropped: `fs` hands its number
/// to the next action, and the log must not carry the number twice.
#[test]
fn a_dropped_commit_with_no_answer_does_not_give_two_entries_one_txn() {
    let host = FakeHost::new();
    host.files
        .borrow_mut()
        .insert("a.txt".into(), "old a\n".into());
    host.files
        .borrow_mut()
        .insert("b.txt".into(), "old b\n".into());
    let mut shell = shell(&host);
    host.one_action.set(true);
    host.commit_unknown.set(true);
    host.unknown_dropped.set(true);
    let first = shell.door_write(DOOR_APP, "/home/user/a.txt", b"new a\n", false, true);
    assert!(first.unwrap_err().contains("may not have been saved"));
    let first_id = shell.log.last_id();
    // fs hands the dropped number out again: this save is refused, and the
    // first entry is told it did not land.
    let second = shell.door_write(DOOR_APP, "/home/user/b.txt", b"new b\n", false, true);
    assert!(second.unwrap_err().contains("handed out again"));
    assert_eq!(host.files.borrow()["b.txt"], "old b\n");
    let first = shell.log.get(first_id).unwrap();
    assert!(first.changes.is_empty(), "{first:?}");
    assert!(first.outcome.contains("did not land"), "{}", first.outcome);
    // The number is free again: the next save lands under it, alone.
    shell
        .door_write(DOOR_APP, "/home/user/b.txt", b"new b\n", false, true)
        .unwrap();
    let txns: alloc::vec::Vec<u64> = shell
        .log
        .entries()
        .flat_map(|e| &e.changes)
        .filter_map(|c| match c.inverse {
            Some(crate::undo::Inverse::Fs { txn }) => Some(txn),
            _ => None,
        })
        .collect();
    assert_eq!(txns.len(), 1, "{txns:?}");
}

/// The same no answer when the Commit did land: the next action has the next
/// number, nothing is lost, and the first entry keeps its change.
#[test]
fn a_commit_with_no_answer_that_landed_leaves_the_next_save_alone() {
    let host = FakeHost::new();
    host.files
        .borrow_mut()
        .insert("a.txt".into(), "old a\n".into());
    let mut shell = shell(&host);
    host.one_action.set(true);
    host.commit_unknown.set(true);
    let first = shell.door_write(DOOR_APP, "/home/user/a.txt", b"new a\n", false, true);
    assert!(first.unwrap_err().contains("may not have been saved"));
    shell
        .door_write(DOOR_APP, "/home/user/a.txt", b"newer a\n", false, true)
        .unwrap();
    assert_eq!(host.files.borrow()["a.txt"], "newer a\n");
}
