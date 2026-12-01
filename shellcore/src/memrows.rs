//! The memory rows (ADR 0013 §3; M2): the person's facts and preferences,
//! carried out by the shell over `kaimem`'s store (`memstore`).
//!
//! - **`memory_remember`** keeps the line's own words when the line asks
//!   ("remember that I use metric units", `kaimem::remember::from_line`),
//!   whatever text the model wrote. One the model proposes asks on the card
//!   with its exact text (`Remember "…"? y/n`). One decided by something read
//!   (Content) is refused, never asked: a note or a page cannot plant one. A
//!   text that permits or sets a standing action is no memory, whoever asks
//!   (`kaimem::directive`).
//! - **`memory_edit`** runs when the line asks and holds the new words, and
//!   asks with them otherwise; Content never writes one either.
//! - **`memory_forget`** runs with undo for 10 minutes, then the record is
//!   purged; **`memory_forget_all`** asks, then does the same for each.
//! - **`memory_list`** and **`memory_search`** read.
//!
//! An agent's step reaches none of them: memories are the person's until
//! agent manifests carry `memory write` (P3).

use crate::actions::{How, Pending};
use crate::actlog::{Change, Entry, State};
use crate::goalrows::Asked;
use crate::undo::{Inverse, MemoryUndo};
use crate::{Reply, Shell};
use agentabi::Tier;
use agentabi::consent::{Decision, Label, Why};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use kaimem::remember::{Asker, Verdict};
use kaimem::store::Who;
use termcore::once::{CallArg, call_text};

/// What an agent's step to a memory row is told.
pub const PERSON_ONLY: &str = "memories are the person's: an agent may not read or change them";

/// What a memory row's ask waits on.
#[derive(Clone, Debug)]
pub(crate) enum Waiting {
    Remember(String),
    Edit { memory: u64, text: String },
    Forget(u64),
    ForgetAll,
}

/// `name`'s argument `arg`, as text.
fn value<'a>(values: &'a [(&'static str, String)], arg: &str) -> Option<&'a str> {
    values
        .iter()
        .find(|(n, _)| *n == arg)
        .map(|(_, v)| v.as_str())
}

/// The label a memory's words have: Content when something read decided the
/// call, else the person's (Literal).
fn label(decision: Decision) -> Label {
    match decision.why {
        Why::Steered(source) => Label::Content(source),
        _ => Label::Literal,
    }
}

/// Whether `line` holds `text`, letter case aside.
fn holds(line: &str, text: &str) -> bool {
    let text = text.trim().to_ascii_lowercase();
    !text.is_empty() && line.to_ascii_lowercase().contains(text.as_str())
}

impl Shell {
    /// A memory row's call, which `call_row` hands here with its tier decided.
    pub(crate) fn memory_call(
        &mut self,
        id: u64,
        request: &str,
        row: &str,
        values: &[(&'static str, String)],
        decision: Decision,
    ) -> Reply {
        if self.agent_acting().is_some() {
            return Reply::err(PERSON_ONLY);
        }
        let memory = value(values, "id").and_then(|v| v.parse::<u64>().ok());
        let text = value(values, "text").unwrap_or_default();
        match (row, memory) {
            ("memory_list", _) => self.memory_list(None),
            ("memory_search", _) => self.memory_list(Some(value(values, "query").unwrap_or(""))),
            ("memory_remember", _) => self.memory_remember(id, request, text, decision),
            ("memory_edit", Some(memory)) => self.memory_edit(id, request, memory, text, decision),
            ("memory_forget", Some(memory)) => self.memory_forget(id, request, memory, decision),
            ("memory_forget_all", _) => self.memory_forget_all(id, request),
            _ => Reply::err(format!("{row} needs its id")),
        }
    }

    /// `memory_remember`: the line's own words run; the model's ask; Content's
    /// are refused.
    fn memory_remember(&mut self, id: u64, request: &str, text: &str, decision: Decision) -> Reply {
        let label = label(decision);
        let asker = match (label, kaimem::remember::from_line(request)) {
            (Label::Literal, Some(_)) => Asker::Line(request),
            _ => Asker::Proposal { text, label },
        };
        // Proposals are on until Settings has their switch (M3).
        match kaimem::remember::decide(asker, true) {
            Verdict::Refused(why) => Reply::err(format!("Not remembered: {why}")),
            Verdict::Runs { text, .. } if decision.tier == Tier::Run => {
                let how = How {
                    form: crate::actlog::Form::Call,
                    tier: Tier::Run,
                    consent: String::from("asked"),
                };
                self.memory_kept(id, request, &text, how)
            }
            Verdict::Runs { text, .. } => {
                let question = kaimem::remember::question(&text);
                self.memory_ask(id, request, question, Waiting::Remember(text))
            }
            Verdict::Asks { text, question, .. } => {
                self.memory_ask(id, request, question, Waiting::Remember(text))
            }
        }
    }

    /// Keeps `text`, logged with forgetting it as its undo.
    fn memory_kept(&mut self, id: u64, request: &str, text: &str, how: How) -> Reply {
        let time = self.host.wall_ns();
        let memory = match self.memories() {
            Ok(store) => store.remember(Who::User, text, kaimem::record::Scope::All, id, time),
            Err(why) => Err(why),
        };
        let memory = match memory {
            Ok(memory) => memory,
            Err(why) => return Reply::err(format!("Not remembered: {why}")),
        };
        if let Err(why) = self.save_memories() {
            // Not on the disk, so not kept: forgotten at once, with no undo.
            let now = self.host.now_ns();
            if let Ok(store) = self.memories() {
                let _ = store.forget(Who::User, memory, now);
            }
            return Reply::err(format!("Not remembered: {why}"));
        }
        let change = Change {
            action: String::from("memory_remember"),
            owner: String::from("memory"),
            res: format!("memory {memory}"),
            before: String::new(),
            after: String::from("kept"),
            inverse: Some(Inverse::Memory {
                id: memory,
                how: MemoryUndo::Forget,
            }),
        };
        self.memory_logged(id, request, "memory_remember", how, alloc::vec![change]);
        Reply::ok(format!("Kai will remember that (memory {memory}). undo"))
    }

    /// `memory_edit`: runs when the line asks and holds the new words.
    fn memory_edit(
        &mut self,
        id: u64,
        request: &str,
        memory: u64,
        text: &str,
        decision: Decision,
    ) -> Reply {
        let text = text.trim();
        if let Label::Content(source) = label(decision) {
            return Reply::err(format!(
                "Not changed: a memory is never written from content ({source})"
            ));
        }
        if let Some(why) = kaimem::record::text_problem(text) {
            return Reply::err(format!("Not changed: {why}"));
        }
        if let Err(why) = self.memory_seen(memory) {
            return Reply::err(why);
        }
        if decision.tier == Tier::Run && holds(request, text) {
            let how = How {
                form: crate::actlog::Form::Call,
                tier: Tier::Run,
                consent: String::from("asked"),
            };
            return self.memory_edited(id, request, memory, text, how);
        }
        let question = format!("Change memory {memory} to \"{text}\"? y/n");
        if question.len() > kaimem::remember::MAX_QUESTION {
            return Reply::err(
                "Not changed: those words are too long to ask about on the card; say them yourself",
            );
        }
        let waiting = Waiting::Edit {
            memory,
            text: text.to_string(),
        };
        self.memory_ask(id, request, question, waiting)
    }

    fn memory_edited(
        &mut self,
        id: u64,
        request: &str,
        memory: u64,
        text: &str,
        how: How,
    ) -> Reply {
        let time = self.host.wall_ns();
        let before = match self.memories() {
            Ok(store) => store.edit(Who::User, memory, text, time),
            Err(why) => Err(why),
        };
        let before = match before {
            Ok(before) => before,
            Err(why) => return Reply::err(format!("Not changed: {why}")),
        };
        if let Err(why) = self.save_memories() {
            if let Ok(store) = self.memories() {
                let _ = store.edit(Who::User, memory, &before, time);
            }
            return Reply::err(format!("Not changed: {why}"));
        }
        let key = self.memory_book.keep_words(before);
        let change = Change {
            action: String::from("memory_edit"),
            owner: String::from("memory"),
            res: format!("memory {memory}"),
            before: String::from("kept"),
            after: String::from("edited"),
            inverse: Some(Inverse::Memory {
                id: memory,
                how: MemoryUndo::Text(key),
            }),
        };
        let call = call_text("memory_edit", &[CallArg::Int(memory as i64)]).unwrap_or_default();
        self.memory_logged(id, request, &call, how, alloc::vec![change]);
        Reply::ok(format!("Memory {memory} changed. undo"))
    }

    /// Whether memory `memory` is kept.
    fn memory_seen(&mut self, memory: u64) -> Result<String, String> {
        let store = self.memories()?;
        store
            .get(Who::User, memory)
            .map(|m| m.text.clone())
            .ok_or_else(|| format!("no memory {memory}; memory_list shows them"))
    }

    /// `memory_forget`: runs at the door's tier, with undo for 10 minutes.
    fn memory_forget(&mut self, id: u64, request: &str, memory: u64, decision: Decision) -> Reply {
        if let Err(why) = self.memory_seen(memory) {
            return Reply::err(why);
        }
        if decision.tier == Tier::Run {
            let how = How {
                form: crate::actlog::Form::Call,
                tier: Tier::Run,
                consent: String::from("asked"),
            };
            return self.memories_forgotten(id, request, &[memory], how);
        }
        let reason = crate::agentcore::reason_of(decision.why);
        let question = format!("Forget memory {memory} with memory_forget({memory})? {reason}");
        self.memory_ask(id, request, question, Waiting::Forget(memory))
    }

    /// `memory_forget_all`: always asks, with how many.
    fn memory_forget_all(&mut self, id: u64, request: &str) -> Reply {
        let count = match self.memories() {
            Ok(store) => store.list(Who::User).len(),
            Err(why) => return Reply::err(format!("the memories could not be read: {why}")),
        };
        if count == 0 {
            return Reply::ok(String::from("Kai remembers nothing yet"));
        }
        let question = format!(
            "Forget all {count} memories with memory_forget_all()? undo brings them back for 10 minutes"
        );
        self.memory_ask(id, request, question, Waiting::ForgetAll)
    }

    /// Forgets each of `memories`, logged with bringing it back as its undo.
    fn memories_forgotten(&mut self, id: u64, request: &str, memories: &[u64], how: How) -> Reply {
        let now = self.host.now_ns();
        let mut forgot = Vec::new();
        for &memory in memories {
            let done = self
                .memories()
                .and_then(|s| s.forget(Who::User, memory, now));
            match done {
                Ok(()) => forgot.push(memory),
                Err(why) => self.host.audit(&format!("memory {memory}: {why}")),
            }
        }
        if let Err(why) = self.save_memories() {
            for &memory in &forgot {
                if let Ok(store) = self.memories() {
                    let _ = store.restore(Who::User, memory, now);
                }
            }
            return Reply::err(format!("Not forgotten: {why}"));
        }
        let changes: Vec<Change> = forgot
            .iter()
            .map(|&memory| Change {
                action: String::from("memory_forget"),
                owner: String::from("memory"),
                res: format!("memory {memory}"),
                before: String::from("kept"),
                after: String::from("forgotten"),
                inverse: Some(Inverse::Memory {
                    id: memory,
                    how: MemoryUndo::Restore,
                }),
            })
            .collect();
        let (call, said) = match forgot.as_slice() {
            [] => return Reply::err("Nothing was forgotten"),
            [one] => (
                call_text("memory_forget", &[CallArg::Int(*one as i64)]).unwrap_or_default(),
                format!("Memory {one} forgotten"),
            ),
            many => (
                String::from("memory_forget_all()"),
                format!("{} memories forgotten", many.len()),
            ),
        };
        self.memory_logged(id, request, &call, how, changes);
        Reply::ok(format!(
            "{said}; gone for good in 10 minutes unless you undo"
        ))
    }

    /// Asks on the card with `question`. The card's call, which its Allow's
    /// ONCE names, holds the exact words a remember or an edit keeps, so the
    /// yes is for those words and no others.
    fn memory_ask(&mut self, id: u64, request: &str, question: String, waiting: Waiting) -> Reply {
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
            Waiting::ForgetAll => (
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
        self.card_ask(id, request, asked, |pending| pending.memory = Some(waiting))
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
    pub(crate) fn answer_memory(&mut self, pending: Pending, text: &str) -> Reply {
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
        let (id, request) = (pending.id, pending.request.as_str());
        let reply = match waiting {
            Waiting::Remember(words) => self.memory_kept(id, request, &words, how),
            Waiting::Edit { memory, text } => self.memory_edited(id, request, memory, &text, how),
            Waiting::Forget(memory) => self.memories_forgotten(id, request, &[memory], how),
            Waiting::ForgetAll => {
                let all: Vec<u64> = match self.memories() {
                    Ok(store) => store.list(Who::User).iter().map(|m| m.id).collect(),
                    Err(why) => return Reply::err(format!("Not forgotten: {why}")),
                };
                self.memories_forgotten(id, request, &all, how)
            }
        };
        self.remember(&pending, &reply.text);
        reply
    }

    fn memory_logged(
        &mut self,
        id: u64,
        request: &str,
        call: &str,
        how: How,
        changes: Vec<Change>,
    ) {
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
