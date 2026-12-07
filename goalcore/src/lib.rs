//! Proactive goals (ADR 0013 section 5): a goal is a standing request with a
//! deadline, a budget and check-ins, run by the `goals` agent as steps through the
//! one door, under its own name, while the person may be away.
//!
//! This crate is the part with no OS in it: the goal record, the step state
//! machine, the check-in rules and the step log. The runner drives it with a clock
//! it passes in (`now`, in milliseconds), so every rule here is tested with a fake
//! one. What it decides, and the runner does:
//!
//! - **Approval.** [`Spec::approval`] is what `goal_set` asks with: the scope (the
//!   rows and folders the goal may use), the budget (steps, tokens, wall time) and
//!   the check-in times. Only an approved goal runs ([`Goals::approve`]), and only
//!   inside what was approved.
//! - **Steps.** One at a time per goal. [`Goal::propose`] says whether a step runs,
//!   asks, or is held back by the budget or the deadline. A step names every path
//!   it acts on (`fs_move` has two) and all of them must lie in the scope. Its
//!   tier is the one door's, never the model's: a [`Step`] carries none, and
//!   [`Goal::propose`] asks the runner's [`Door`] with the whole step, including
//!   the runner's own record of the call (`Step::call`, which goalcore never looks
//!   inside), so the door can apply ADR 0002 D6 from the argument labels (a step
//!   that writes text read from a note, or sends to an address a page gave, asks)
//!   as well as the row's own tier (`agentabi::derive`, or `consent::decide` on
//!   the goal's approved line). A step steered toward a row with no undo, or by
//!   content, cannot arrive marked as one that runs. **The runner must put every
//!   path argument of the call in `Step::targets`**: goalcore checks the paths it
//!   is given and cannot see one that is missing. A run-tier step inside the scope
//!   runs even while the person is away (question 7's default, a flag per goal
//!   turns it off). A step that asks, or needs more scope than was approved,
//!   pauses the goal ([`State::Waiting`]) until the person answers:
//!   [`Goal::approve`] runs that one step, with the scope unchanged, and
//!   [`Goal::deny`] drops it. **Only the trusted path's answer, its ONCE checked,
//!   may call either.** Nothing outside the scope runs without a yes.
//! - **Questions and "done".** The planner's `clarify` is [`Goal::clarify`]: the
//!   goal waits with the question (an [`AskKind::Question`], no step to approve)
//!   until [`Goal::answered`]. The planner's `say` is [`Goal::complete`] only when
//!   it says the goal is finished; [`State::Done`] is that claim, and whether the
//!   goal is met is for the runner to check and record ([`Goal::record_met`]).
//!   [`Goal::asked`] counts every time the goal waited for the person.
//! - **Budget.** At the budget the goal pauses and asks for more
//!   ([`Goals::raise`]); at the deadline it pauses and asks for a later one
//!   ([`Goals::extend`]).
//! - **Check-ins.** At the times set, at 75% of the time to the deadline if the
//!   goal is behind, and as soon as it cannot finish ([`Goal::due_checkin`]): one
//!   line each, saying what is done, what is next and what it waits on.
//! - **Log.** Every step proposed has a record ([`StepLog`]), with the `actlog`
//!   entry it made, so `undo goals` and a goal's cancel know what to undo
//!   ([`Goal::undo_entries`]).
//! - **Storm rules.** At most [`MAX_ACTIVE`] goals active at once, at most
//!   [`MAX_GOALS`] kept, one step at a time per goal.
//!
//! The text form, `kai-goals 1` ([`Goals::to_text`], [`Goals::parse`]), is read as
//! hostile, as a file that comes back from disk: anything out of shape refuses the
//! whole file with its line, and what reads writes back byte for byte.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod checkin;
mod flight;
mod goal;
mod goals;
pub mod planner;
pub mod queue;
pub mod reply;
pub mod report;
mod run;
pub mod runner;
mod text;
mod valid;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_answer;
#[cfg(test)]
mod tests_give;
#[cfg(test)]
mod tests_state;

pub use checkin::{CheckIn, CheckKind};
pub use flight::{ENDED_IN_FLIGHT, FINISHED_AFTER_END, LAPSED, LAPSED_NEXT};
pub use goal::{
    Answer, Ask, AskKind, Budget, Door, Goal, Pause, Posted, Presence, Proposal, Resource, Scope,
    Spec, State, Step, StepLog, StepStatus, Tier,
};
pub use goals::{AgentState, Goals};
pub use run::{REPEATED, Refusal, StepDone, Verdict};
pub use text::MAGIC;

/// Longest text of a goal, a note or a step's note.
pub const MAX_TEXT: usize = 200;
/// Most rows a scope names, and most folders.
pub const MAX_ROWS: usize = 16;
pub const MAX_FOLDERS: usize = 8;
/// Most paths one step names (`fs_move` has two).
pub const MAX_TARGETS: usize = 4;
/// Longest row name.
pub const ROW_CHARS: usize = 48;
/// Most check-in times a goal sets.
pub const MAX_CHECKINS: usize = 8;
/// Most steps a goal's budget may allow.
pub const MAX_STEPS: u32 = 500;
/// Most tokens a goal's budget may allow.
pub const MAX_TOKENS: u64 = 10_000_000;
/// Most tokens `goal_set` gives a goal (`agentabi::MAX_TOKENS`), and the most
/// a give ([`Goals::give`]) raises its tokens to.
pub const MAX_GOAL_TOKENS: u64 = 200_000;
/// Longest a goal may take: 30 days.
pub const MAX_WALL_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// The time every goal time is counted in, in ms, from the boot clock's `ns`
/// (`sys::time_ns`, the shell's `now_ns`): the shell stamps a goal's made,
/// started and deadline times with it, and the goals agent runs the goal
/// against it. Goals live in RAM only, so the boot's time is enough, and one
/// base for both sides is what keeps a goal's wall budget and deadline in step
/// (H2-7: the agent counted in wall-clock ms, so every goal set by the shell
/// was over its budget at its first turn).
pub fn now_ms(boot_ns: u64) -> u64 {
    boot_ns / 1_000_000
}

/// Most characters of a person's answer to a goal's question
/// (`agentabi::MAX_ANSWER`).
pub const MAX_ANSWER: usize = 160;

/// A person's answer as the goal keeps it: one printable line of at most
/// [`MAX_ANSWER`] characters (anything else a `?`), or `None` if it has no words.
pub fn answer_words(text: &str) -> Option<alloc::string::String> {
    match text.trim().is_empty() {
        true => None,
        false => Some(valid::clean(text).chars().take(MAX_ANSWER).collect()),
    }
}

/// Most steps one goal's log holds; a goal that reaches it takes no more.
/// It holds a goal of [`MAX_STEPS`] steps with room for 64 more held, said no
/// to or asked.
pub const MAX_LOG: usize = MAX_STEPS as usize + 64;
/// Most step lines all goals' logs hold at once: at it no goal is planned until
/// one finishes, so the goals agent's heap stays bounded (about 1.3 KiB a line
/// at the longest, 150 bytes for a plain step). A finished goal sheds its log
/// ([`Goals::shed_finished`]).
pub const MAX_LOG_ALL: usize = 2048;
/// Goals kept, finished ones included: forget one to make room.
pub const MAX_GOALS: usize = 16;
/// Goals active (approved and neither paused nor finished) at once: the storm
/// rule (est., ADR 0013 section 5).
pub const MAX_ACTIVE: usize = 4;
