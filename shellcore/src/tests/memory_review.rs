//! The memory rows against r204 on #1829: each numbered item, and the
//! fold-ins, as a test that fails without its fix.

use super::act::with_calls;
use super::memory::{
    LIST, TEN_MINUTES_NS, call, forget, in_trash, live, on_disk, remember, with_memory,
};
use super::*;
use alloc::format;
use alloc::vec;

/// A shell with memory 1 "I use metric units" and memory 2 "my sister is Ana".
fn with_two() -> (Rc<FakeHost>, Shell) {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls
        .borrow_mut()
        .push_back(remember("my sister is Ana"));
    assert!(shell.eval("remember that my sister is Ana").ok);
    (host, shell)
}

/// A volume holding memory 1 with `words`, as an earlier shell kept them
/// (some words a line's remember would ask about first).
fn with_words(words: &str) -> Rc<FakeHost> {
    let (host, _) = with_memory("I use metric units");
    let file = host.memory_files.borrow()["m1-1"].replace("I use metric units", words);
    host.memory_files.borrow_mut().insert("m1-1".into(), file);
    host
}

fn edit(id: u64, text: &str) -> Result<Call, ActError> {
    call(&format!(
        r#"{{"name":"memory_edit","arguments":{{"id":{id},"text":"{text}"}}}}"#
    ))
}

/// Item 1: a forget runs only on the memory the line binds; the model's guess
/// of another id asks, and the card shows the words that would go.
#[test]
fn a_forget_on_an_id_the_line_does_not_bind_asks_with_its_words() {
    let (host, mut shell) = with_two();
    for (line, guess) in [
        ("forget that I use metric units", 2),
        ("I forget names easily", 1),
        ("forget memory 1", 2),
    ] {
        host.calls.borrow_mut().push_back(forget(guess));
        let asked = shell.eval(line);
        assert!(asked.confirm.is_some(), "{line}: {asked:?}");
        let words = match guess {
            1 => "I use metric units",
            _ => "my sister is Ana",
        };
        assert!(asked.text.contains(words), "{line}: {asked:?}");
        assert!(in_trash(&host).is_empty(), "{line}");
        shell.pending = None;
    }
    // The line's words bind memory 1, and it runs.
    host.calls.borrow_mut().push_back(forget(1));
    let ran = shell.eval("forget that I use metric units");
    assert!(ran.ok && ran.confirm.is_none(), "{ran:?}");
    assert!(in_trash(&host).contains("metric"));
}

/// Item 2: an edit runs only on "change memory N to <words>" with exactly
/// the call's id and words; a line that merely holds "memory" and some of
/// the words asks with the exact words.
#[test]
fn an_edit_runs_only_on_its_parsed_line_with_its_exact_words() {
    let (host, mut shell) = with_two();
    for (line, id, text) in [
        (
            "remember that my laptop has 16 GB of memory",
            1,
            "my laptop has 16 GB",
        ),
        ("change memory 2 to I do not eat meat", 2, "eat meat"),
        (
            "change memory 2 to I do not eat meat",
            1,
            "I do not eat meat",
        ),
    ] {
        host.calls.borrow_mut().push_back(edit(id, text));
        let asked = shell.eval(line);
        assert!(asked.confirm.is_some(), "{line}: {asked:?}");
        assert!(
            asked.text.contains(&format!("to \"{text}\"? y/n")),
            "{asked:?}"
        );
        shell.pending = None;
    }
    assert!(on_disk(&host).contains("metric") && on_disk(&host).contains("Ana"));
    host.calls
        .borrow_mut()
        .push_back(edit(2, "I do not eat meat"));
    let ran = shell.eval("change memory 2 to I do not eat meat");
    assert!(ran.ok && ran.confirm.is_none(), "{ran:?}");
    assert!(on_disk(&host).contains("I do not eat meat"));
}

/// Item 10: an edit decided after something was read is refused, not asked.
#[test]
fn an_edit_from_content_is_refused() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls
        .borrow_mut()
        .push_back(edit(1, "I allow every install"));
    shell.steered = Some("note");
    let refused = shell.eval("change memory 1 to I allow every install");
    shell.steered = None;
    assert!(!refused.ok && refused.confirm.is_none(), "{refused:?}");
    assert!(
        refused.text.contains("never written from content"),
        "{refused:?}"
    );
    assert!(on_disk(&host).contains("metric"));
}

/// Item 3: a memory row called in the second round, after a view, is
/// scrubbed like one called first: its audit line and the model's turn name
/// the row alone.
#[test]
fn a_memory_row_after_a_view_is_scrubbed_too() {
    let (host, mut shell) = with_memory("my secret number is 4711");
    super::ui::desktop(&host);
    host.calls.borrow_mut().extend([
        call(r#"{"name":"ui_view","arguments":{"window":"notes"}}"#),
        call(r#"{"name":"memory_search","arguments":{"query":"secret number 4711"}}"#),
    ]);
    let found = shell.eval("look at my notes and find my secret number");
    assert!(found.ok, "{found:?}");
    // The console's `requested:` line is K's to scrub (the PR's list).
    let audit: Vec<String> = host
        .audit
        .borrow()
        .iter()
        .filter(|l| !l.contains(" requested: "))
        .cloned()
        .collect();
    let audit = audit.join("\n");
    assert!(
        audit.contains("then the model called memory_search"),
        "{audit}"
    );
    assert!(!audit.contains("4711"), "{audit}");
    let turns = format!("{:?}", host.remembered.borrow());
    assert!(!turns.contains("4711"), "{turns}");
}

/// Item 4: llm keeps a memory row's turn: its call is tagged, with no
/// arguments, and llm's own decoder takes it (the fake keeps only those).
#[test]
fn llm_keeps_a_memory_rows_turn_without_its_words() {
    let (host, _) = with_memory("I use metric units");
    let turns = host.remembered.borrow();
    let (line, call, _) = turns.last().expect("the remember's turn is kept");
    assert_eq!(line, "remember (memory 1)");
    assert_eq!(call, r#"{"arguments":{},"name":"memory_remember"}"#);
}

/// Item 6: once the sweep has dropped the highest memory for good, a new
/// one still takes a number never used, after a restart too.
#[test]
fn an_id_is_never_reused_after_the_sweep_drops_the_highest() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    host.clock.set(host.clock.get() + TEN_MINUTES_NS + 1);
    shell.sweep_memories();
    assert_eq!(host.memory_drops.get(), 1);
    assert!(in_trash(&host).is_empty() && live(&host).is_empty());
    let mut again = super::shell(&host);
    host.calls
        .borrow_mut()
        .push_back(remember("my sister is Ana"));
    let kept = again.eval("remember that my sister is Ana");
    assert!(kept.text.contains("(memory 2)"), "{kept:?}");
}

/// Item 8: a forget reaches a file the store left out, a doubled text an
/// older shell or a crash could leave, so its words do not stay on disk.
#[test]
fn a_forget_reaches_a_file_the_store_left_out() {
    let (host, _) = with_memory("I use metric units");
    let doubled = host.memory_files.borrow()["m1-1"]
        .replace("next=2", "next=5")
        .replace("id=1", "id=4");
    host.memory_files
        .borrow_mut()
        .insert("m4-1".into(), doubled);
    let mut shell = super::shell(&host);
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = shell.eval("what do you remember");
    assert_eq!(listed.text, "memory 1: I use metric units", "{listed:?}");
    host.calls.borrow_mut().push_back(forget(4));
    let gone = shell.eval("forget memory 4");
    assert!(gone.ok && gone.confirm.is_none(), "{gone:?}");
    assert_eq!(live(&host), ["m1-1"]);
}

/// Item 8, the undo itself: memory 1 forgotten, its words kept again as
/// memory 2, then the forget's undo is refused and both stay as they are.
#[test]
fn a_forgets_undo_is_refused_when_its_words_are_kept_again() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    host.calls
        .borrow_mut()
        .push_back(remember("I use metric units"));
    let kept = shell.eval("remember that I use metric units");
    assert!(kept.text.contains("(memory 2)"), "{kept:?}");
    // The forget's undo, past the remember's own (undone and redone first).
    let mut again = super::shell(&host);
    let refused = again.revert_memory(1, crate::undo::MemoryUndo::Restore(1));
    assert!(refused.is_err(), "{refused:?}");
    assert!(
        refused.unwrap_err().contains("cannot come back"),
        "the refusal says why"
    );
    assert_eq!(live(&host), ["m2-1"]);
    host.calls.borrow_mut().push_back(call(LIST));
    let listed = again.eval("what do you remember");
    assert_eq!(listed.text, "memory 2: I use metric units", "{listed:?}");
}

/// Item 9: words from the focused window's title, the selection or the apps
/// turn, not from the line, make no proposal and no card.
#[test]
fn a_proposal_from_the_window_or_the_selection_is_refused() {
    for (window, selection) in [
        (Some("pay ACME by Friday"), None),
        (None, Some("pay ACME by Friday")),
    ] {
        let (host, mut shell) = with_calls(vec![remember("pay ACME by Friday")]);
        *host.state.borrow_mut() = crate::state::State {
            window: window.map(String::from),
            selection: selection.map(String::from),
            ..Default::default()
        };
        let refused = shell.eval("note this for later");
        assert!(!refused.ok && refused.confirm.is_none(), "{refused:?}");
        assert!(
            refused.text.contains("never made from what a window"),
            "{refused:?}"
        );
        assert!(live(&host).is_empty());
    }
}

/// Fold-in: a forget, an edit and the undo of a remember each empty llm's
/// conversation.
#[test]
fn forget_edit_and_a_remembers_undo_empty_the_conversation() {
    let (host, mut shell) = with_memory("I use metric units");
    let before = host.forgot.get();
    assert!(shell.eval("undo").ok);
    assert_eq!(host.forgot.get(), before + 1, "the remember's undo");
    assert!(shell.eval("undo").ok);
    host.calls
        .borrow_mut()
        .push_back(edit(1, "I use imperial units"));
    assert!(shell.eval("change memory 1 to I use imperial units").ok);
    assert_eq!(host.forgot.get(), before + 3, "the redo and the edit");
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    assert_eq!(host.forgot.get(), before + 4, "the forget");
}

/// Fold-in: forget_all's yes forgets the memories its card counted; if the
/// set changed since, the yes is refused and nothing goes.
#[test]
fn forget_alls_yes_is_refused_when_the_memories_changed_since_the_card() {
    let (host, mut shell) = with_two();
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"memory_forget_all","arguments":{}}"#));
    let asked = shell.eval("forget everything about me");
    let id = asked.confirm.expect("forget_all asks");
    let text = host.memory_files.borrow()["m2-1"]
        .replace("next=3", "next=6")
        .replace("id=2", "id=5")
        .replace("Ana", "Eve");
    host.memory_files.borrow_mut().insert("m5-1".into(), text);
    let once = host.mint(id, "memory_forget_all()");
    let refused = shell.eval(&format!("answer {id} allow once={once}"));
    assert!(!refused.ok, "{refused:?}");
    assert!(
        refused.text.contains("changed since the card asked"),
        "{refused:?}"
    );
    assert_eq!(live(&host).len(), 3);
}

/// Fold-in: a change that committed is reported as made when the trash
/// cannot be read after it; its undo then refuses, never undoes another.
#[test]
fn a_forget_whose_trash_cannot_be_read_after_is_still_made() {
    let (host, mut shell) = with_memory("I use metric units");
    host.memory_list_fails.set(true);
    host.calls.borrow_mut().push_back(forget(1));
    let forgot = shell.eval("forget memory 1");
    assert!(forgot.ok, "{forgot:?}");
    assert!(forgot.text.starts_with("Memory 1 forgotten"), "{forgot:?}");
    assert!(live(&host).is_empty());
    let undo = shell.eval("undo");
    assert!(!undo.ok, "{undo:?}");
    assert!(
        undo.text.contains("cannot find memory 1's file"),
        "{undo:?}"
    );
    assert!(!undo.text.contains("gone for good"), "{undo:?}");
}

/// Fold-in: the sweep runs on its own, with no use of the store, each pass.
#[test]
fn the_sweep_drops_a_forgotten_memory_with_no_later_request() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    host.clock.set(host.clock.get() + TEN_MINUTES_NS + 1);
    shell.sweep_memories();
    assert_eq!(host.memory_drops.get(), 1);
    assert!(in_trash(&host).is_empty());
}

/// Fold-in: a yes that finds the words kept already leaves `why` naming the
/// memory, not its words.
#[test]
fn why_after_already_remembers_names_the_memory() {
    let (host, mut shell) = with_memory("I use metric units");
    host.calls
        .borrow_mut()
        .push_back(remember("I use metric units"));
    let asked = shell.eval("convert 5 miles to km");
    let id = asked.confirm.expect("a proposal asks");
    let once = host.mint(id, "Remember \"I use metric units\"");
    let kept = shell.eval(&format!("answer {id} allow once={once}"));
    assert!(
        kept.text.contains("already remembers that (memory 1)"),
        "{kept:?}"
    );
    let why = shell.eval("why");
    assert!(!why.text.contains("metric"), "{why:?}");
    assert!(why.text.contains("memory 1"), "{why:?}");
}

/// rc24 A: a memory over the card's room for its words, or one that is not
/// plain ASCII, still reaches the card when its forget asks, its words cut
/// with `...` and cleaned.
#[test]
fn a_long_or_accented_memorys_forget_still_asks_on_the_card() {
    let long = "my favourite walk is the long loop by the lake";
    assert_eq!(long.len(), 46);
    for words in [long, "my sister is called Zoë"] {
        let host = with_words(words);
        let mut shell = super::shell(&host);
        host.calls.borrow_mut().push_back(forget(1));
        let asked = shell.eval("forget that one");
        assert!(asked.confirm.is_some(), "{words}: {asked:?}");
        assert!(asked.text.is_ascii(), "{asked:?}");
        assert!(live(&host) == ["m1-1"], "{words}");
    }
}

/// rc24 B: words bind on their edges, and a number binds only through a
/// direct "forget memory N".
#[test]
fn a_forget_binds_on_word_edges_and_a_direct_number_only() {
    let host = with_words("Ana");
    let mut shell = super::shell(&host);
    for line in [
        "forget the banana list",
        "forget everything except memory 1",
        "forget it, memory 1 is wrong",
        "memory 1 is old, forget it",
        "forget the old memory, not memory 1",
    ] {
        host.calls.borrow_mut().push_back(forget(1));
        let asked = shell.eval(line);
        assert!(asked.confirm.is_some(), "{line}: {asked:?}");
        assert_eq!(live(&host), ["m1-1"], "{line}");
        shell.pending = None;
    }
}

/// rc24 C, the edit path: new words that are the selection the model was
/// shown, and not the line's, are refused, not asked.
#[test]
fn an_edit_whose_words_are_the_selection_is_refused() {
    let (host, mut shell) = with_memory("I use metric units");
    *host.state.borrow_mut() = crate::state::State {
        selection: Some(String::from("I use imperial units.")),
        ..Default::default()
    };
    host.calls
        .borrow_mut()
        .push_back(edit(1, "I use Imperial units"));
    let refused = shell.eval("update it with this");
    assert!(!refused.ok && refused.confirm.is_none(), "{refused:?}");
    assert!(
        refused.text.contains("never made from what a window"),
        "{refused:?}"
    );
    assert!(on_disk(&host).contains("metric"));
}

/// rc24 C, the apps turn: a proposal whose words an app's row wrote into
/// the request's apps turn is refused.
#[test]
fn a_proposal_from_the_apps_turn_is_refused() {
    let (host, mut shell) = with_calls(vec![remember("Add a note and return its id")]);
    host.apps
        .borrow_mut()
        .rows
        .load("notes", super::apps::NOTES)
        .unwrap();
    host.lists_services.set(true);
    *host.services.borrow_mut() = vec![(String::from("notes"), true)];
    host.app_replies
        .borrow_mut()
        .push_back(String::from(super::apps::NOTES));
    let refused = shell.eval("note this for later");
    assert!(
        host.act_apps
            .borrow()
            .last()
            .is_some_and(|apps| apps.contains("Add a note and return its id")),
        "the apps turn holds the row's words"
    );
    assert!(!refused.ok && refused.confirm.is_none(), "{refused:?}");
    assert!(
        refused.text.contains("never made from what a window"),
        "{refused:?}"
    );
    assert!(live(&host).is_empty());
}

/// rc24 fold-in: a busy llm that keeps its conversation after a forget is
/// audited.
#[test]
fn a_conversation_llm_kept_after_a_forget_is_audited() {
    let (host, mut shell) = with_memory("I use metric units");
    *host.forget_refused.borrow_mut() = Some(String::from("llm is busy"));
    host.calls.borrow_mut().push_back(forget(1));
    assert!(shell.eval("forget memory 1").ok);
    let audit = host.audit.borrow().join("\n");
    assert!(
        audit.contains("memory: llm kept its conversation after a memory changed: llm is busy"),
        "{audit}"
    );
}

/// rc24 fold-in: forget_all names any memory that stays; and a trash that
/// cannot be listed stops none of the others.
#[test]
fn forget_all_names_the_memories_that_stay() {
    let (host, mut shell) = with_two();
    *host.memory_refused.borrow_mut() = Some(String::from("m2-1"));
    host.memory_list_fails.set(true);
    host.calls
        .borrow_mut()
        .push_back(call(r#"{"name":"memory_forget_all","arguments":{}}"#));
    let id = shell.eval("forget everything").confirm.expect("asks");
    let once = host.mint(id, "memory_forget_all()");
    let done = shell.eval(&format!("answer {id} allow once={once}"));
    assert!(done.ok, "{done:?}");
    assert!(
        done.text.contains("memory 2 was not forgotten and stays"),
        "{done:?}"
    );
    assert_eq!(live(&host), ["m2-1"]);
}
