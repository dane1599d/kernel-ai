//! `goal_answer(id, text)` (G3): the person's answer to the question a goal waits
//! on (`goals` says what it asks with `agent-step asking <goal> <question>`).
//!
//! - **The person's typed line** `goal_answer <id> <text>` runs without a card:
//!   the words are the person's own, typed to this shell (`Shell::eval_line`),
//!   which no agent and no read content can reach.
//! - **Kai's call** of the row always asks, on a card with the goal, its
//!   question and the exact words of the answer (cut never, cleaned never: words
//!   that do not fit, or that the card cannot show, are not asked), so nothing
//!   read, and not Kai, can answer for the person.
//! - **Either way** the answer is queued for `goals` (`goal-answer`), which gives
//!   it to the goal's planner and goes on. The entry's undo pauses the goal: an
//!   answer the planner was given cannot be taken back.

use crate::actions::{How, Pending};
use crate::actlog::Change;
use crate::goalrows::{Waiting, value};
use crate::memask::shown;
use crate::undo::Inverse;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::{String, ToString};
use kaimem::remember::MAX_QUESTION;
use termcore::once::{CallArg, call_text};

/// What the card keeps of the goal's name and of its question: the room left
/// of its 120 characters is the answer's, so these are cut short; `show` has
/// them whole.
const NAME_CUT: usize = 20;
const QUESTION_CUT: usize = 20;

impl Shell {
    /// The person's typed `goal_answer <id> <text>`: `rest` is what follows the
    /// row's name.
    pub(crate) fn goal_answer_typed(&mut self, rest: &str) -> Reply {
        if let Some(why) = self.unplanned("goal_answer", "") {
            return Reply::err(why);
        }
        let (goal, text) = rest.trim().split_once(' ').unwrap_or((rest.trim(), ""));
        let Ok(goal) = goal.parse::<u64>() else {
            return Reply::err("usage: goal_answer <goal> <your answer>");
        };
        let id = self.next_id;
        self.next_id += 1;
        let (text, _) = match self.answer_checked(goal, text) {
            Ok(checked) => checked,
            Err(why) => return Reply::err(why),
        };
        let request = format!("goal_answer {goal}");
        self.goal_answer_run(id, &request, goal, &text, "typed")
    }

    /// Kai's `goal_answer`: checked, then the one ask.
    pub(crate) fn goal_answer(
        &mut self,
        id: u64,
        request: &str,
        goal: u64,
        values: &[(&'static str, String)],
    ) -> Reply {
        let (text, (name, question)) =
            match self.answer_checked(goal, value(values, "text").unwrap_or_default()) {
                Ok(checked) => checked,
                Err(why) => return Reply::err(format!("not answered: {why}")),
            };
        // The card's call holds the exact words, so its Allow is for them only.
        let call = call_text(
            "goal_answer",
            &[CallArg::Int(goal as i64), CallArg::Text(&text)],
        )
        .unwrap_or_default();
        let asked = match card_question(goal, (&name, &question), &text, &call) {
            Ok(asked) => asked,
            Err(Cannot::Show) => {
                return Reply::err(format!(
                    "not answered: the card cannot show quote marks or backslashes; \
                     type goal_answer {goal} and your words yourself"
                ));
            }
            Err(Cannot::Fit(most)) => {
                return Reply::err(format!(
                    "not answered: those words are too long for the card (at most {most} \
                     characters here); type goal_answer {goal} and your words yourself"
                ));
            }
        };
        let note = format!("goal {goal}, \"{name}\", asked \"{question}\"; you answer \"{text}\"");
        let waiting = Waiting::Answer {
            goal,
            question,
            text,
        };
        self.goal_ask(id, request, &call, note, waiting, asked)
    }

    /// The person's yes: the answer queued, if the goal still waits on the very
    /// question the card showed (a newer question is not what they agreed to).
    pub(crate) fn goal_answer_yes(
        &mut self,
        pending: &Pending,
        (goal, question): (u64, &str),
        text: &str,
        how: How,
    ) -> Reply {
        match self.answer_checked(goal, text) {
            Ok((_, (_, asking))) if asking == question => {}
            Ok(_) => {
                return Reply::err(format!(
                    "goal {goal} now asks something else; nothing was answered"
                ));
            }
            Err(why) => return Reply::err(format!("not answered: {why}")),
        }
        let consent = how.consent.clone();
        self.goal_answer_run(pending.id, &pending.request, goal, text, &consent)
    }

    /// Goal `goal` waits on a question, and `text` has words that reach the
    /// planner as typed (one printable line of at most
    /// [`goalcore::MAX_ANSWER`]; words changed or cut are refused, not
    /// passed on changed): the answer, and the goal's name and question.
    fn answer_checked(
        &mut self,
        goal: u64,
        text: &str,
    ) -> Result<(String, (String, String)), String> {
        let words = goalcore::answer_words(text)
            .ok_or_else(|| String::from("usage: goal_answer <goal> <your answer>"))?;
        if words != text.trim() {
            return Err(format!(
                "your words would change on the way (plain printable characters only, at most {} of them); nothing was answered",
                goalcore::MAX_ANSWER
            ));
        }
        let kept = self.goal_book.goal(goal)?;
        match (&kept.asking, kept.state) {
            (Some(question), "running") => Ok((words, (kept.text.clone(), question.clone()))),
            (Some(_), state) => Err(format!("goal {goal} is {state}; resume it first")),
            (None, state) if !matches!(state, "running" | "paused") => {
                Err(format!("goal {goal} is {state}"))
            }
            (None, _) => Err(format!("goal {goal} is not waiting for an answer")),
        }
    }

    /// The answer queued for `goals` and logged, its undo a pause.
    fn goal_answer_run(
        &mut self,
        id: u64,
        request: &str,
        goal: u64,
        text: &str,
        consent: &str,
    ) -> Reply {
        let command = goalcore::queue::answer(goal, text);
        if let Err(why) = self.goal_book.queue(goal, command) {
            return Reply::err(why);
        }
        if let Ok(kept) = self.goal_book.goal(goal) {
            kept.asking = None;
        }
        let call = call_text(
            "goal_answer",
            &[CallArg::Int(goal as i64), CallArg::Text(text)],
        )
        .unwrap_or_else(|| format!("goal_answer({goal})"));
        let how = How {
            form: crate::actlog::Form::Call,
            tier: agentabi::Tier::Run,
            consent: consent.to_string(),
        };
        let change = Change {
            action: String::from("goal_answer"),
            owner: String::from("goals"),
            res: format!("goal {goal}"),
            before: String::from("waiting for your answer"),
            after: String::from("answered"),
            inverse: Some(Inverse::Goal {
                id: goal,
                paused: true,
            }),
        };
        self.goal_logged(id, request, &call, how, change);
        Reply::ok(format!("Done: goal {goal} has your answer. undo pauses it"))
    }

    /// `agent-step asking <goal> <question>`: what `goals` waits on the person for,
    /// or `-` for nothing.
    pub(crate) fn goal_asking(&mut self, rest: &str) -> Reply {
        let (goal, question) = rest.split_once(' ').unwrap_or((rest, ""));
        let Ok(goal) = goal.trim().parse::<u64>() else {
            return Reply::err("usage: agent-step asking <goal> <question>|-");
        };
        let question = crate::goalqueue::one_line(question);
        let Ok(kept) = self.goal_book.goal(goal) else {
            return Reply::err(format!("no goal {goal}"));
        };
        kept.asking = match question.as_str() {
            "" | "-" => None,
            question => Some(question.to_string()),
        };
        Reply::ok("noted")
    }
}

/// Why a card cannot hold an answer.
enum Cannot {
    /// The card shows no quote mark or backslash as typed.
    Show,
    /// Too long with the call: at most this many characters of answer fit.
    Fit(usize),
}

/// The card's question: the goal's name and what it asked, each cut short, and
/// the call holding the exact words of the answer.
fn card_question(goal: u64, asked: (&str, &str), text: &str, call: &str) -> Result<String, Cannot> {
    let (name, question) = asked;
    if shown(text) != text || call.is_empty() {
        return Err(Cannot::Show);
    }
    let (name, question) = (
        cut(&shown(name), NAME_CUT),
        cut(&shown(question), QUESTION_CUT),
    );
    let made = format!("Goal {goal} \"{name}\" asks \"{question}\": {call}? y/n");
    match made.len() > MAX_QUESTION {
        false => Ok(made),
        true => Err(Cannot::Fit(
            text.len().saturating_sub(made.len() - MAX_QUESTION),
        )),
    }
}

/// `words` cut with `...` to at most `room` bytes.
fn cut(words: &str, room: usize) -> String {
    if words.len() <= room {
        return String::from(words);
    }
    let keep = room.saturating_sub("...".len());
    format!("{}...", &words[..keep])
}
