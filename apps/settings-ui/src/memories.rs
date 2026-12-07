//! "What Kernel AI remembers" (agents M3): each memory with Forget, a line for
//! new words with Change on each memory, Forget all, and last the switch for
//! Kai's memory proposals. The window changes
//! nothing itself: a press is the model's [`Intent`](comp_settings::Intent),
//! which the app sends as a `kai:settings` change, passed on only for a real
//! key or click. An edit and Forget all then ask on the shell's card. The
//! memories show [`MEMORY_ROWS_SHOWN`] at a time; Previous and Next turn the
//! page, which only the window holds: no request, no card.

use crate::rows::Room;
use crate::tree::{entry, label, row, wide};
use crate::*;
use comp_settings::MAX_MEMORY_WORDS;
use uikit::widget::TextField;

/// The memories a page shows: as many rows as the window's height holds
/// under the words, Forget all and the paging line (`tests/window.rs` holds
/// each inside the window). The page has no scroll, so a row past them would
/// be drawn off the window yet take focus; the rest are on later pages.
pub const MEMORY_ROWS_SHOWN: usize = 7;

pub(crate) fn memories(s: &Settings, view: &mut View, tree: &mut Vec<Entry>) {
    if s.memories.is_empty() {
        view.shown.memories = rows::Slots::default();
        tree.push(entry(
            NO_MEMORIES,
            PAGE,
            wide(),
            label(
                if s.memories_unread {
                    "The memories could not be read: try again in a moment."
                } else {
                    "Kernel AI remembers nothing yet."
                },
                TypeStyle::Body,
                Tone::Muted,
            ),
        ));
        proposals(s, tree);
        return;
    }
    tree.push(entry(
        MEMORY_WORDS,
        PAGE,
        wide(),
        Widget::TextLine(TextField {
            label: String::from("New words"),
            value: view.memory_words.clone(),
            placeholder: String::from("Type the words, then Change on a memory"),
            max_len: MAX_MEMORY_WORDS as u32,
        }),
    ));
    tree.push(entry(
        FORGET_ALL,
        PAGE,
        Layout::FIT,
        Widget::Button {
            text: String::from("Forget all"),
            action: Some(String::from("memory_forget_all")),
        },
    ));
    let ids: Vec<u64> = s.memories.iter().map(|m| m.id).collect();
    let slots = view.shown.memories.place(&ids);
    let mut room = Room::of(tree);
    // The page asked for, or the last one if the list has shrunk under it.
    let last = (s.memories.len() - 1) / MEMORY_ROWS_SHOWN;
    view.memory_page = view.memory_page.min(last);
    let first = view.memory_page * MEMORY_ROWS_SHOWN;
    let mut fitted = 0;
    let shown = s.memories.iter().zip(slots).skip(first);
    for (m, slot) in shown.take(MEMORY_ROWS_SHOWN) {
        let at = MEMORY + slot as u32;
        let button = |id: NodeId, text: &str, action: &str| {
            entry(
                id + slot as u32,
                at,
                Layout::FIT,
                Widget::Button {
                    text: String::from(text),
                    action: Some(String::from(action)),
                },
            )
        };
        let line = [
            entry(at, PAGE, wide(), row()),
            entry(
                MEMORY_TEXT + slot as u32,
                at,
                wide(),
                label(
                    &format!("{}: {}", m.id, m.text),
                    TypeStyle::Body,
                    Tone::Normal,
                ),
            ),
            button(MEMORY_EDIT, "Change", "memory_edit"),
            button(MEMORY_FORGET, "Forget", "memory_forget"),
        ];
        if !room.take(&line) {
            break;
        }
        tree.extend(line);
        fitted += 1;
    }
    if last > 0 {
        pages(
            tree,
            view.memory_page,
            last,
            first,
            fitted,
            s.memories.len(),
        );
    }
    proposals(s, tree);
}

/// The switch for Kai's memory proposals, the page's last stop, so the keys
/// to each memory stay as they were. Off, a memory Kai proposes is refused;
/// the person's own "remember …" line still runs.
fn proposals(s: &Settings, tree: &mut Vec<Entry>) {
    tree.push(entry(
        MEMORY_PROPOSALS,
        PAGE,
        wide(),
        Widget::Toggle {
            label: String::from("Kai may propose memories"),
            on: s.memory.proposals,
        },
    ));
}

/// The paging line: "8-14 of 20", with Previous on every page but the first
/// and Next on every page but the last.
fn pages(tree: &mut Vec<Entry>, page: usize, last: usize, first: usize, n: usize, all: usize) {
    tree.push(entry(MEMORY_PAGES, PAGE, wide(), row()));
    let shown = format!("{}-{} of {all}", first + 1, first + n);
    let button = |id: NodeId, text: &str| {
        entry(
            id,
            MEMORY_PAGES,
            Layout::FIT,
            Widget::Button {
                text: String::from(text),
                action: None,
            },
        )
    };
    if page > 0 {
        tree.push(button(MEMORY_PREVIOUS, "Previous"));
    }
    tree.push(entry(
        MORE_MEMORIES,
        MEMORY_PAGES,
        wide(),
        label(&shown, TypeStyle::Body, Tone::Muted),
    ));
    if page < last {
        tree.push(button(MEMORY_NEXT, "Next"));
    }
}
