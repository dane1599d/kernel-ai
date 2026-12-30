//! r251 on P4c-3: each retire of a name holds its own memories back, a
//! remove with no undo leaves bare `undo` where it is, and the counts an
//! install's undo asks with are whole.

use super::agentinstall::{SHA, allow, answer, hex, installed_entry};
use super::agentremove::installed;
use super::agentremove_r250::{REMEMBER, now_says, remembering};
use super::agentstep::step;
use super::memory::on_disk;
use super::*;

/// The memory agent `notes-agent`'s own entries changed.
fn its_memory(shell: &Shell) -> u64 {
    shell
        .log
        .entries()
        .filter(|e| e.agent.as_str() == "notes-agent")
        .flat_map(|e| e.changes.iter())
        .find_map(|c| match c.inverse {
            Some(crate::undo::Inverse::Memory { id, .. }) => Some(id),
            _ => None,
        })
        .expect("a memory of its own")
}

fn forget(id: u64) -> String {
    format!(r#"{{"name":"memory_forget","arguments":{{"id":{id}}}}}"#)
}

/// 1: the undo of a second remove lifts only its own retire: the first
/// instance's forgotten memory never comes back into the new one.
#[test]
fn an_older_retire_still_holds_its_memories_back() {
    let (host, mut shell) = remembering();
    let memory = its_memory(&shell);
    assert!(step(&mut shell, 5, &forget(memory)).starts_with("ok"));
    assert!(shell.eval("remove notes-agent").ok);
    let install = format!("agent-install notes-agent sha256={} badge=6", hex(&SHA));
    answer(
        &host,
        &install,
        Ok("notes-agent generation 3 from 2 as p-1"),
    );
    let asked = shell.eval("install notes-agent");
    assert!(allow(&host, &mut shell, &asked).ok);
    assert!(shell.eval("remove notes-agent").ok);
    answer(&host, "switch-back 3 4", Ok("generation 5"));
    answer(
        &host,
        "agent-run notes-agent badge=7",
        Ok("notes-agent as p-2"),
    );
    let back = shell.eval("undo");
    assert!(
        shell.roster_mut().by_name("notes-agent").is_some(),
        "{back:?}"
    );
    let old = shell.eval("undo notes-agent");
    assert!(!on_disk(&host).contains("notes folder"), "{old:?}");
}

/// 2: a remove with no undo says how to bring the agent back, not "undo",
/// and a bare `undo` stops there rather than reach an older entry.
#[test]
fn a_remove_with_no_undo_stops_a_bare_undo() {
    let (host, mut shell) = remembering();
    now_says(&host, "agent-remove notes-agent", Err("the disk is full"));
    let removed = shell.eval("remove notes-agent");
    assert!(
        !removed.text.ends_with(". undo")
            && removed
                .text
                .contains("`install notes-agent` brings it back"),
        "{removed:?}"
    );
    let undone = shell.eval("undo");
    assert!(
        !undone.ok
            && undone
                .text
                .contains("Can't undo removing agent notes-agent"),
        "{undone:?}"
    );
    assert!(on_disk(&host).contains("my sister is Ana"));
}

/// 3: a retired list that cannot be read is not written over: every
/// other record stays.
#[test]
fn an_unread_retired_list_is_not_written_over() {
    let (host, mut shell) = remembering();
    assert!(shell.eval("remove notes-agent").ok);
    host.memory_unread.set(true);
    shell.lift_retired("notes-agent");
    host.memory_unread.set(false);
    let retired = shell.retired().unwrap();
    assert!(
        retired.iter().any(|(n, _)| n == "notes-agent"),
        "{retired:?}"
    );
}

/// 4: the install's undo counts the trashed memories its own forgets
/// could bring back, and counts again at the typed `y`.
#[test]
fn undo_of_an_install_counts_trashed_memories_and_again_at_y() {
    let (host, mut shell) = remembering();
    let memory = its_memory(&shell);
    assert!(step(&mut shell, 5, &forget(memory)).starts_with("ok"));
    answer(&host, "switch-back 2 3", Ok("generation 4"));
    let id = installed_entry(&shell);
    let asked = shell.eval(&format!("undo {id}"));
    assert!(asked.text.contains("its 1 memories go"), "{asked:?}");
    let more = REMEMBER.replace("the notes folder is tidy", "the drafts are in notes");
    assert!(step(&mut shell, 5, &more).starts_with("ok"));
    let again = shell.eval("y");
    assert!(again.text.contains("its 2 memories go"), "{again:?}");
    assert!(shell.roster_mut().by_name("notes-agent").is_some());
    assert!(shell.eval("y").ok);
    assert!(shell.roster_mut().by_name("notes-agent").is_none());
}

/// Nit: an install's undo that will fail (the agent is no longer on the
/// roster at its badge) asks nothing first.
#[test]
fn an_install_undo_that_will_fail_asks_nothing() {
    let (_host, mut shell) = remembering();
    let agent = shell.roster_mut().by_name("notes-agent").unwrap().id();
    shell.keep_unsettled(agent, SHA);
    let id = installed_entry(&shell);
    let undone = shell.eval(&format!("undo {id}"));
    assert!(
        !undone.text.contains("Undo installing agent") && undone.text.contains("not on the roster"),
        "{undone:?}"
    );
}

/// Nit: a package no longer offered is kept, not "try undo again".
#[test]
fn a_reinstall_of_a_package_no_longer_offered_is_kept() {
    let (host, mut shell) = installed();
    assert!(shell.eval("remove notes-agent").ok);
    now_says(
        &host,
        "agent-manifest notes-agent",
        Err("no agent called notes-agent is installed or offered"),
    );
    let back = shell.eval("undo");
    assert!(
        !back.ok
            && back.text.contains("no longer offered")
            && !back.text.contains("try undo again"),
        "{back:?}"
    );
}
