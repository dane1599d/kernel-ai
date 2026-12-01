//! Settings' "What Kernel AI remembers" (agents M3): the `kai:settings`
//! requests that list, edit and forget the person's memories, through the M2
//! memory rows and never the volume. Settings has no route to the `memory`
//! volume, and a change reaches here only with `user`, a real key or click in
//! Settings ([`crate::settings`]); the agent's `ui_act` never sends one, and
//! Settings' window is private to the agent.
//!
//! - **`memories`** lists each memory as `<n> <words>`, its words printable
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
//! card's answer is M2's ([`Shell::answer_memory`]).

use crate::actions::How;
use crate::actlog::Form;
use crate::memask::{edit_question, shown};
use crate::memrows::Waiting;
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

/// A Settings change waiting for the card: its question and what its yes
/// carries out.
#[derive(Clone, Debug)]
pub(crate) struct MemoryCard {
    question: String,
    waiting: Waiting,
}

/// Memory `which`'s number, as Settings sends it.
fn memory_of(which: &str) -> Result<u64, String> {
    which
        .parse::<u64>()
        .ok()
        .filter(|_| which.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| String::from("a memory is named by its number"))
}

/// A row's reply as a `kai:settings` answer.
fn answer(reply: Reply) -> Result<String, String> {
    match reply.ok {
        true => Ok(reply.text),
        false => Err(reply.text),
    }
}

impl Shell {
    /// `memories <skip>`: each memory as `<n> <words>`, newest first.
    pub(crate) fn settings_memories(&mut self, skip: usize) -> Result<String, String> {
        let store = self
            .memories()
            .map_err(|why| format!("the memories could not be read: {why}"))?;
        let lines: Vec<String> = store
            .list(Who::User)
            .iter()
            .map(|m| format!("{} {}", m.id, shown(&m.text)))
            .collect();
        Ok(paging::page(&lines, skip))
    }

    /// `memory-forget <n>`: the person's click forgets it, with undo.
    pub(crate) fn settings_memory_forget(&mut self, which: &str) -> Result<String, String> {
        let memory = memory_of(which)?;
        self.memory_words(memory)?;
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

    /// `memory-edit <n> <words>`: asks on the card with the exact words.
    pub(crate) fn settings_memory_edit(&mut self, rest: &str) -> Result<String, String> {
        let (which, words) = rest
            .split_once(' ')
            .ok_or_else(|| String::from("memory-edit takes a memory's number and its new words"))?;
        let memory = memory_of(which)?;
        let old = self.memory_words(memory)?;
        let question = edit_question(memory, &old, words).ok_or_else(|| {
            String::from(
                "Not changed: the card cannot show those words (too long, or not plain text)",
            )
        })?;
        let waiting = Waiting::Edit {
            memory,
            text: String::from(words),
        };
        self.queue_memory_card(question, waiting)
    }

    /// `memory-forget-all`: asks on the card with how many.
    pub(crate) fn settings_memory_forget_all(&mut self) -> Result<String, String> {
        let all = self
            .memory_ids()
            .map_err(|why| format!("the memories could not be read: {why}"))?;
        if all.is_empty() {
            return Err(String::from("Kai remembers nothing yet"));
        }
        let question = format!(
            "Forget all {} memories with memory_forget_all()? undo brings them back for 10 minutes",
            all.len()
        );
        self.queue_memory_card(question, Waiting::ForgetAll(all))
    }

    /// Puts a Settings change in line for the card, one at a time.
    fn queue_memory_card(&mut self, question: String, waiting: Waiting) -> Result<String, String> {
        if self.memory_book.card.is_some() {
            return Err(String::from(
                "a memory question already waits for the card: answer it first",
            ));
        }
        self.memory_book.card = Some(MemoryCard { question, waiting });
        Ok(String::from(ON_CARD))
    }

    /// Whether a Settings change waits for the card.
    pub(crate) fn memory_card_waiting(&self) -> bool {
        self.memory_book.card.is_some()
    }

    /// The waiting Settings change, on the card.
    pub(crate) fn take_memory_card(&mut self) -> Option<Reply> {
        let MemoryCard { question, waiting } = self.memory_book.card.take()?;
        let id = self.take_id();
        Some(self.memory_ask(id, question, waiting))
    }
}
