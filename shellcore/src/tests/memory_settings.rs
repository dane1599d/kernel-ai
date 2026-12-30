//! Settings' "What Kernel AI remembers" (agents M3): `kai:settings` lists the
//! memories, forgets one on the person's click with undo, and asks on the
//! card before an edit or Forget all changes anything.

use super::memory::{on_disk, with_memory};
use super::*;
use crate::memsettings::ON_CARD;
use crate::settings::SETTINGS_APP;
use alloc::format;
use termcore::menu::{Menu, TAKE_CARD};

/// The card the terminal takes now.
fn take_card(shell: &mut Shell) -> Menu {
    let card = shell.eval_console(TAKE_CARD);
    Menu::decode(&card.to_wire()).expect("a card")
}

fn memories(shell: &mut Shell) -> String {
    shell.settings(SETTINGS_APP, "memories", false).unwrap()
}

#[test]
fn settings_lists_each_memory_by_its_number_its_words_as_the_cards_show_them() {
    let (_, mut shell) = with_memory("I use metric units");
    let before = shell.log.text();
    assert_eq!(memories(&mut shell), "1 I use metric units");
    // A read: no entry, and no key or click needed.
    assert_eq!(shell.log.text(), before);
    assert!(!shell.card_waiting());
}

#[test]
fn a_forget_runs_on_the_click_names_no_words_and_undo_brings_it_back() {
    let (host, mut shell) = with_memory("I use metric units");
    // No key or click, no change.
    let refused = shell.settings(SETTINGS_APP, "memory-forget 1", false);
    assert!(refused.is_err(), "{refused:?}");
    assert!(on_disk(&host).contains("metric"));
    let forgot = shell.settings(SETTINGS_APP, "memory-forget 1", true);
    assert!(
        forgot
            .as_ref()
            .is_ok_and(|t| t.starts_with("Memory 1 forgotten")),
        "{forgot:?}"
    );
    assert!(!shell.card_waiting());
    assert_eq!(memories(&mut shell), "");
    assert!(!on_disk(&host).contains("metric"), "{}", on_disk(&host));
    let log = shell.log.text();
    assert!(log.contains("forget (memory 1)"), "{log}");
    assert!(log.contains("user-click:settings"), "{log}");
    assert!(!log.contains("metric"), "{log}");
    let undone = shell.eval("undo");
    assert!(undone.ok, "{undone:?}");
    assert_eq!(memories(&mut shell), "1 I use metric units");
    assert!(
        shell
            .settings(SETTINGS_APP, "memory-forget 7", true)
            .is_err()
    );
}

/// The words a Settings edit sends come from its text field, which a click
/// sends whoever filled it: the shell asks on its card with them, and only
/// the card's yes changes the memory.
#[test]
fn an_edit_from_settings_asks_on_the_card_and_changes_nothing_until_its_yes() {
    let (host, mut shell) = with_memory("I use metric units");
    let edit = "memory-edit 1 I use imperial units";
    assert!(shell.settings(SETTINGS_APP, edit, false).is_err());
    assert!(!shell.card_waiting());
    let asked = shell.settings(SETTINGS_APP, edit, true);
    assert_eq!(asked.as_deref(), Ok(ON_CARD));
    assert!(shell.card_waiting());
    assert_eq!(memories(&mut shell), "1 I use metric units");
    // One question at a time.
    let second = shell.settings(SETTINGS_APP, "memory-edit 1 something else", true);
    assert!(second.is_err(), "{second:?}");
    let menu = take_card(&mut shell);
    assert_eq!(
        menu.question(),
        "Memory 1 says \"I use metric units\". Change memory 1 to \"I use imperial units\"? y/n"
    );
    assert!(!shell.card_waiting());
    // Don't: the memory stays as it was.
    shell.eval_console(&format!("answer {} deny", menu.id));
    assert_eq!(memories(&mut shell), "1 I use metric units");
    assert!(on_disk(&host).contains("metric"));
    // Asked again, the yes changes it.
    assert_eq!(
        shell.settings(SETTINGS_APP, edit, true).as_deref(),
        Ok(ON_CARD)
    );
    let menu = take_card(&mut shell);
    let once = host.mint(menu.id, menu.call());
    let done = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert!(
        done.ok && done.text.starts_with("Memory 1 changed"),
        "{done:?}"
    );
    assert_eq!(memories(&mut shell), "1 I use imperial units");
    assert!(
        !shell.log.text().contains("imperial"),
        "{}",
        shell.log.text()
    );
    // Words the card cannot show are refused before any card.
    let accented = shell.settings(SETTINGS_APP, "memory-edit 1 my name is Zo\u{eb}", true);
    assert!(accented.is_err(), "{accented:?}");
    assert!(!shell.card_waiting());
}

#[test]
fn forget_all_from_settings_asks_on_the_card_with_how_many() {
    let (host, mut shell) = with_memory("I use metric units");
    assert!(
        shell
            .settings(SETTINGS_APP, "memory-forget-all", false)
            .is_err()
    );
    let asked = shell.settings(SETTINGS_APP, "memory-forget-all", true);
    assert_eq!(asked.as_deref(), Ok(ON_CARD));
    assert_eq!(memories(&mut shell), "1 I use metric units");
    let menu = take_card(&mut shell);
    assert!(
        menu.question().starts_with("Forget all 1 memories"),
        "{}",
        menu.question()
    );
    let once = host.mint(menu.id, menu.call());
    let done = shell.eval_console(&format!("answer {} allow once={once}", menu.id));
    assert!(done.ok, "{done:?}");
    assert_eq!(memories(&mut shell), "");
    let none = shell.settings(SETTINGS_APP, "memory-forget-all", true);
    assert!(none.is_err(), "{none:?}");
}

/// The card's question is built when the card opens: an edit queued for a
/// memory forgotten since never shows its words.
#[test]
fn a_queued_edit_of_a_memory_forgotten_since_never_reaches_the_card() {
    let (_, mut shell) = with_memory("I use metric units");
    let edit = "memory-edit 1 I use imperial units";
    assert_eq!(
        shell.settings(SETTINGS_APP, edit, true).as_deref(),
        Ok(ON_CARD)
    );
    // A Settings forget drops it at once.
    assert!(
        shell
            .settings(SETTINGS_APP, "memory-forget 1", true)
            .is_ok()
    );
    assert!(!shell.card_waiting());
    assert!(shell.eval("undo").ok);
    // Forgotten some other way, it is dropped when the card would open.
    assert_eq!(
        shell.settings(SETTINGS_APP, edit, true).as_deref(),
        Ok(ON_CARD)
    );
    assert!(shell.memories_forgotten(99, &[1], crate::memrows::ran()).ok);
    let card = shell.eval_console(TAKE_CARD);
    assert!(card.ok && card.confirm.is_none(), "{card:?}");
    assert!(!shell.card_waiting());
}

/// Words the store or the card would refuse are refused before any card, and
/// the card asks about the words as they would be kept.
#[test]
fn an_edits_words_are_trimmed_and_checked_before_the_card() {
    let (_, mut shell) = with_memory("I use metric units");
    for bad in [
        "memory-edit 1 say \"hi\"",
        "memory-edit 1 a\\b",
        "memory-edit 1    ",
    ] {
        let refused = shell.settings(SETTINGS_APP, bad, true);
        assert!(refused.is_err(), "{bad:?}: {refused:?}");
        assert!(!shell.card_waiting(), "{bad:?}");
        // Each says why, not "too long, or not plain text".
        let why = refused.unwrap_err();
        assert!(!why.contains("too long"), "{bad:?}: {why}");
    }
    let asked = shell.settings(SETTINGS_APP, "memory-edit 1  I use imperial units ", true);
    assert_eq!(asked.as_deref(), Ok(ON_CARD));
    let menu = take_card(&mut shell);
    assert!(
        menu.question()
            .ends_with("Change memory 1 to \"I use imperial units\"? y/n"),
        "{}",
        menu.question()
    );
}

/// The most `memories` can come to fits the Settings window's bound: kaimem's
/// full count, agents' memories at their caps under 12-character names, every
/// number 20 digits and every text 200 bytes. The window takes it whole.
#[test]
fn the_fullest_memory_list_fits_the_settings_windows_answer() {
    use comp_settings_window::replies::{self, MAX_MEMORIES_ANSWER, Read};
    use kaimem::record::{MAX_AGENT_NAME, MAX_MEMORIES, MAX_TEXT, Memory, Scope, encode};
    use kaimem::store::{MAX_FOR_AGENTS, MAX_PER_AGENT};
    let host = FakeHost::new();
    let agents: Vec<String> = (0..MAX_FOR_AGENTS / MAX_PER_AGENT)
        .map(|n| format!("agent-{n:0>w$}", w = MAX_AGENT_NAME - "agent-".len()))
        .collect();
    let first = 10_000_000_000_000_000_000u64;
    for n in 0..MAX_MEMORIES {
        let id = first + n as u64;
        let scope = match agents.get(n / MAX_PER_AGENT) {
            Some(agent) => Scope::Agent(agent.clone()),
            None => Scope::All,
        };
        let words = format!("note {n} ");
        let text = format!("{words}{}", "w".repeat(MAX_TEXT - words.len()));
        let memory = Memory {
            id,
            time: 1,
            source: 1,
            scope,
            text,
        };
        let file = encode(id + 1, &[memory]);
        host.memory_files
            .borrow_mut()
            .insert(format!("m{id}-1"), file);
    }
    let mut shell = shell(&host);
    // Page by page, as the window reads them: each page's lines, then a
    // newline, until a page ends without `more <n>`.
    let (mut have, mut skip) = (Vec::new(), 0);
    loop {
        let page = shell
            .settings(SETTINGS_APP, &format!("memories {skip}"), false)
            .unwrap();
        match replies::split_more(page.as_bytes()) {
            Some((body, next)) => {
                have.extend_from_slice(body);
                have.push(b'\n');
                skip = next;
            }
            None => break have.extend_from_slice(page.as_bytes()),
        }
    }
    let text = core::str::from_utf8(&have).unwrap();
    let widest = text.lines().map(str::len).max().unwrap();
    assert_eq!(widest, replies::MAX_MEMORY_LINE, "a line at the widest");
    assert_eq!(text.lines().count(), MAX_MEMORIES);
    assert!(have.len() <= MAX_MEMORIES_ANSWER, "{}", have.len());
    let mut settings = Default::default();
    Read::Memories.apply(&mut settings, &have).unwrap();
    assert_eq!(settings.memories.len(), MAX_MEMORIES);
    // Each line whole on the page, an agent's name and words uncut.
    for (shown, line) in settings.memories.iter().zip(text.lines()) {
        assert_eq!(format!("{} {}", shown.id, shown.text), line);
    }
}
