//! The `c>` prompt in the shell (ADR 0012 D1, D4, D5; P4 task 12): `:c`
//! enters C mode and `:rhai` leaves it; `:c <entry>` runs one entry from
//! `kai>`. Each entry goes to the `cc` service (`kai-cc 1`, promptcore's wire).
//! When it calls a `kai` import, cc stops at a `need`, the call goes through
//! the one door as part of the entry ([`Shell::entry_call`]), and its value
//! goes back with `resume`. A call that asks stops the entry at the user's
//! prompt until they answer.
//!
//! - **Only `kai` imports**: a `need` names one of the rows the one door runs
//!   (the bound, file and package rows), or it is refused. cc runs untrusted
//!   code, so the shell's own words (`undo`, `script`, `say`) never come from
//!   it.
//! - **Answers come from the prompt**: an entry waiting on a question goes
//!   on only for `answer <its id> …`, which the terminal sends from that
//!   question's own prompt; anything else drops the entry.
//! - **Bounded**: at most [`MAX_CALLS`] calls per entry, and Ctrl-C between
//!   them.
//! - **One entry, one log entry**: the calls of an entry join one actlog
//!   entry ([`Shell::entry_end`]); a failed entry is put back at once. A
//!   content read that asked labels the rest of the entry as one that ran
//!   at once does (ADR 0002 D6).
//! - `undo`, `:dis`, `:defs`, `:reset` and a restarted cc: `session.rs`.
//! - `:save <name>` and `:load <name>`: `files.rs`.
//! - `? <request>` and `:keep`, Kai's own C programs: `program.rs`.

pub(crate) mod program;

pub use program::MAX_REPAIRS as C_REPAIRS;
mod files;
mod saved;
mod session;

use crate::{CANCEL_ENTRY, Reply, Shell};
use agentabi::{RetType, Returns};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use llmproto::script::Lang;
use promptcore::wire::{Record, Request, parse_reply};
use session::{Ran, no_session, resume};

/// Kai's program running in its own session (`program.rs`).
#[derive(Clone, Debug)]
struct ModelRun {
    program: String,
    /// What it defined, for `:keep`.
    names: Vec<String>,
}

/// Most `kai` calls one entry may make: each goes through the one door and
/// into the log.
pub const MAX_CALLS: u32 = 256;

/// An entry stopped at the user's prompt by a call that asks.
#[derive(Clone, Debug)]
struct Waiting {
    seq: u64,
    text: String,
    /// The `need` record's id.
    need: u64,
    /// The asked call's id, for [`Shell::take_value`], and its row.
    ask: u64,
    row: String,
    /// What the entry printed before it stopped.
    shown: String,
}

/// The shell's side of `c>`.
#[derive(Clone, Debug, Default)]
pub(crate) struct CMode {
    /// At `c>` rather than `kai>`.
    on: bool,
    /// cc has this shell's session open.
    open: bool,
    seq: u64,
    ran: Vec<Ran>,
    waiting: Option<Waiting>,
    /// An entry with brackets still open.
    partial: Option<String>,
    /// `kai` calls the running entry has made.
    calls: u32,
    /// Kai's program holds cc's session: the user's is set aside.
    model: Option<ModelRun>,
    /// Kai's last program that defined something, for `:keep`.
    kept: Option<program::Kept>,
    /// The running entry's [`session::Ran::included`].
    included: Option<[u8; 32]>,
    /// The names the running entry's text, files included, defines.
    names: Option<Vec<String>>,
    /// The running entry's [`session::Ran::rebinds`].
    rebinds: Vec<String>,
}

/// What the shell says on `:c`.
const ENTERED: &str = "C mode: each entry compiles and runs on Enter; :rhai goes back";

impl Shell {
    /// Whether the shell is at `c>`.
    pub fn at_c(&self) -> bool {
        self.c.on
    }

    /// Whether an entry waits on a question at the user's prompt.
    pub(crate) fn c_waiting(&self) -> bool {
        self.c.waiting.is_some()
    }

    /// The line at `c>`, or a `:c` line at `kai>`; `None` for every other line
    /// at `kai>`, and at either prompt for an open question's answer.
    pub(crate) fn c_line(&mut self, input: &str) -> Option<Reply> {
        if let Some(entry) = self.c.partial.take() {
            return Some(self.c_continue(entry, input));
        }
        let line = input.trim();
        if self.c.waiting.is_some() {
            if let Some(reply) = self.c_answer(line) {
                return Some(reply);
            }
            self.c_abandon("another line came first");
        }
        // The answer to a question the shell has open, from the question's
        // own prompt or the desktop's card, is no C: it goes to the question,
        // as at `kai>` (bug-hunt-5 H5-8).
        if self.answers_open_question(line) {
            return None;
        }
        // Not C at either prompt: `crate::ccbuild`.
        if let Some(name) = line.strip_prefix("cc build")
            && (name.is_empty() || name.starts_with(' '))
        {
            return Some(self.cc_build(line, name.trim()));
        }
        if let Some(name) = line.strip_prefix("cc trial")
            && (name.is_empty() || name.starts_with(' '))
        {
            return Some(self.cc_trial_line(name.trim()));
        }
        if !self.c.on {
            return match line.strip_prefix(":c") {
                Some("") => {
                    self.c.on = true;
                    self.host.model_warm(Lang::C);
                    Some(Reply::ok(ENTERED))
                }
                Some(rest) if rest.starts_with(' ') => Some(self.c_entry(rest.trim())),
                _ if line == ":rhai" => Some(Reply::ok("already at kai>")),
                _ => None,
            };
        }
        Some(match line {
            ":rhai" => {
                self.c.on = false;
                self.host.model_warm(Lang::Rhai);
                Reply::ok("back at kai>")
            }
            ":c" => Reply::ok("already in C mode"),
            "" => Reply::ok(""),
            "undo" => self.c_undo(),
            ":defs" => self.c_command(&Request::Defs),
            ":reset" => self.c_reset(),
            ":keep" => self.c_keep(),
            _ if line.starts_with(":save ") => self.c_save(line[6..].trim()),
            _ if line.starts_with(":load ") => self.c_load(line[6..].trim()),
            _ => match line.strip_prefix(":dis ") {
                Some(name) => self.c_command(&Request::Dis(name.trim())),
                None if line.starts_with(':') => Reply::err(
                    "at c> the commands are ? <request>, :keep, :dis f, :defs, :save name, :load name, :reset, undo and :rhai",
                ),
                None => match line.strip_prefix('?') {
                    Some(request) => self.c_program(request.trim()),
                    None => self.c_entry(input.trim_end()),
                },
            },
        })
    }

    /// Whether `line` is `answer <id> …` for a question the shell has open
    /// under `id`, which `eval_line`'s `answer` branch takes: the card's (a
    /// desktop line's, an app's network ask, Kai's install, an agent's or a
    /// retired agent's), the console's, or a tune trial's. Only those ids
    /// count, so any other line stays C; no C entry reads `answer 12 …`, and
    /// a line that continues an open entry never gets here.
    fn answers_open_question(&self, line: &str) -> bool {
        let Some(id) = line
            .strip_prefix("answer ")
            .and_then(|rest| rest.split(' ').next())
            .and_then(|id| id.parse::<u64>().ok())
        else {
            return false;
        };
        self.pending.as_ref().is_some_and(|p| p.id == id)
            || self.tuner.waiting(id)
            || self.retired_card == Some(id)
    }

    fn c_continue(&mut self, mut entry: String, input: &str) -> Reply {
        if input == CANCEL_ENTRY {
            return Reply::ok("");
        }
        entry.push('\n');
        entry.push_str(input.trim_end());
        self.c_entry(&entry)
    }

    /// Runs one entry, or keeps it for the next line while brackets are open.
    fn c_entry(&mut self, text: &str) -> Reply {
        if text.len() > promptcore::MAX_ENTRY {
            return Reply::err(format!(
                "dropped: an entry may be at most {} KiB",
                promptcore::MAX_ENTRY / 1024
            ));
        }
        if promptcore::open(text) {
            self.c.partial = Some(text.to_string());
            return Reply::more();
        }
        // `#include "…"` lines at its top: the shell reads them (`files.rs`).
        let expanded = match self.c_includes(text) {
            Ok(expanded) => expanded,
            Err(why) => return Reply::err(why),
        };
        if expanded.len() > promptcore::MAX_ENTRY {
            return Reply::err(format!(
                "dropped: with its #include files the entry is over {} KiB",
                promptcore::MAX_ENTRY / 1024
            ));
        }
        // The request, its consent and its log entry are what the person
        // typed: a call in an included file was not asked for by them, so it
        // counts as added and asks (ADR 0002). Only cc gets the files' text.
        let typed = text;
        self.c.included = files::included(typed, &expanded);
        self.c.names = Some(saved::defines(&expanded));
        self.c.rebinds.clear();
        let text = expanded.as_str();
        let mut restored = match self.c_ensure_open() {
            Ok(note) => note,
            Err(why) => return Reply::err(why),
        };
        self.c.seq += 1;
        self.c.calls = 0;
        let seq = self.c.seq;
        self.entry_begin(typed);
        let request = Request::Eval { seq, entry: text }.text();
        let mut reply = self.host.cc(request.as_bytes());
        // A cc the supervisor restarted between entries has no session: open
        // it again, replay, and send the entry once more. Nothing ran.
        if reply.as_deref().is_ok_and(no_session) {
            self.c.open = false;
            restored = match self.c_ensure_open() {
                Ok(note) => note,
                Err(why) => return self.c_failed("", &why),
            };
            reply = self.host.cc(request.as_bytes());
        }
        match reply {
            Ok(reply) => self.c_drive(seq, typed, reply, restored),
            Err(why) => {
                self.c.open = false;
                self.c_failed(&restored, &format!("cc did not answer: {why}"))
            }
        }
    }

    /// Follows cc's replies for entry `seq` until it ends or a call asks.
    fn c_drive(&mut self, seq: u64, text: &str, mut reply: Vec<u8>, mut shown: String) -> Reply {
        loop {
            let records = match parse_reply(&reply) {
                Ok(records) => records,
                Err(e) => return self.c_failed(&shown, &format!("cc's reply: {e}")),
            };
            let mut defined = false;
            let mut value = String::new();
            let mut next = None;
            self.c.rebinds.extend(session::rebound(&records));
            for record in &records {
                match *record {
                    Record::Out(bytes) => shown.push_str(&String::from_utf8_lossy(bytes)),
                    Record::Def { name, .. } => {
                        defined = true;
                        if let Some(run) = self.c.model.as_mut() {
                            run.names.push(name.to_string());
                        }
                    }
                    // A function's `def` may have been left out for room; its
                    // `retyped` still says the entry defined something.
                    Record::Retyped(name) => {
                        defined = true;
                        shown.push_str(&format!(
                            "{name} changed type; code that already called it keeps the old one\n"
                        ));
                    }
                    Record::Value { ty, text } => {
                        let text = String::from_utf8_lossy(text);
                        value = match ty {
                            promptcore::wire::ValueType::Str => format!("= \"{text}\""),
                            _ => format!("= {text}"),
                        };
                    }
                    Record::Need { id, call } => next = Some((id, call.to_vec())),
                    Record::Done { .. } => {
                        let logged = self.entry_end(true);
                        let unknown = self.take_commit_unknown();
                        // Kai's program is in no session of the user's: `undo`
                        // reverts its log entry only, and `:keep` its definitions.
                        let model = self.c.model.is_some();
                        let defined = (defined && !model).then(|| text.to_string());
                        let included = self.c.included.take();
                        self.c.ran.push(Ran {
                            seq,
                            defined,
                            logged,
                            cc: !model,
                            included,
                            names: self.c.names.take().unwrap_or_default(),
                            rebinds: core::mem::take(&mut self.c.rebinds),
                        });
                        self.c_model_end(true);
                        if !value.is_empty() && !shown.is_empty() && !shown.ends_with('\n') {
                            shown.push('\n');
                        }
                        shown.push_str(&value);
                        // The entry is not told "done" on a guess.
                        if let (Some(why), Some(id)) = (unknown, logged) {
                            let text = shown.trim_end_matches('\n');
                            return Reply::err(format!(
                                "{text}\n#{id} may not have landed: fs gave no answer to the Commit ({why})"
                            ));
                        }
                        return Reply::ok(shown.trim_end_matches('\n'));
                    }
                    Record::Err { text: why, .. } => {
                        return self.c_failed(&shown, &String::from_utf8_lossy(why));
                    }
                    Record::Trap { reason, function } => {
                        let at = function.map(|f| format!(" in {f}")).unwrap_or_default();
                        return self.c_failed(&shown, &format!("stopped: {reason}{at}"));
                    }
                    Record::Undone(_) | Record::Text(_) | Record::Ok => {}
                }
            }
            let Some((need, call)) = next else {
                return self.c_failed(&shown, "cc's reply did not end the entry");
            };
            let resume = match self.c_call(seq, text, need, &call, &shown) {
                Ok(resume) => resume,
                Err(stop) => return stop,
            };
            reply = match self.host.cc(resume.as_bytes()) {
                Ok(reply) => reply,
                Err(why) => {
                    self.c.open = false;
                    return self.c_failed(&shown, &format!("cc stopped: {why}"));
                }
            };
        }
    }

    /// One `kai` call through the one door: the `resume` to send, or the reply
    /// that stops here: the question of a call that asks (the entry waits), or
    /// why the entry ended.
    fn c_call(
        &mut self,
        seq: u64,
        text: &str,
        need: u64,
        call: &[u8],
        shown: &str,
    ) -> Result<String, Reply> {
        self.c.calls += 1;
        if self.c.calls > MAX_CALLS {
            let why = format!("stopped: more than {MAX_CALLS} kai calls in one entry");
            return Err(self.c_failed(shown, &why));
        }
        if self.host.interrupted() {
            return Err(self.c_failed(shown, "stopped: interrupted"));
        }
        let call = core::str::from_utf8(call)
            .ok()
            .and_then(|json| llmproto::act::parse(json).ok());
        let Some(call) = call else {
            return Ok(resume(need, Err(String::from("cc sent a malformed call"))));
        };
        if !kai_row(&call.name) {
            let why = format!("refused: {} is not a kai call", call.name);
            return Ok(resume(need, Err(why)));
        }
        let outcome = self.entry_call(&call);
        match (outcome.value, outcome.reply.confirm) {
            (Some(value), _) => Ok(resume(need, value)),
            (None, Some(ask)) => {
                self.c.waiting = Some(Waiting {
                    seq,
                    text: text.to_string(),
                    need,
                    ask,
                    row: call.name,
                    shown: shown.to_string(),
                });
                Err(outcome.reply)
            }
            (None, None) => Ok(resume(need, Err(outcome.reply.text))),
        }
    }

    /// The answer to the call that asked, if `line` is `answer <its id> …`:
    /// the entry goes on with its value. `show` and `why` keep it waiting.
    fn c_answer(&mut self, line: &str) -> Option<Reply> {
        let ask = self.c.waiting.as_ref()?.ask;
        let rest = line.strip_prefix("answer ")?;
        let id = rest.split(' ').next()?.parse::<u64>().ok()?;
        if id != ask {
            return None;
        }
        let answered = self.answer(rest);
        if answered.confirm.is_some() {
            return Some(answered);
        }
        let waiting = self.c.waiting.take()?;
        let value = self
            .take_value(waiting.ask)
            .unwrap_or_else(|| Err(String::from("refused: not answered")));
        // Content an asked call read labels the rest of the entry too.
        if value.is_ok()
            && let Some(source) = content_source(&waiting.row)
            && let Some(entry) = self.c_entry.as_mut()
        {
            entry.seen.get_or_insert(source);
        }
        let mut shown = waiting.shown;
        if !answered.text.is_empty() {
            shown.push_str(&answered.text);
            shown.push('\n');
        }
        let request = resume(waiting.need, value);
        Some(match self.host.cc(request.as_bytes()) {
            Ok(reply) => self.c_drive(waiting.seq, &waiting.text, reply, shown),
            Err(why) => {
                self.c.open = false;
                self.c_failed(&shown, &format!("cc stopped: {why}"))
            }
        })
    }

    /// Drops an entry that waits on an answer: cc drops its run on our next
    /// request, its question is discarded, and its changes so far are put
    /// back.
    fn c_abandon(&mut self, why: &str) {
        if let Some(waiting) = self.c.waiting.take() {
            self.value_rets.retain(|(id, _)| *id != waiting.ask);
        }
        self.c_model_end(false);
        if let Some(pending) = self.pending.take() {
            let outcome = format!("discarded: {why}");
            self.record(
                pending.id,
                &pending.request,
                &pending.checked.script,
                &outcome,
            );
        }
        self.entry_end(false);
    }

    fn c_failed(&mut self, shown: &str, why: &str) -> Reply {
        if let Some(waiting) = self.c.waiting.take() {
            self.value_rets.retain(|(id, _)| *id != waiting.ask);
        }
        self.entry_end(false);
        self.c_model_end(false);
        let mut text = String::from(shown);
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(why.trim_end());
        Reply::err(text)
    }
}

/// Whether `name` is a row the one door runs as a call: what a `kai` import
/// may be (ccserve's `Rows::os`).
fn kai_row(name: &str) -> bool {
    [
        &agentabi::BOUND[..],
        &agentabi::FS_ROWS,
        &agentabi::PKG_ROWS,
    ]
    .iter()
    .any(|rows| rows.iter().any(|row| row.name == name))
}

/// The source of the content row `name` returns, if it returns content.
fn content_source(name: &str) -> Option<&'static str> {
    let row = agentabi::find(&agentabi::ROWS, name)?;
    match (row.returns, row.ret) {
        (Returns::Content(source), _) => Some(source),
        (_, RetType::Data) => Some("data"),
        _ => None,
    }
}
