//! A memory row's ask on the card, and its answer (M2). The card's call,
//! which its Allow's ONCE names, holds the exact words a remember or an edit
//! keeps, so the yes is for those words and no others; a forget's card shows
//! the words that go, so a yes knows what it forgets.

use crate::actions::{How, Pending};
use crate::actlog::{Change, Entry, State};
use crate::goalrows::Asked;
use crate::memrows::{Waiting, line};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaimem::remember::MAX_QUESTION;
use termcore::once::{CallArg, call_text};

/// `words` as the card shows them: printable ASCII, `?` for any other
/// character and for `"` and `\\`, as the State line cleans its values; the
/// card (`termcore::menu`) shows nothing else.
pub(crate) fn shown(words: &str) -> String {
    words
        .chars()
        .map(|c| match c {
            ' '..='~' if c != '"' && c != '\\' => c,
            _ => '?',
        })
        .collect()
}

/// `words`, shown and cut with `...` so that `around` bytes and they fit the
/// card's question; `None` if not even a few of them fit.
fn clipped(words: &str, around: usize) -> Option<String> {
    let words = shown(words);
    let room = MAX_QUESTION.checked_sub(around)?;
    if words.len() <= room {
        return Some(words);
    }
    let keep = room.checked_sub("...".len()).filter(|keep| *keep >= 8)?;
    Some(format!("{}...", &words[..keep]))
}

/// Whether `words` reach the card as they are: an edit's new words are
/// bound by the card's ONCE, so they are never cleaned or cut.
fn showable(words: &str) -> bool {
    shown(words) == words
}

/// The card's question for forgetting memory `memory`, which says `words`:
/// the words, cut to fit, then the call.
pub(crate) fn forget_question(memory: u64, words: &str, reason: &str) -> String {
    let call = call_text("memory_forget", &[CallArg::Int(memory as i64)]).unwrap_or_default();
    let bare = format!("Forget memory {memory} with {call}? {reason}");
    let shaped =
        |words: &str| format!("Forget memory {memory}, \"{words}\", with {call}? {reason}");
    match clipped(words, shaped("").len()) {
        Some(words) => shaped(&words),
        None => bare,
    }
}

/// The card's question for changing memory `memory` from `old` to `new`, or
/// `None` if the new words do not fit or are not printable ASCII: they are
/// never cut or cleaned.
pub(crate) fn edit_question(memory: u64, old: &str, new: &str) -> Option<String> {
    let asked = format!("Change memory {memory} to \"{new}\"? y/n");
    if asked.len() > MAX_QUESTION || !showable(new) {
        return None;
    }
    let shaped = |old: &str| format!("Memory {memory} says \"{old}\". {asked}");
    Some(match clipped(old, shaped("").len()) {
        Some(old) => shaped(&old),
        None => asked,
    })
}

impl Shell {
    /// Asks on the card with `question`.
    pub(crate) fn memory_ask(&mut self, id: u64, question: String, waiting: Waiting) -> Reply {
        // What the log keeps of the ask, if it is declined: the row and the
        // memory, never the words.
        let (logged, script) = match &waiting {
            Waiting::Remember(_) => (
                line("memory_remember", None),
                String::from("memory_remember"),
            ),
            Waiting::Edit { memory, .. } => (
                line("memory_edit", Some(*memory)),
                call_text("memory_edit", &[CallArg::Int(*memory as i64)]).unwrap_or_default(),
            ),
            Waiting::Forget(memory) => (
                line("memory_forget", Some(*memory)),
                call_text("memory_forget", &[CallArg::Int(*memory as i64)]).unwrap_or_default(),
            ),
            Waiting::ForgetAll(all) => (
                format!("forget_all ({} memories)", all.len()),
                String::from("memory_forget_all()"),
            ),
        };
        let (call, note) = match &waiting {
            Waiting::Remember(text) => (
                format!("Remember \"{text}\""),
                format!("keeps \"{text}\" for requests that share a word with it"),
            ),
            Waiting::Edit { memory, text } => (
                format!("memory {memory} to \"{text}\""),
                format!("memory {memory} will say \"{text}\"; undo puts its words back"),
            ),
            Waiting::Forget(memory) => (
                call_text("memory_forget", &[CallArg::Int(*memory as i64)]).unwrap_or_default(),
                format!("forgets memory {memory}; undo brings it back for 10 minutes"),
            ),
            Waiting::ForgetAll(_) => (
                String::from("memory_forget_all()"),
                String::from("forgets every memory; undo brings them back for 10 minutes"),
            ),
        };
        let asked = Asked {
            call: &call,
            note,
            question,
            why: "a memory the request did not ask for",
        };
        self.card_ask(id, &logged, asked, |pending| {
            pending.checked.script = script;
            pending.memory = Some(waiting);
        })
    }

    /// `show` for a memory row's ask.
    pub(crate) fn show_memory_ask(&mut self, pending: Pending) -> Reply {
        let id = pending.id;
        let shown = crate::script::shown(id, &pending.checked);
        self.pending = Some(pending);
        Reply {
            ok: true,
            text: format!("memory ask {id}: answer it on its card, Allow or Deny\n{shown}"),
            confirm: Some(id),
            more: false,
        }
    }

    /// The answer to a memory row's ask: an Allow whose ONCE checks carries
    /// it out.
    pub(crate) fn answer_memory(&mut self, mut pending: Pending, text: &str) -> Reply {
        let Some(waiting) = pending.memory.clone() else {
            return Reply::err("nothing to confirm");
        };
        if let Err(reply) = self.allowed(&pending, text) {
            return reply;
        }
        let how = How {
            consent: String::from("yes"),
            ..pending.how.clone()
        };
        let id = pending.id;
        // The volume may have changed since the card asked: read it again.
        self.memory_book.forget_cache();
        let reply = match waiting {
            Waiting::Remember(words) => self.memory_kept(id, &words, how),
            Waiting::Edit { memory, text } => self.memory_edited(id, memory, &text, how),
            Waiting::Forget(memory) => self.memories_forgotten(id, &[memory], how),
            // The yes is for the memories the card counted, no others.
            Waiting::ForgetAll(counted) => match self.memory_ids() {
                Ok(now) if now == counted => self.memories_forgotten(id, &counted, how),
                Ok(_) => Reply::err(
                    "Not forgotten: the memories changed since the card asked; ask again",
                ),
                Err(why) => Reply::err(format!("Not forgotten: {why}")),
            },
        };
        // The model's turn names the memory the yes kept or changed.
        if let Some(logged) = self.memory_book.logged.take() {
            pending.request = logged;
        }
        self.remember(&pending, &reply.text);
        reply
    }

    pub(crate) fn memory_logged(
        &mut self,
        id: u64,
        request: &str,
        call: &str,
        how: How,
        changes: Vec<Change>,
    ) {
        self.memory_book.logged = Some(String::from(request));
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: how.form,
            of: None,
            tier: Some(how.tier),
            pack: None,
            consent: how.consent,
            state: State::Done,
            request: String::from(request),
            script: String::from(call),
            outcome: String::from("ran"),
            changes,
        });
        self.save_log();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forget_card_shows_the_words_cut_to_fit_and_the_call() {
        let asked = forget_question(3, "I use metric units", "you did not name it");
        assert_eq!(
            asked,
            "Forget memory 3, \"I use metric units\", with memory_forget(3)? you did not name it"
        );
        let long = "word ".repeat(40);
        let asked = forget_question(3, &long, "why");
        assert!(asked.len() <= MAX_QUESTION, "{asked}");
        assert!(
            asked.contains("...\", with memory_forget(3)? why"),
            "{asked}"
        );
        let accented = forget_question(3, "my name is Zoë \"Z\"", "why");
        assert!(accented.contains("\"my name is Zo? ?Z?\""), "{accented}");
        assert!(accented.is_ascii(), "{accented}");
    }

    #[test]
    fn an_edit_card_shows_the_old_words_and_never_cuts_the_new() {
        let asked = edit_question(1, "I use metric units", "I use imperial units").unwrap();
        assert_eq!(
            asked,
            "Memory 1 says \"I use metric units\". Change memory 1 to \"I use imperial units\"? y/n"
        );
        assert_eq!(edit_question(1, "a", &"x".repeat(120)), None);
        assert_eq!(edit_question(1, "a", "my name is Zoë"), None);
        let old = edit_question(1, "my name is Zoë", "my name is Zoe").unwrap();
        assert!(
            old.starts_with("Memory 1 says \"my name is Zo?\"."),
            "{old}"
        );
    }
}
