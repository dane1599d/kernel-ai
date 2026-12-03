//! Resuming a goal its budget or its deadline stopped (G2; plan §7: "Resuming a
//! goal stopped by its budget or its deadline asks, with the reason").
//!
//! - **What stopped it** comes from `goals` as `agent-step goal=<id> stopped
//!   <word>...`, in `goalcore::queue`'s closed set of words, parsed strictly:
//!   anything else is refused and changes nothing. No word of it is free text.
//! - **A budget stop** (steps, tokens or time): `goal_resume` asks on the card
//!   with the reason and the fix, "Goal 3 used up its steps. Add 10 steps (20 in
//!   all) with goal_extend(3)?". Each amount is the goal's own first budget for
//!   what ran out, from the `goal_set` the person approved, never the model's
//!   arguments. The Allow runs `goal_extend`'s own yes: the same row, entry and
//!   undo, so a resume is no second way to extend. It gives only while the goal
//!   is still stopped for what the card said (compare-and-set).
//! - **A deadline stop** has no amount to copy: the resume asks nothing and says
//!   so, pointing to `goal_extend(id, by=…)`.

use crate::goalrows::Waiting;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use goalcore::{Budget, Pause, Resource};
use termcore::once::{CallArg, call_text};

impl Shell {
    /// `agent-step goal=<id> stopped <words>`, from `goals` only: what stopped
    /// goal `goal`, kept for its resume.
    pub(crate) fn goal_stopped(
        &mut self,
        caller: &agentid::Caller,
        goal: u64,
        words: &str,
    ) -> Reply {
        if caller.name().as_str() != "goals" {
            return Reply::err(crate::goalrows::GOALS_ONLY);
        }
        let Some(stops) = goalcore::queue::parse_stopped(words) else {
            return Reply::err("usage: agent-step goal=<id> stopped <stop word>...");
        };
        match self.goal_book.goal(goal) {
            Ok(kept) if matches!(kept.state, "running" | "paused") => {
                kept.stop = stops;
                Reply::ok(format!("noted goal {goal} stopped"))
            }
            Ok(kept) => Reply::err(format!("goal {goal} is {}", kept.state)),
            Err(why) => Reply::err(why),
        }
    }

    /// `goal_resume` of goal `goal`, which `goals` said stopped: the card with
    /// the reason and the fix, or, for a deadline, why it asks nothing.
    pub(crate) fn goal_resume_stopped(&mut self, id: u64, request: &str, goal: u64) -> Reply {
        let (stop, first, budget, text) = match self.goal_book.goal(goal) {
            Ok(kept) => (
                kept.stop.clone(),
                kept.first,
                kept.budget,
                kept.text.clone(),
            ),
            Err(why) => return Reply::err(why),
        };
        let reasons = reasons(&stop);
        if stop.contains(&Pause::Deadline) {
            return Reply::err(format!(
                "Goal {goal} is stopped: {reasons}. Resuming needs a later deadline: goal_extend({goal}, by=…)"
            ));
        }
        // The first budget again, held to what room `goal_set`'s limits leave.
        let more = room(budget, copied(first, &stop));
        let Ok(after) = crate::goalextend::total(budget, more) else {
            return Reply::err(format!("Goal {goal} is stopped: {reasons}."));
        };
        if more == Budget::NONE {
            return Reply::err(format!(
                "Goal {goal} is stopped: {reasons}, and has the most a goal may have"
            ));
        }
        let call = call_text("goal_extend", &[CallArg::Int(goal as i64)]).unwrap_or_default();
        let amounts = amounts(more, after);
        let question = match format!(
            "Goal {goal} used up its {reasons}. Add {amounts} with {call}?"
        ) {
            question if question.len() <= termcore::menu::MAX_TEXT => question,
            _ => format!(
                "Goal {goal} used up its {reasons}. Add its first budget again with {call}? Type show"
            ),
        };
        let note = format!(
            "goal {goal}, \"{text}\", stopped: it used up its {reasons}; resuming adds {amounts}, its first budget again, and it goes on"
        );
        let waiting = Waiting::Extend {
            goal,
            more,
            by_ms: None,
            stopped: Some(stop),
        };
        self.goal_ask(id, request, &call, note, waiting, question)
    }
}

/// What ran out, in words: "steps", "steps and tokens", "the deadline".
fn reasons(stop: &[Pause]) -> String {
    let words: Vec<&str> = stop
        .iter()
        .map(|pause| match pause {
            Pause::Deadline => "deadline",
            Pause::Budget(resource) => resource.word(),
            Pause::User => "pause",
        })
        .collect();
    match words.split_last() {
        Some((last, [])) => String::from(*last),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// The goal's first budget for each resource in `stop`, and none of the rest.
fn copied(first: Budget, stop: &[Pause]) -> Budget {
    let ran_out = |resource| stop.contains(&Pause::Budget(resource));
    Budget {
        steps: if ran_out(Resource::Steps) {
            first.steps
        } else {
            0
        },
        tokens: if ran_out(Resource::Tokens) {
            first.tokens
        } else {
            0
        },
        wall_ms: if ran_out(Resource::Wall) {
            first.wall_ms
        } else {
            0
        },
    }
}

/// `more`, each part no more than `goal_set`'s limit leaves above `budget`.
fn room(budget: Budget, more: Budget) -> Budget {
    let max_steps = u32::try_from(agentabi::MAX_STEPS).unwrap_or(u32::MAX);
    let max_tokens = u64::try_from(agentabi::MAX_TOKENS).unwrap_or(0);
    Budget {
        steps: more.steps.min(max_steps.saturating_sub(budget.steps)),
        tokens: more.tokens.min(max_tokens.saturating_sub(budget.tokens)),
        wall_ms: more
            .wall_ms
            .min(goalcore::MAX_WALL_MS.saturating_sub(budget.wall_ms)),
    }
}

/// "10 steps (20 in all), 2h time (4h in all)": what is added, and the total.
fn amounts(more: Budget, after: Budget) -> String {
    let span = crate::goalextend::span;
    let mut parts: Vec<String> = Vec::new();
    if more.steps > 0 {
        parts.push(format!("{} steps ({} in all)", more.steps, after.steps));
    }
    if more.tokens > 0 {
        parts.push(format!("{} tokens ({} in all)", more.tokens, after.tokens));
    }
    if more.wall_ms > 0 {
        parts.push(format!(
            "{} time ({} in all)",
            span(more.wall_ms),
            span(after.wall_ms)
        ));
    }
    parts.join(", ")
}
