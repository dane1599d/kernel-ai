//! The memory rows (ADR 0013 §3; M2): the person's facts and preferences,
//! carried out by the shell over `kaimem`'s store (`memstore`).
//!
//! - **`memory_remember`** keeps the line's own words when the line asks
//!   ("remember that I use metric units", `kaimem::remember::from_line`),
//!   whatever text the model wrote. One the model proposes asks on the card
//!   with its exact text (`Remember "…"? y/n`). One decided by something read
//!   (Content), or whose words came from a window, a selection or the apps
//!   turn and not the line, is refused, never asked: data cannot plant one. A
//!   text that permits or sets a standing action is no memory, whoever asks
//!   (`kaimem::directive`).
//! - **`memory_edit`** runs only when the line says "change memory N to
//!   <words>" with the call's id and exactly its words (`membind`), and asks
//!   with the memory's words and the new ones otherwise; Content and data
//!   never write one either.
//! - **`memory_forget`** runs only on the memory the line binds (`membind`),
//!   and asks showing the memory's words otherwise; undo brings it back for
//!   10 minutes, then the sweep drops it. **`memory_forget_all`** asks, then
//!   forgets the memories its card counted.
//! - **`memory_list`** and **`memory_search`** read.
//!
//! A forget, an edit, or the undo of a remember empties llm's conversation,
//! so words the model echoed from State do not outlive the memory there.
//! An agent's step reaches the rows only as a packaged agent whose manifest
//! has a `memory` line, in its own scope (`agentmem`, row P3); every other
//! agent's is refused ([`PERSON_ONLY`]).

use crate::actions::How;
use crate::actlog::Change;
use crate::membind::{binds, from_data, parse_edit};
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

/// What a proposal whose words came from data is told (r204 item 9).
const FROM_DATA: &str = "a memory is never made from what a window, a selection or an app shows; say \"remember …\" yourself";

/// Whether row `name`'s request is kept only as [`line`]: every memory row,
/// since a remember, an edit, a forget or a search's query may hold a
/// memory's words.
pub(crate) fn scrubbed(name: &str) -> Option<&'static str> {
    [
        "memory_remember",
        "memory_edit",
        "memory_forget",
        "memory_forget_all",
        "memory_list",
        "memory_search",
    ]
    .into_iter()
    .find(|row| *row == name)
}

/// What llm's memory of a scrubbed row's turn keeps as its call: the row,
/// tagged as a call with no arguments, which llm's `decode_remember` takes
/// (r204 item 4).
pub(crate) fn scrubbed_call(row: &str) -> String {
    llmproto::act::Call {
        name: String::from(row),
        arguments: serde_json::Map::new(),
    }
    .text()
}

/// What llm's memory of a `memory_list` or `memory_search` turn keeps in
/// place of what it showed, which is the memories' words.
pub(crate) const SHOWN: &str = "Showed the memories Kai keeps";

/// Whether row `name` shows memories' words, which no model turn keeps.
pub(crate) fn shows_memories(name: &str) -> bool {
    matches!(name, "memory_list" | "memory_search")
}

/// What the log keeps for such a request in place of its line: `remember
/// (memory 12)`, or `remember (none kept)`.
pub(crate) fn line(row: &str, memory: Option<u64>) -> String {
    let verb = row.strip_prefix("memory_").unwrap_or(row);
    match memory {
        Some(memory) => format!("{verb} (memory {memory})"),
        // A read that did not run shows nothing.
        None if matches!(verb, "list" | "search") => String::from(verb),
        None => format!("{verb} (none kept)"),
    }
}

/// What a memory row's ask waits on.
#[derive(Clone, Debug)]
pub(crate) enum Waiting {
    Remember(String),
    Edit {
        memory: u64,
        text: String,
    },
    Forget(u64),
    /// The memories the card counted: its yes forgets those, and is refused
    /// if the set changed since.
    ForgetAll(Vec<u64>),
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

/// Whether the door's decision lets a forget or an edit run unasked: the run
/// tier, and not a vague line's reading (`TakenAs`), which asks.
fn runs(decision: Decision) -> bool {
    decision.tier == Tier::Run && decision.why != Why::TakenAs
}

/// A call made at the run tier, its consent `asked`.
pub(crate) fn ran() -> How {
    How {
        form: crate::actlog::Form::Call,
        tier: Tier::Run,
        consent: String::from("asked"),
    }
}

impl Shell {
    /// Empties llm's conversation after a memory changed, so words the model
    /// echoed from State do not outlive it there; a refusal (a busy llm) is
    /// audited, so it is seen.
    ///
    /// Once llm took it, the requests whose State carried a memory since the
    /// last such `new` mask their console log lines; a refused one, owed, keeps
    /// them for the next.
    pub(crate) fn forget_conversation(&self) {
        match self.host.forget() {
            Ok(()) => self.unlog_in_view(u64::MAX),
            Err(why) => {
                self.memory_book.in_view_owed.set(Some(self.next_id));
                self.host.audit(&format!(
                    "memory: llm kept its conversation after a memory changed: {why}"
                ));
            }
        }
    }

    /// Once the host's retry got llm to take an owed `new` (on its idle tick,
    /// or inside a later request's `act`), the requests before the refusal
    /// are masked. Those after it stay, and so does whether later ones join:
    /// the retry may have come before such a request's answer, which a later
    /// request's history then holds.
    pub(crate) fn settle_in_view(&self) {
        if let Some(before) = self.memory_book.in_view_owed.get()
            && !self.host.forget_owed()
        {
            self.unlog_in_view(before);
        }
    }

    /// Masks each request in [`crate::memstore::MemoryBook::in_view`] before
    /// request `before` and drops it; with none left after it (llm took the
    /// `new` at once, `u64::MAX`), later requests join no more.
    fn unlog_in_view(&self, before: u64) {
        self.memory_book.in_view_owed.set(None);
        if before == u64::MAX {
            self.memory_book.follows.set(false);
        }
        let mut in_view = self.memory_book.in_view.borrow_mut();
        let ids: alloc::vec::Vec<u64> = in_view.iter().copied().filter(|&id| id < before).collect();
        in_view.retain(|&id| id >= before);
        drop(in_view);
        for id in ids {
            self.host.unlog(id, false);
        }
    }

    /// A memory row's call, which `call_row` hands here with its tier decided.
    pub(crate) fn memory_call(
        &mut self,
        id: u64,
        request: &str,
        row: &str,
        values: &[(&'static str, String)],
        decision: Decision,
    ) -> Reply {
        // The request's console log lines may hold a memory's words (M2),
        // those it writes later too (an Allow on its card, its outcome).
        self.host.unlog(id, true);
        if let Some(caller) = self.agent_acting().map(|a| a.caller().clone()) {
            return self.agent_memory_call(id, &caller, row, values, decision);
        }
        let memory = value(values, "id").and_then(|v| v.parse::<u64>().ok());
        let text = value(values, "text").unwrap_or_default();
        match (row, memory) {
            ("memory_list", _) => self.memory_list_as(id, None, None),
            ("memory_search", _) => {
                self.memory_list_as(id, Some(value(values, "query").unwrap_or("")), None)
            }
            ("memory_remember", _) => self.memory_remember(id, request, text, decision),
            ("memory_edit", Some(memory)) => self.memory_edit(id, request, memory, text, decision),
            ("memory_forget", Some(memory)) => self.memory_forget(id, request, memory, decision),
            ("memory_forget_all", _) => self.memory_forget_all(id),
            _ => Reply::err(format!("{row} needs its id")),
        }
    }

    /// Whether `text`, which the line does not hold, came from the data the
    /// request sent the model, as it saw it: the focused window's title and
    /// the selection, cleaned and cut, and the apps turn.
    fn memory_from_data(&self, request: &str, text: &str) -> bool {
        let Some(sent) = &self.memory_book.sent else {
            return false;
        };
        let values: Vec<&str> = sent.values.iter().map(String::as_str).collect();
        from_data(request, text, &values, &[sent.apps.as_str()])
    }

    /// `memory_remember`: the line's own words run; the model's ask; Content's,
    /// and data's, are refused.
    fn memory_remember(&mut self, id: u64, request: &str, text: &str, decision: Decision) -> Reply {
        let label = label(decision);
        let asker = match (label, kaimem::remember::from_line(request)) {
            (Label::Literal, Some(_)) => Asker::Line(request),
            _ => Asker::Proposal { text, label },
        };
        let proposed = matches!(asker, Asker::Proposal { .. });
        // Settings' switch (`crate::memprefs`): off, a proposal is refused.
        match kaimem::remember::decide(asker, self.memory_proposals()) {
            Verdict::Refused(why) => Reply::err(format!("Not remembered: {why}")),
            _ if proposed && self.memory_from_data(request, text) => {
                Reply::err(format!("Not remembered: {FROM_DATA}"))
            }
            Verdict::Runs { text, .. } if decision.tier == Tier::Run => {
                self.memory_kept(id, &text, ran())
            }
            Verdict::Runs { text, .. } => {
                let question = kaimem::remember::question(&text);
                self.memory_ask(id, question, Waiting::Remember(text))
            }
            Verdict::Asks { text, question, .. } => {
                self.memory_ask(id, question, Waiting::Remember(text))
            }
        }
    }

    /// Keeps `text` for the person, logged with forgetting it as its undo.
    pub(crate) fn memory_kept(&mut self, id: u64, text: &str, how: How) -> Reply {
        self.memory_kept_in(id, text, kaimem::record::Scope::All, how)
    }

    /// Keeps `text` in `scope`, written as its owner: the person for `all`,
    /// else the agent it names, whom the store holds to its own scope.
    pub(crate) fn memory_kept_in(
        &mut self,
        id: u64,
        text: &str,
        scope: kaimem::record::Scope,
        how: How,
    ) -> Reply {
        let time = self.host.wall_ns();
        let owner = scope.clone();
        let who = match &owner {
            kaimem::record::Scope::All => Who::User,
            kaimem::record::Scope::Agent(name) => Who::Agent(name),
        };
        // The store keeps its rules (the same text twice, at most 512); the
        // memory is kept once its own file is written.
        let made = self.memories().and_then(|store| {
            let had = store.list(Who::User).len();
            let memory = store.remember(who, text, scope, id, time)?;
            let new = store.list(Who::User).len() > had;
            let kept = store.get(Who::User, memory).cloned();
            Ok((memory, new, kept))
        });
        let memory = match made {
            Ok((memory, false, _)) => {
                // `why` and the model's turn name the memory, not the words.
                self.memory_book.logged = Some(line("memory_remember", Some(memory)));
                self.shown = Some(format!("already remembered memory {memory}"));
                return Reply::ok(format!("Kai already remembers that (memory {memory})"));
            }
            Ok((memory, true, Some(kept))) => match self.write_memory(&kept) {
                Ok(()) => memory,
                Err(why) => return Reply::err(format!("Not remembered: {why}")),
            },
            Ok((_, true, None)) => return Reply::err("Not remembered: the store lost it"),
            Err(why) => return Reply::err(format!("Not remembered: {why}")),
        };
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
        let logged = line("memory_remember", Some(memory));
        self.memory_logged(id, &logged, "memory_remember", how, alloc::vec![change]);
        self.shown = Some(format!("remembered memory {memory}"));
        Reply::ok(format!("Kai will remember that (memory {memory}). undo"))
    }

    /// Every kept memory's id and words, for [`binds`].
    fn memory_texts(&mut self) -> Vec<(u64, String)> {
        let mut texts = Vec::new();
        for memory in self.memory_ids().unwrap_or_default() {
            if let Ok(words) = self.memory_words(memory) {
                texts.push((memory, words));
            }
        }
        texts
    }

    /// `memory_edit`: runs only when the line says "change memory N to
    /// <words>" with exactly this call's id and words; asks otherwise.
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
        let old = match self.memory_words(memory) {
            Ok(old) => old,
            Err(why) => return Reply::err(why),
        };
        let parsed = parse_edit(request) == Some((memory, text));
        if !parsed && self.memory_from_data(request, text) {
            return Reply::err(format!("Not changed: {FROM_DATA}"));
        }
        if runs(decision) && parsed {
            return self.memory_edited(id, memory, text, ran());
        }
        let Some(question) = crate::memask::edit_question(memory, &old, text) else {
            return Reply::err(
                "Not changed: the card cannot show those words (too long, or not plain text); say them yourself",
            );
        };
        let waiting = Waiting::Edit {
            memory,
            text: text.to_string(),
        };
        self.memory_ask(id, question, waiting)
    }

    pub(crate) fn memory_edited(&mut self, id: u64, memory: u64, text: &str, how: How) -> Reply {
        self.memory_edited_as(id, memory, text, how, Who::User)
    }

    /// [`Shell::memory_edited`] written as `who`, whom the store holds to
    /// the memories it may write.
    pub(crate) fn memory_edited_as(
        &mut self,
        id: u64,
        memory: u64,
        text: &str,
        how: How,
        who: Who,
    ) -> Reply {
        let time = self.host.wall_ns();
        // The store checks the words; the next version is written and the
        // one before goes to the trash, which keeps it for the undo, in one
        // change.
        let edited = self.memories().and_then(|store| {
            store.edit(who, memory, text, time)?;
            store
                .get(Who::User, memory)
                .cloned()
                .ok_or_else(|| format!("no memory {memory}"))
        });
        let edited = match edited {
            Ok(edited) => edited,
            Err(why) => return Reply::err(format!("Not changed: {why}")),
        };
        let trash = match self.replace_memory(&edited) {
            Ok(trash) => trash,
            Err(why) => return Reply::err(format!("Not changed: {why}")),
        };
        // Only the person's words reach llm's conversation (`kaimem::prompt`).
        if edited.scope == kaimem::record::Scope::All {
            self.forget_conversation();
        }
        let change = Change {
            action: String::from("memory_edit"),
            owner: String::from("memory"),
            res: format!("memory {memory}"),
            before: String::from("kept"),
            after: String::from("edited"),
            // A trash id the trash could not then name: the edit stands, and
            // its undo refuses (no item 0).
            inverse: Some(Inverse::Memory {
                id: memory,
                how: MemoryUndo::Edit(trash.unwrap_or(0)),
            }),
        };
        let call = call_text("memory_edit", &[CallArg::Int(memory as i64)]).unwrap_or_default();
        let logged = line("memory_edit", Some(memory));
        self.memory_logged(id, &logged, &call, how, alloc::vec![change]);
        self.shown = Some(format!("edited memory {memory}"));
        Reply::ok(format!("Memory {memory} changed. undo"))
    }

    /// `memory_forget`: runs only on the memory the line binds, and asks with
    /// its words otherwise.
    fn memory_forget(&mut self, id: u64, request: &str, memory: u64, decision: Decision) -> Reply {
        let words = match self.memory_words(memory) {
            Ok(words) => words,
            Err(why) => return Reply::err(why),
        };
        let kept = self.memory_texts();
        if runs(decision) && binds(request, memory, &kept) {
            return self.memories_forgotten(id, &[memory], ran());
        }
        let reason = match runs(decision) {
            true => String::from("the line does not name that memory"),
            false => crate::agentcore::reason_of(decision.why),
        };
        let question = crate::memask::forget_question(memory, &words, &reason);
        self.memory_ask(id, question, Waiting::Forget(memory))
    }

    /// `memory_forget_all`: always asks, with how many.
    fn memory_forget_all(&mut self, id: u64) -> Reply {
        let all = match self.memory_ids() {
            Ok(all) => all,
            Err(why) => return Reply::err(format!("the memories could not be read: {why}")),
        };
        if all.is_empty() {
            return Reply::ok(String::from("Kai remembers nothing yet"));
        }
        let question = format!(
            "Forget all {} memories with memory_forget_all()? undo brings them back for 10 minutes",
            all.len()
        );
        self.memory_ask(id, question, Waiting::ForgetAll(all))
    }

    /// Forgets each of `memories`, logged with bringing it back as its undo.
    pub(crate) fn memories_forgotten(&mut self, id: u64, memories: &[u64], how: How) -> Reply {
        // Each memory's files go to the trash, which keeps the newest for the
        // undo for 10 minutes; then the sweep drops them for good.
        let mut forgot = Vec::new();
        let mut stayed: Vec<String> = Vec::new();
        // Only the person's words reach llm's conversation: an agent's own
        // forget leaves it be. One the store left out counts as the person's.
        let persons = memories.iter().any(|&memory| {
            self.memories()
                .ok()
                .and_then(|store| store.get(Who::User, memory))
                .is_none_or(|kept| kept.scope == kaimem::record::Scope::All)
        });
        for &memory in memories {
            match self.trash_memory(memory) {
                Ok(trash) => forgot.push((memory, trash)),
                Err(why) => {
                    self.host.audit(&format!("memory {memory}: {why}"));
                    stayed.push(format!("{memory}"));
                }
            }
        }
        if !forgot.is_empty() && persons {
            self.forget_conversation();
        }
        let changes: Vec<Change> = forgot
            .iter()
            .map(|&(memory, trash)| Change {
                action: String::from("memory_forget"),
                owner: String::from("memory"),
                res: format!("memory {memory}"),
                before: String::from("kept"),
                after: String::from("forgotten"),
                // A trash id the trash could not then name: the forget
                // stands, and its undo refuses (no item 0).
                inverse: Some(Inverse::Memory {
                    id: memory,
                    how: MemoryUndo::Restore(trash.unwrap_or(0)),
                }),
            })
            .collect();
        // The entry names ids only, never the line's words.
        let (call, said, logged) = match forgot.as_slice() {
            [] => return Reply::err("Nothing was forgotten"),
            [(one, _)] if memories.len() == 1 => (
                call_text("memory_forget", &[CallArg::Int(*one as i64)]).unwrap_or_default(),
                format!("Memory {one} forgotten"),
                line("memory_forget", Some(*one)),
            ),
            many => (
                String::from("memory_forget_all()"),
                format!("{} memories forgotten", many.len()),
                format!("forget_all ({} memories)", many.len()),
            ),
        };
        self.memory_logged(id, &logged, &call, how, changes);
        self.shown = Some(logged);
        // Any that could not go is named, so no one takes it for gone.
        let kept = match stayed.as_slice() {
            [] => String::new(),
            [one] => format!("; memory {one} was not forgotten and stays"),
            many => format!("; memories {} were not forgotten and stay", many.join(", ")),
        };
        Reply::ok(format!(
            "{said}; gone for good in 10 minutes unless you undo{kept}"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vague_lines_reading_never_runs_a_forget_or_an_edit() {
        let decided = |tier, why| Decision { tier, why };
        assert!(runs(decided(Tier::Run, Why::Read)));
        assert!(!runs(decided(Tier::Run, Why::TakenAs)));
        assert!(!runs(decided(Tier::Ask, Why::Read)));
    }
}
