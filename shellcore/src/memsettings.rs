//! Settings' "What Kernel AI remembers" (agents M3): the `kai:settings`
//! requests that list, edit and forget the person's memories, through the M2
//! memory rows and never the volume. Settings has no route to the `memory`
//! volume, and a change reaches here only with `user`, a real key or click in
//! Settings ([`crate::settings`]); the agent's `ui_act` never sends one, and
//! Settings' window is private to the agent.
//!
//! - **`memories`** lists each memory as `<n> <words>`, an agent's own as
//!   `<n> (<agent>) <words>` (after the number, at most 20 digits, an
//!   agent's name of at most 12 characters and the words' 200 bytes: at most
//!   236 bytes a line), its words printable
//!   ASCII as the cards show them, a page an answer ([`crate::paging`]). It
//!   is not logged: Settings reads it each time it opens.
//! - **`memory-forget <n>`** runs on the click, with undo for 10 minutes, as
//!   the person's own `forget memory <n>` does. Its entry names the memory,
//!   never its words, and its consent is the click.
//! - **`memory-edit <n> <words>`** asks on the shell's card with the exact
//!   new words, and only the card's yes changes the memory. ADR 0013 section
//!   3 lists `memory_edit` as run; a Settings edit asks, since the words come
//!   from Settings' text field and not from a line the person typed, and the
//!   click that sends them shows nothing of them (the manager's decision on
//!   M3: the card's y is the person's key, whatever filled the field).
//! - **`memory-forget-all`** asks on the card with how many, as M2's does.
//!
//! An ask waits as a card, as an app's network ask does: the kernel's
//! terminal takes it ([`termcore::menu::TAKE_CARD`]) when it may, and the
//! card's answer is M2's ([`Shell::answer_memory`]). Its question is built
//! when the card opens, from the memory as it is then, and a card that can
//! no longer ask (its memory forgotten since) is dropped with a notice, so a
//! card never shows words already gone. An edit's words are trimmed and
//! checked as the store checks them (`kaimem::record::text_problem`) before
//! any card, so the card asks about the words that would be kept.

use crate::actions::How;
use crate::actlog::Form;
use crate::memask::{edit_question, shown};
use crate::memrows::Waiting;
use crate::settings::answer;
use crate::{Reply, Shell, paging};
use agentabi::Tier;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaimem::store::Who;

/// What a Settings change that asks is told: the card has it now.
pub const ON_CARD: &str = "it asks first: answer it on the card";
/// The consent a Settings forget is logged with: the person's click.
const CLICK: &str = "user-click:settings";
/// What a card that can no longer ask leaves on the console, with no words.
const GONE: &str = "Settings' question about memory";

/// A Settings change waiting for the card. Its question is built when the
/// card opens, from the memory as it is then.
#[derive(Clone, Debug)]
pub(crate) enum MemoryCard {
    Edit { memory: u64, text: String },
    ForgetAll,
}

/// Memory `which`'s number, as Settings sends it.
fn memory_of(which: &str) -> Result<u64, String> {
    which
        .parse::<u64>()
        .ok()
        .filter(|_| which.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| String::from("a memory is named by its number"))
}

impl Shell {
    /// `memories <skip>`: each memory as `<n> <words>`, an agent's own as
    /// `<n> (<agent>) <words>`, newest first.
    pub(crate) fn settings_memories(&mut self, skip: usize) -> Result<String, String> {
        let store = self
            .memories()
            .map_err(|why| format!("the memories could not be read: {why}"))?;
        let lines: Vec<String> = store
            .list(Who::User)
            .iter()
            .map(|m| match &m.scope {
                // Whose it is, so an agent's note is not read as the person's.
                kaimem::record::Scope::Agent(owner) => {
                    format!("{} ({owner}) {}", m.id, shown(&m.text))
                }
                kaimem::record::Scope::All => format!("{} {}", m.id, shown(&m.text)),
            })
            .collect();
        Ok(paging::page(&lines, skip))
    }

    /// `memory-forget <n>`: the person's click forgets it, with undo. An edit
    /// of it waiting for the card goes too: it could only ask about words
    /// already forgotten.
    pub(crate) fn settings_memory_forget(&mut self, which: &str) -> Result<String, String> {
        let memory = memory_of(which)?;
        self.memory_words(memory)?;
        if matches!(self.memory_book.card, Some(MemoryCard::Edit { memory: m, .. }) if m == memory)
        {
            self.memory_book.card = None;
            self.notices.push(format!(
                "{GONE} {memory} was dropped: memory {memory} was forgotten"
            ));
        }
        let id = self.take_id();
        let how = How {
            form: Form::Call,
            tier: Tier::Run,
            consent: String::from(CLICK),
        };
        let reply = self.memories_forgotten(id, &[memory], how);
        // No card answer follows to name it.
        self.memory_book.logged = None;
        answer(reply)
    }

    /// `memory-edit <n> <words>`: asks on the card with the exact words, once
    /// the store would take them and the card can show them whole.
    pub(crate) fn settings_memory_edit(&mut self, rest: &str) -> Result<String, String> {
        let (which, words) = rest
            .split_once(' ')
            .ok_or_else(|| String::from("memory-edit takes a memory's number and its new words"))?;
        let memory = memory_of(which)?;
        let words = words.trim();
        if let Some(why) = kaimem::record::text_problem(words) {
            return Err(format!("Not changed: {why}"));
        }
        if words.contains(['"', '\\']) {
            return Err(String::from(
                "Not changed: a memory's words hold no \" or \\, which the card cannot show",
            ));
        }
        let old = self.memory_words(memory)?;
        if edit_question(memory, &old, words).is_none() {
            return Err(String::from(
                "Not changed: the card cannot show those words (too long, or not plain text)",
            ));
        }
        let text = String::from(words);
        self.queue_memory_card(MemoryCard::Edit { memory, text })
    }

    /// `memory-forget-all`: asks on the card with how many.
    pub(crate) fn settings_memory_forget_all(&mut self) -> Result<String, String> {
        let all = self
            .memory_ids()
            .map_err(|why| format!("the memories could not be read: {why}"))?;
        if all.is_empty() {
            return Err(String::from("Kai remembers nothing yet"));
        }
        self.queue_memory_card(MemoryCard::ForgetAll)
    }

    /// Puts a Settings change in line for the card, one at a time.
    fn queue_memory_card(&mut self, card: MemoryCard) -> Result<String, String> {
        if self.memory_book.card.is_some() {
            return Err(String::from(
                "a memory question already waits for the card: answer it first",
            ));
        }
        self.memory_book.card = Some(card);
        Ok(String::from(ON_CARD))
    }

    /// Whether a Settings change waits for the card.
    pub(crate) fn memory_card_waiting(&self) -> bool {
        self.memory_book.card.is_some()
    }

    /// The waiting Settings change, on the card, its question built from the
    /// memories as they are now; `None`, with a notice, if it can no longer
    /// ask (its memory is gone, or none is left to forget).
    pub(crate) fn take_memory_card(&mut self) -> Option<Reply> {
        let card = self.memory_book.card.take()?;
        // The volume may have changed since the click: read it again.
        self.memory_book.forget_cache();
        let asked = match card {
            MemoryCard::Edit { memory, text } => {
                let question = self
                    .memory_words(memory)
                    .ok()
                    .and_then(|old| edit_question(memory, &old, &text));
                match question {
                    Some(question) => Some((question, Waiting::Edit { memory, text })),
                    None => {
                        self.notices.push(format!(
                            "{GONE} {memory} was dropped: memory {memory} is gone"
                        ));
                        None
                    }
                }
            }
            MemoryCard::ForgetAll => match self.memory_ids() {
                Ok(all) if !all.is_empty() => Some((
                    format!(
                        "Forget all {} memories with memory_forget_all()? undo brings them back for 10 minutes",
                        all.len()
                    ),
                    Waiting::ForgetAll(all),
                )),
                _ => {
                    self.notices.push(String::from(
                        "Settings' question about forgetting every memory was dropped: none is left",
                    ));
                    None
                }
            },
        };
        let (question, waiting) = asked?;
        let id = self.take_id();
        Some(self.memory_ask(id, question, waiting))
    }
}
