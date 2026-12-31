//! A line typed in an app's window: the Terminal's `shell_line` effect (P4 task
//! 4). It runs as a terminal line does, with differences that follow from who
//! asks:
//!
//! - **It has a terminal of its own.** The open entry (`..> `), the clarifying
//!   question and the proposal are the app's, kept between lines, and the
//!   console's are set aside while it runs, as the AI panel's are. A line typed
//!   here neither answers nor continues the console's.
//! - **It does not answer.** A call the model proposed waits for the
//!   desktop's trusted card, as the panel's does (`deskask`): the person
//!   answers Run or Don't there, never in the window. The line's answer is
//!   the card's menu, which the Terminal shows as its question; it then asks
//!   what came of it with `shell_card`, whose result is the card's answer.
//!   The window may only decline its question while it waits. What the card
//!   cannot show (a Rhai script, an `undo` that needs confirming) is refused
//!   with a reason and dropped: an app cannot ask on its own behalf, and only
//!   the console and the desktop's card answer (ADR 0005 section 7). What
//!   runs at once, local and undoable, is logged and undone like any line.
//! - **Only the Terminal may send one**, and only for a person's key or click.
//!   `shell_line` is not a registry row, so no tier decides it, and no package
//!   may declare it: the grant is the process the image's plan line names
//!   [`TERMINAL_APP`], a name no package can take (a package name is at most 12
//!   bytes). A line queued by an action call, a reply or `init` is refused
//!   ([`Shell::run_effects_from`]), so the AI cannot type for the founder.
//!
//! The answer is the shell's wire reply (`ok ...`, `err ...` or `more`) as one
//! line, with `\` and newlines escaped (`\\`, `\n`), because an effect's result
//! is one line of at most 200 bytes (`deskcore::effects::MAX_TEXT`); a longer answer is cut
//! at a character with a `…`.

use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use appabi::{Ty, Val, wave};

/// The effect's name.
pub(crate) const SHELL_LINE: &str = "shell_line";
/// The app that may run shell lines: the Terminal's component.
pub const TERMINAL_APP: &str = "terminal-window";
/// Why a `shell_line` that did not come from a person's input is refused.
pub(crate) const NOT_BY_A_PERSON: &str = "shell_line runs only for a key or click in the window";
/// Why a line is refused while the console's C entry waits on its question.
const C_WAITS: &str =
    "a C entry waits for an answer: answer it in the console first (Ctrl+Alt+F12)";
/// Why `:c` and `:rhai` are refused: C goes in the console.
const C_LINE: &str = "C goes in the console: press Ctrl+Alt+F12";
/// What an app that asked gets back, in place of the question.
const ASKS: &str = "it asks first: ask in the console (Ctrl+Alt+F12), which shows the script";
/// Most bytes of an answer sent back, so that with its `…` it fits the most
/// the transport carries of a person's result (`deskcore::effects::MAX_LINE_TEXT`,
/// which `user`'s `shell` checks at compile time).
pub const MAX_ANSWER: usize = 2038;

/// The one text `field` of `effect`'s arguments: `shell_line({line: "..."})`.
pub(crate) fn only_text(effect: &str, field: &str, args: &str) -> Result<String, String> {
    let ty = Ty::Record(vec![(String::from(field), Ty::String)]);
    match wave::parse(args, &ty) {
        Ok(Val::Record(fields)) => match fields.as_slice() {
            [Val::String(text)] => Ok(text.clone()),
            _ => Err(format!("{effect} takes {{{field}}}")),
        },
        Ok(_) => Err(format!("{effect} takes {{{field}}}")),
        Err(why) => Err(format!("{effect}'s arguments: {why}")),
    }
}

/// `wire` as one line: `\` and newlines escaped, cut to [`MAX_ANSWER`] bytes at
/// a character (and never inside an escape) with a `…`.
pub(crate) fn one_line(wire: &str) -> String {
    let mut out = String::new();
    let mut cut = false;
    for ch in wire.chars() {
        let piece: &str = match ch {
            '\\' => "\\\\",
            '\n' => "\\n",
            '\t' => "\\t",
            _ => "",
        };
        let width = if piece.is_empty() { ch.len_utf8() } else { 2 };
        if out.len() + width > MAX_ANSWER {
            cut = true;
            break;
        }
        match piece.is_empty() {
            true => out.push(ch),
            false => out.push_str(piece),
        }
    }
    if cut {
        out.push('…');
    }
    out
}

impl Shell {
    /// `shell_line` for `app`: its line, run in its terminal. The answer, or why
    /// the line was not taken.
    pub(crate) fn run_shell_line(&mut self, app: &str, args: &str) -> Result<String, String> {
        if app != TERMINAL_APP {
            return Err(format!("{app} may not run shell lines"));
        }
        let line = only_text(SHELL_LINE, "line", args)?;
        self.host.audit(&format!("{app} ran the line {line:?}"));
        Ok(one_line(&self.eval_app(app, &line).to_wire()))
    }

    /// Runs `line` in `app`'s terminal state, the console's set aside.
    fn eval_app(&mut self, app: &str, line: &str) -> Reply {
        let line = line.trim();
        // The one answer a window may give: Don't, to its own question that
        // still waits for the card.
        if let Some(reply) = self.declined_in_window(app, line) {
            return reply;
        }
        if line.starts_with("answer ") {
            return Reply::err("answers go on the question's own prompt");
        }
        if crate::refused::is_remove_line(line) {
            return Reply::err(crate::refused::REMOVE_AT_TERMINAL);
        }
        // While the console's C entry waits on its question, the shell is
        // still the entry's: a line run between would be decided as one of
        // its calls, and its `undo` could put back the entry's calls so far.
        if self.c_waiting() {
            return Reply::err(C_WAITS);
        }
        // C is the console's: an app line is always Rhai, and does not switch.
        if line == ":c" || line.starts_with(":c ") || line == ":rhai" {
            return Reply::err(C_LINE);
        }
        let console = crate::panel::Terminal {
            partial: self.partial.take(),
            clarifying: self.clarifying.take(),
            pending: self.pending.take(),
            undo_asking: self.undo_asking.take(),
            refused_asking: self.refused_asking.take(),
            c: core::mem::take(&mut self.c),
        };
        // The console's tune proposal is its own: a line here neither answers
        // it nor lapses it, and one it leaves is dropped below.
        let console_tune = self.tuner.set_aside();
        let mine = self.fronts.remove(app).unwrap_or_default();
        self.partial = mine.partial;
        self.clarifying = mine.clarifying;
        self.pending = mine.pending;
        self.undo_asking = mine.undo_asking;
        self.refused_asking = None;
        self.c = mine.c;
        self.asked_model = false;
        self.worded = false;
        self.done_line = None;
        let mut reply = self.eval(line);
        // A question the trusted card can show waits for it (`deskask`): the
        // window is told the card's menu, to show while it waits.
        let mut on_card = false;
        if reply.confirm.is_some() && self.pending.is_some() {
            let asker = crate::deskask::Asker::App(String::from(app));
            reply = match self.wait_for_card(&reply, asker) {
                Ok(menu) => {
                    on_card = true;
                    menu
                }
                Err(why) => Reply::err(why),
            };
        }
        let asks = reply.confirm.is_some() && !on_card;
        if asks || self.pending.is_some() || self.undo_asking.is_some() {
            if let Some(left) = self.pending.take() {
                let outcome = "discarded: the terminal app cannot ask yet";
                self.record(left.id, &left.request, &left.checked.script, outcome);
                self.save_log();
            }
            self.undo_asking = None;
            reply = Reply::err(ASKS);
        }
        self.tuner.discard();
        self.tuner.restore(console_tune);
        let kept = crate::panel::Terminal {
            partial: self.partial.take(),
            clarifying: self.clarifying.take(),
            pending: None,
            undo_asking: None,
            refused_asking: None,
            c: core::mem::take(&mut self.c),
        };
        self.fronts.insert(String::from(app), kept);
        self.partial = console.partial;
        self.clarifying = console.clarifying;
        self.pending = console.pending;
        self.undo_asking = console.undo_asking;
        self.refused_asking = console.refused_asking;
        self.c = console.c;
        reply
    }
}
