//! Cancel and undo (G2; plan §7, ADR 0013 section 5): undoing a cancelled goal's
//! steps is a separate, explicit choice, never the default. The card's menu is
//! Allow or Deny (ADR 0005), so the choice is a second card, asked only after the
//! cancel's own yes and only when the goal has steps still live: "Goal 3
//! cancelled. Undo its 4 steps, newest first, with goal_undo_steps(3)?".
//!
//! - `goal_undo_steps(N)` is that card's call text alone, for its ONCE digest:
//!   it is no row of the registry, so no model or agent ever calls it.
//! - **The steps** are the log entries the goal's own steps made, as the shell
//!   saw them come in (`GoalBook::stepped`), not every entry of `goals`'s: two
//!   goals' steps may interleave.
//! - **Allow** undoes them newest first, each under `undo <id>`'s checks (a later
//!   entry on what it changed refuses it), and stops at the first that is not
//!   undone, or that asks (what it puts back changed since), saying how many
//!   were. Deny leaves them all.

use crate::goalrows::{Asked, Waiting};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use termcore::once::{CallArg, call_text};

/// The second card's call text: no row's name.
pub const UNDO_STEPS: &str = "goal_undo_steps";

impl Shell {
    /// After the cancel of goal `goal`, which said `cancelled`: the second
    /// card, if its steps made entries still live. `None` asks nothing.
    pub(crate) fn offer_undo_steps(
        &mut self,
        request: &str,
        goal: u64,
        cancelled: &str,
    ) -> Option<Reply> {
        let entries = self.live_steps(goal);
        if entries.is_empty() {
            return None;
        }
        let call = call_text(UNDO_STEPS, &[CallArg::Int(goal as i64)])?;
        let n = entries.len();
        let steps = match n {
            1 => String::from("its 1 step"),
            n => format!("its {n} steps"),
        };
        let question = format!("{cancelled}. Undo {steps}, newest first, with {call}?");
        let listed: Vec<String> = entries.iter().map(|e| format!("#{e}")).collect();
        let note = format!(
            "undoes goal {goal}'s steps {}, newest first; it stops at the first that cannot be undone",
            listed.join(", ")
        );
        let id = self.take_id();
        let asked = Asked {
            call: &call,
            note,
            question,
            why: "undoing a goal's steps is its own choice",
        };
        let waiting = Waiting::UndoSteps { goal, entries };
        let reply = self.card_ask(id, request, asked, |pending| pending.goal = Some(waiting));
        // A question too long for its card asks nothing: the cancel stands.
        reply.ok.then_some(reply)
    }

    /// The log entries goal `goal`'s steps made that are still live, newest first.
    fn live_steps(&mut self, goal: u64) -> Vec<u64> {
        let steps = match self.goal_book.goal(goal) {
            Ok(kept) => kept.steps.clone(),
            Err(_) => return Vec::new(),
        };
        steps
            .into_iter()
            .rev()
            .filter(|id| self.log.get(*id).is_some_and(|e| e.undoable_by_id()))
            .collect()
    }

    /// The second card's yes: each entry undone, newest first, until one is not.
    pub(crate) fn goal_steps_undone(&mut self, goal: u64, entries: &[u64]) -> Reply {
        let mut undone = 0;
        for &entry in entries {
            self.undo_asking = None;
            let reply = self.undo_entry(entry);
            // An undo that asks (what it puts back changed since) stops here:
            // its question is the person's, and only what was undone counts.
            if self.undo_asking.is_some() {
                return Reply::ok(format!(
                    "Undid {undone} of goal {goal}'s {} steps; #{entry} asks: {}",
                    entries.len(),
                    reply.text
                ));
            }
            if !reply.ok || reply.confirm.is_some() {
                return Reply::err(format!(
                    "Undid {undone} of goal {goal}'s {} steps; #{entry}: {}",
                    entries.len(),
                    reply.text
                ));
            }
            undone += 1;
        }
        Reply::ok(format!("Undid goal {goal}'s {undone} steps, newest first"))
    }
}
