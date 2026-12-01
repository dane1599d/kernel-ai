//! "What Kernel AI remembers" (agents M3): each memory with Forget, a line for
//! new words with Change on each memory, and Forget all. The window changes
//! nothing itself: a press is the model's [`Intent`](comp_settings::Intent),
//! which the app sends as a `kai:settings` change, passed on only for a real
//! key or click. An edit and Forget all then ask on the shell's card.

use crate::rows::Room;
use crate::tree::{entry, label, row, wide};
use crate::*;
use comp_settings::MAX_MEMORY_WORDS;
use uikit::widget::TextField;

/// The memories the page shows: as many rows as the window's height holds
/// under the words, Forget all and a "more" line (`tests/window.rs` holds
/// each inside the window). The page has no scroll, so a row past them would
/// be drawn off the window yet take focus; the rest are counted instead.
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
    let mut fitted = 0;
    for (m, slot) in s.memories.iter().zip(slots).take(MEMORY_ROWS_SHOWN) {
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
    more(tree, MORE_MEMORIES, s.memories.len() - fitted);
}
