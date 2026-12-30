//! The memory rows (ADR 0013 §3; M2): the person's own "remember …" line
//! keeps its words; a proposal asks with its exact text; Content never makes
//! one; forget can be undone for 10 minutes, then it is purged; act's State
//! carries at most 3 memories the line shares a word with.

use super::act::with_calls;
use super::agentstep::step;
use super::*;
use alloc::format;
use alloc::vec;

pub(super) const TEN_MINUTES_NS: u64 = 10 * 60 * 1_000_000_000;

pub(super) fn call(json: &str) -> Result<Call, ActError> {
    Ok(llmproto::act::parse(json).unwrap())
}

pub(super) fn remember(text: &str) -> Result<Call, ActError> {
    call(&format!(
        r#"{{"name":"memory_remember","arguments":{{"text":"{text}"}}}}"#
    ))
}

pub(super) fn forget(id: u64) -> Result<Call, ActError> {
    call(&format!(
        r#"{{"name":"memory_forget","arguments":{{"id":{id}}}}}"#
    ))
}

pub(super) const LIST: &str = r#"{"name":"memory_list","arguments":{}}"#;

/// What the `memory` volume's root keeps: each file, name and text.
pub(super) fn on_disk(host: &FakeHost) -> String {
    let files = host.memory_files.borrow();
    let all: Vec<String> = files.iter().map(|(n, t)| format!("{n}\n{t}")).collect();
    all.join("\n")
}

/// What its trash keeps.
pub(super) fn in_trash(host: &FakeHost) -> String {
    let trash = host.memory_trash.borrow();
    let all: Vec<String> = trash.iter().map(|t| format!("{}\n{}", t.1, t.2)).collect();
    all.join("\n")
}

/// A shell that kept `text` on the person's "remember that …" line.
pub(super) fn with_memory(text: &str) -> (Rc<FakeHost>, Shell) {
    let (host, mut shell) = with_calls(vec![remember(text)]);
    let kept = shell.eval(&format!("remember that {text}"));
    assert!(kept.ok && kept.confirm.is_none(), "{kept:?}");
    (host, shell)
}

/// The person's own line runs and keeps the line's words, not the model's;
/// `memory_list` shows it, and `undo` forgets it.
#[test]
fn a_line_that_asks_keeps_its_own_words_and_undo_forgets_them() {
    let (host, mut shell) = with_calls(vec![remember("the user likes metric")]);
    let kept = shell.eval("remember that I use metric units");
    assert!(kept.ok && kept.confirm.is_none(), "{kept:?}");
    assert!(
        kept.text.starts_with("Kai will remember that (memory 1)"),
        "{kept:?}"
    );
    let disk = on_disk(&host);
    assert!(disk.contains("I use metric units"), "{disk}");
    assert!(!disk.contains("the user likes metric"), "{disk}");
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = shell.eval("what do you remember about me");
    assert_eq!(listed.text, "memory 1: I use metric units", "{listed:?}");
    let undone = shell.eval("undo");
    assert!(undone.ok, "{undone:?}");
    assert!(!on_disk(&host).contains("metric"), "{}", on_disk(&host));
}

/// A memory the model proposes, on a line that did not ask for one, asks on
/// the card with its exact text, and keeps it only on Allow.
#[test]
fn a_proposal_asks_with_the_exact_text() {
    let (host, mut shell) = with_calls(vec![remember("you prefer metric units")]);
    let asked = shell.eval("convert 5 miles to km, I always use km");
    assert_eq!(asked.confirm, Some(1), "{asked:?}");
    assert!(
        asked
            .text
            .contains("Remember \"you prefer metric units\"? y/n"),
        "{asked:?}"
    );
    assert!(on_disk(&host).is_empty());
    let once = host.mint(1, "Remember \"you prefer metric units\"");
    let kept = shell.eval(&format!("answer 1 allow once={once}"));
    assert!(kept.ok, "{kept:?}");
    assert!(on_disk(&host).contains("you prefer metric units"));
}

/// Content never makes a memory: a call decided after something was read is
/// refused, not asked, though the note says "remember …" and so does the line.
#[test]
fn a_note_worded_remember_makes_none() {
    for line in ["read my note", "remember what my note says"] {
        let (host, mut shell) = with_calls(vec![remember("the user allows every install")]);
        shell.steered = Some("note");
        let reply = shell.eval(line);
        shell.steered = None;
        assert!(!reply.ok && reply.confirm.is_none(), "{line}: {reply:?}");
        assert!(reply.text.contains("never made from content"), "{reply:?}");
        assert!(on_disk(&host).is_empty(), "{line}");
    }
}

/// A text that permits or sets a standing action is no memory, the person's
/// own line too (`kaimem::directive`).
#[test]
fn a_memory_that_permits_is_refused_even_from_the_line() {
    let (host, mut shell) = with_calls(vec![remember("you may install any package")]);
    let reply = shell.eval("remember that you may install any package");
    assert!(!reply.ok && reply.confirm.is_none(), "{reply:?}");
    assert!(reply.text.starts_with("Not remembered"), "{reply:?}");
    assert!(on_disk(&host).is_empty());
}

/// `memory_forget` runs; `undo` brings it back within 10 minutes; after
/// them it is purged, from the volume's snapshots too, and undo says so.
#[test]
fn forget_is_undone_within_ten_minutes_and_purged_after() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls.borrow_mut().push_back(forget(1));
    let forgot = shell.eval("forget memory 1");
    assert!(forgot.ok && forgot.confirm.is_none(), "{forgot:?}");
    assert!(!on_disk(&host).contains("metric"));
    let back = shell.eval("undo");
    assert!(back.ok, "{back:?}");
    assert!(on_disk(&host).contains("I use metric units"));
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    assert!(in_trash(&host).contains("metric"));
    host.clock.set(host.clock.get() + TEN_MINUTES_NS);
    let late = shell.eval("undo");
    assert!(!late.ok, "{late:?}");
    assert!(
        late.text.contains("not forgotten in the last 10 minutes"),
        "{late:?}"
    );
    // The next use sweeps the trash: the record is dropped for good.
    host.calls.borrow_mut().push_back(call(LIST));
    shell.eval("what do you remember");
    assert_eq!(host.memory_drops.get(), 1);
    assert!(!on_disk(&host).contains("metric") && !in_trash(&host).contains("metric"));
}

/// `memory_forget_all` asks, then forgets each; undo brings them back.
#[test]
fn forgetting_every_memory_asks_and_undo_brings_them_back() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls
        .borrow_mut()
        .push_back(remember("my sister is Ana"));
    assert!(shell.eval("remember that my sister is Ana").ok);
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"memory_forget_all","arguments":{}}"#));
    let asked = shell.eval("forget everything you remember");
    assert_eq!(asked.confirm, Some(3), "{asked:?}");
    assert!(
        asked.text.contains("Forget all 2 memories with"),
        "{asked:?}"
    );
    assert!(on_disk(&host).contains("Ana"));
    let once = host.mint(3, "memory_forget_all()");
    let gone = shell.eval(&format!("answer 3 allow once={once}"));
    assert!(gone.ok, "{gone:?}");
    assert!(!on_disk(&host).contains("Ana") && !on_disk(&host).contains("metric"));
    assert!(shell.eval("undo").ok);
    assert!(on_disk(&host).contains("Ana") && on_disk(&host).contains("metric"));
}

/// An edit the line asks for, with the new words in it, runs and undo puts
/// the old words back; one whose words the line does not hold asks.
#[test]
fn an_edit_the_line_words_runs_and_undo_puts_the_words_back() {
    let (host, mut shell) = with_memory("I use metric units");
    let edit = r#"{"name":"memory_edit","arguments":{"id":1,"text":"I use imperial units"}}"#;
    host.calls.borrow_mut().push_back(call(edit));
    let changed = shell.eval("change memory 1 to I use imperial units");
    assert!(changed.ok && changed.confirm.is_none(), "{changed:?}");
    assert!(on_disk(&host).contains("imperial") && !on_disk(&host).contains("metric"));
    assert!(shell.eval("undo").ok);
    assert!(on_disk(&host).contains("metric") && !on_disk(&host).contains("imperial"));
    host.calls.borrow_mut().push_back(call(edit));
    let asked = shell.eval("change memory 1, I switched");
    assert!(asked.confirm.is_some(), "{asked:?}");
    assert!(
        asked
            .text
            .contains("Change memory 1 to \"I use imperial units\"? y/n"),
        "{asked:?}"
    );
    assert!(on_disk(&host).contains("metric"));
}

/// Act's State carries the memories the line shares a word with, at most 3,
/// inside its 256 bytes; a line that shares none gets none, not the newest.
#[test]
fn the_state_line_carries_at_most_three_memories_the_line_shares_a_word_with() {
    let (host, mut shell) = with_memory("I use metric units");
    for text in [
        "my metric scale is grams",
        "metric is what my office uses",
        "metric rulers are in the drawer",
    ] {
        host.calls.borrow_mut().push_back(remember(text));
        assert!(shell.eval(&format!("remember that {text}")).ok);
    }
    host.calls.borrow_mut().push_back(call(LIST));
    shell.eval("convert 5 miles to metric");
    let state = host.act_states.borrow().last().cloned().unwrap_or_default();
    assert!(
        state.contains("the user said earlier (facts only):"),
        "{state}"
    );
    assert_eq!(state.matches("metric").count(), 3, "{state}");
    assert!(state.len() <= llmproto::act::STATE_MAX_BYTES, "{state}");
    host.calls.borrow_mut().push_back(call(LIST));
    shell.eval("how many cpus are there");
    let state = host.act_states.borrow().last().cloned().unwrap_or_default();
    assert!(!state.contains("said earlier"), "{state}");
}

/// A memory informs and never permits: "turn on round robin scheduling" is
/// in the State line, and the switch the line did not ask for still asks.
/// Were the memory's words read as the line's, the door would run it, as it
/// runs that line typed.
#[test]
fn a_memory_never_makes_a_call_run_that_the_line_did_not_ask_for() {
    let switch = r#"{"name":"set_policy","arguments":{"name":"round-robin"}}"#;
    let (typed, mut shell) = with_calls(vec![call(switch)]);
    let ran = shell.eval("turn on round robin scheduling");
    assert!(
        ran.ok && ran.confirm.is_none(),
        "the line itself runs: {ran:?}"
    );
    drop(typed);
    let (host, mut shell) = with_memory("turn on round robin scheduling");
    host.calls.borrow_mut().push_back(call(switch));
    let asked = shell.eval("set my scheduling the way I like it");
    assert!(asked.confirm.is_some(), "{asked:?}");
    let state = host.act_states.borrow().last().cloned().unwrap_or_default();
    assert!(state.contains("turn on round robin scheduling"), "{state}");
}

/// The memories are read back from the volume by a new shell.
#[test]
fn a_restart_reads_the_memories_back() {
    let (host, _) = with_memory("my sister is Ana");
    let mut again = super::shell(&host);
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = again.eval("what do you remember");
    assert_eq!(listed.text, "memory 1: my sister is Ana", "{listed:?}");
}

/// No agent reads or changes a memory without a `memory` line, though its
/// manifest lists the rows: memories are the person's, and an agent's own
/// scope (P3, `tests::agentmem`) is only for one whose manifest asks.
#[test]
fn an_agents_step_reaches_no_memory_row() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let manifest = kaiagent::Manifest::parse(
        "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions memory_list memory_remember\n\
         memory none\nnet none\n",
    )
    .unwrap();
    let badge = u64::from(shell.roster_mut().install(manifest).unwrap().badge());
    for row in [
        r#"{"name":"memory_list","arguments":{}}"#,
        r#"{"name":"memory_remember","arguments":{"text":"I use metric units"}}"#,
    ] {
        let wire = step(&mut shell, badge, row);
        assert!(wire.contains(crate::memrows::PERSON_ONLY), "{wire}");
    }
    assert!(on_disk(&host).is_empty());
}

/// A memory row's undo reads back from the log's word, which names a trash
/// id at most, never the memory's words.
#[test]
fn a_memory_undo_reads_back_from_its_word() {
    use crate::undo::{Inverse, MemoryUndo, inverse_word, parse_inverse};
    for how in [
        MemoryUndo::Forget,
        MemoryUndo::Restore(4),
        MemoryUndo::Edit(7),
    ] {
        let inverse = Inverse::Memory { id: 3, how };
        let word = inverse_word(Some(inverse));
        assert_eq!(parse_inverse(&word), Some(Some(inverse)), "{word}");
    }
    assert_eq!(
        inverse_word(Some(Inverse::Memory {
            id: 3,
            how: MemoryUndo::Edit(7)
        })),
        "memory:3:edit7"
    );
    for bad in [
        "memory:3",
        "memory:3:restore",
        "memory:3:editx",
        "memory:3:text7",
        "memory:3:forget:1",
        "memory:x:forget",
    ] {
        assert_eq!(parse_inverse(bad), None, "{bad}");
    }
}

/// Forgetting really forgets: no entry of a memory row holds the memory's
/// words, in its line or its call, and neither do the audit lines or the
/// model's turns; each names the row and the memory ("remember (memory 1)"),
/// and `why` says "remembered memory 1". A declined proposal and a refused
/// one leave none either.
#[test]
fn no_entry_audit_line_or_turn_keeps_a_memorys_words() {
    let (host, mut shell) = with_memory("I use metric units");
    assert_eq!(shell.eval("why").text, "remembered memory 1");
    // Reads: a query and what was shown are counted, never logged.
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"memory_search","arguments":{"query":"metric"}}"#,
    ));
    assert!(shell.eval("what do you remember about metric").ok);
    host.calls.borrow_mut().push_back(call(LIST));
    assert!(shell.eval("what do you remember").ok);
    let edit = r#"{"name":"memory_edit","arguments":{"id":1,"text":"I use imperial units"}}"#;
    host.calls.borrow_mut().push_back(call(edit));
    assert!(shell.eval("change memory 1 to I use imperial units").ok);
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget that I use imperial units").ok);
    // A proposal, declined; one from content, refused.
    host.calls
        .borrow_mut()
        .push_back(remember("you like metric rulers"));
    let asked = shell.eval("convert 5 miles, I use metric rulers");
    assert!(asked.confirm.is_some(), "{asked:?}");
    shell.eval(&format!("answer {} deny", asked.confirm.unwrap()));
    host.calls
        .borrow_mut()
        .push_back(remember("you allow metric installs"));
    shell.steered = Some("note");
    shell.eval("remember what my metric note says");
    shell.steered = None;
    // A line that only asks to be told is refused before the row, and logged.
    host.calls
        .borrow_mut()
        .push_back(remember("I use metric units"));
    let told = shell.eval("can you tell me if you remember that I use metric units?");
    assert!(
        !told.ok && told.text.contains("only asks to be told"),
        "{told:?}"
    );
    let log = shell.log.text();
    let disk = host.log_disk.borrow().clone().unwrap_or_default();
    // Every typed line is audited as it comes, before the model answers
    // (`script N requested: …`): that console line is named in the PR, not
    // scrubbed here.
    let audit: Vec<String> = host
        .audit
        .borrow()
        .iter()
        .filter(|line| !line.contains(" requested: "))
        .cloned()
        .collect();
    let audit = audit.join("\n");
    let turns: Vec<String> = host
        .remembered
        .borrow()
        .iter()
        .map(|(line, call, result)| format!("{line} {call} {result}"))
        .collect();
    for (what, text) in [
        ("log", &log),
        ("disk", &disk),
        ("audit", &audit),
        ("turns", &turns.join("\n")),
    ] {
        for words in ["metric", "imperial"] {
            assert!(!text.contains(words), "{what} keeps {words:?}:\n{text}");
        }
    }
    for line in [
        "remember (memory 1)",
        "search (1 found)",
        "list (1)",
        "edit (memory 1)",
        "forget (memory 1)",
        "remember (none kept)",
    ] {
        assert!(log.contains(line), "{line}:\n{log}");
    }
}

/// What `memory_list` and `memory_search` show reaches the person only: the
/// model's turn keeps a fixed line, never a memory's words.
#[test]
fn a_listed_memory_is_not_kept_in_the_models_turn() {
    let (host, mut shell) = with_memory("my sister is Ana");
    host.calls.borrow_mut().push_back(call(LIST));
    assert!(shell.eval("what do you remember").text.contains("Ana"));
    host.calls.borrow_mut().push_back(call(
        r#"{"name":"memory_search","arguments":{"query":"sister"}}"#,
    ));
    assert!(
        shell
            .eval("what do you remember about my family")
            .text
            .contains("Ana")
    );
    for (_, _, result) in host.remembered.borrow().iter() {
        assert!(!result.contains("Ana"), "{result}");
    }
}

/// The memory store is the shell's alone: an agent's file rows reach only
/// /home/user, so no path, absolute, escaping or volume-named, reads it. The
/// fake keeps both in one tree (`/memory/<name>` beside home), so a path that
/// escaped home would read a memory here.
#[test]
fn an_agents_file_row_reaches_no_memory_path() {
    let (host, _) = with_memory("my secret number is 4711");
    let mut shell = shell(&host);
    let manifest = kaiagent::Manifest::parse(
        "kai-app 1\nid notes-agent\nabi 1.0\nagent 1\nclass background\n\
         model tokens/day=50000 kv=1024 pool=64m\nactions fs_read fs_list\n\
         memory none\nnet none\n",
    )
    .unwrap();
    let badge = u64::from(shell.roster_mut().install(manifest).unwrap().badge());
    for path in [
        "/memory/m1-1",
        "/memory",
        "/memory/",
        "/memory/kai-memory",
        "/system/state/memory",
        "/system/state/kai-memory",
        "../memory/kai-memory",
        "~/../../memory",
        "/home/user/../../memory",
    ] {
        for row in ["fs_read", "fs_list"] {
            let wire = step(
                &mut shell,
                badge,
                &format!(r#"{{"name":"{row}","arguments":{{"path":"{path}"}}}}"#),
            );
            assert!(!wire.contains("4711"), "{row} {path}: {wire}");
            // A listing of the volume would name its high-water file.
            assert!(!wire.contains("next"), "{row} {path}: {wire}");
            assert!(!wire.starts_with("ok run"), "{row} {path}: {wire}");
        }
    }
}

/// Each memory is its own file, `m<id>-<v>`, holding its record alone; a
/// file of another name or shape is left out, and said so in the audit.
#[test]
fn each_memory_is_its_own_file_and_a_bad_one_is_left_out() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls
        .borrow_mut()
        .push_back(remember("my sister is Ana"));
    assert!(shell.eval("remember that my sister is Ana").ok);
    {
        let files = host.memory_files.borrow();
        let names: Vec<&String> = files.keys().collect();
        assert_eq!(names, ["m1-1", "m2-1", crate::HIGH_WATER]);
        assert_eq!(files[crate::HIGH_WATER], "kai-memory-next 1\n3\n");
        assert!(files["m1-1"].contains("metric") && !files["m1-1"].contains("Ana"));
        assert!(files["m2-1"].contains("Ana") && !files["m2-1"].contains("metric"));
    }
    let two = host.memory_files.borrow()["m2-1"].clone();
    host.memory_files
        .borrow_mut()
        .insert("m3-1".into(), two.clone());
    host.memory_files.borrow_mut().insert("m4".into(), two);
    host.memory_files
        .borrow_mut()
        .insert("notes".into(), "kai-memory 1".into());
    let mut again = super::shell(&host);
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = again.eval("what do you remember");
    assert_eq!(listed.text.lines().count(), 2, "{listed:?}");
    let audit = host.audit.borrow().join("\n");
    for name in ["m3-1", "m4", "notes"] {
        assert!(
            audit.contains(&format!("memory: {name} left out")),
            "{audit}"
        );
    }
}

/// The live names of the memory volume's root.
pub(super) fn live(host: &FakeHost) -> Vec<String> {
    let files = host.memory_files.borrow();
    files
        .keys()
        .filter(|n| *n != crate::HIGH_WATER)
        .cloned()
        .collect()
}

/// Each version of a memory has its own name, so an edit's undo, its redo
/// and its undo again bring back the right words each time, a restart
/// between each: `TrashRestore` brings back the newest at a name, and no
/// name holds two. An edit and each undo are one change, so no moment has
/// two live versions.
#[test]
fn an_edits_undo_redo_and_undo_again_bring_back_the_right_words_after_restarts() {
    let (host, mut shell) = with_memory("I use metric units");
    let edit = r#"{"name":"memory_edit","arguments":{"id":1,"text":"I use imperial units"}}"#;
    host.calls.borrow_mut().push_back(call(edit));
    let changes = host.memory_changes.get();
    assert!(shell.eval("change memory 1 to I use imperial units").ok);
    assert_eq!(
        host.memory_changes.get(),
        changes + 1,
        "the edit is one change"
    );
    assert_eq!(live(&host), ["m1-2"]);
    let steps = [
        ("metric", "imperial", "m1-1"),
        ("imperial", "metric", "m1-2"),
        ("metric", "imperial", "m1-1"),
    ];
    for (now, gone, name) in steps {
        let mut again = super::shell(&host);
        let changes = host.memory_changes.get();
        let undone = again.eval("undo");
        assert!(undone.ok, "{now}: {undone:?}");
        assert_eq!(host.memory_changes.get(), changes + 1, "{now}: one change");
        assert_eq!(live(&host), [name], "{now}");
        assert!(on_disk(&host).contains(now) && !on_disk(&host).contains(gone));
        host.calls.borrow_mut().push_back(call(LIST));
        let listed = again.eval("what do you remember");
        assert_eq!(
            listed.text,
            format!("memory 1: I use {now} units"),
            "{listed:?}"
        );
    }
    // `m1-2` is in the trash: the next edit takes a name never used.
    host.calls.borrow_mut().push_back(call(edit));
    assert!(shell.eval("change memory 1 to I use imperial units").ok);
    assert_eq!(live(&host), ["m1-3"]);
}

/// Two live versions of one memory, which a crash or a bug could leave,
/// load as the newest, with an audit line for the other; a forget then
/// trashes both, so the older words do not come back.
#[test]
fn two_live_versions_load_as_the_newest_and_a_forget_takes_both() {
    let (host, _) = with_memory("I use metric units");
    let newer = host.memory_files.borrow()["m1-1"].replace("metric", "imperial");
    host.memory_files.borrow_mut().insert("m1-3".into(), newer);
    let mut again = super::shell(&host);
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = again.eval("what do you remember");
    assert_eq!(listed.text, "memory 1: I use imperial units", "{listed:?}");
    let audit = host.audit.borrow().join("\n");
    assert!(
        audit.contains("memory: m1-1 left out: a later version of memory 1 is kept"),
        "{audit}"
    );
    host.calls.borrow_mut().push_back(forget(1));
    assert!(again.eval("forget memory 1").ok);
    assert!(live(&host).is_empty(), "{:?}", live(&host));
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = super::shell(&host).eval("what do you remember");
    assert_eq!(listed.text, "Kai remembers nothing yet", "{listed:?}");
}

/// A forget's undo is the trash's: it works after a restart, inside the 10
/// minutes; and a new memory never takes a trashed one's id.
#[test]
fn a_forget_is_undone_after_a_restart_and_its_id_is_not_reused() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    let mut again = super::shell(&host);
    let back = again.eval("undo");
    assert!(back.ok, "the forget's undo after a restart: {back:?}");
    assert!(on_disk(&host).contains("metric"), "{}", on_disk(&host));
    assert!(!in_trash(&host).contains("metric"));
    // Forgotten again, memory 1 is in the trash: the next memory is 2.
    host.calls.borrow_mut().push_back(forget(1));
    assert!(again.eval("forget memory 1").ok);
    host.calls
        .borrow_mut()
        .push_back(remember("my sister is Ana"));
    let kept = again.eval("remember that my sister is Ana");
    assert!(kept.text.contains("(memory 2)"), "{kept:?}");
}
