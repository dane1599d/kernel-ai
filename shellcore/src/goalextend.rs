//! `goal_extend(id, steps?, tokens?, wall?, by?)` (G2; plan §7): more budget or a
//! later deadline for a goal the person set. It always asks, once, on the card,
//! with what it adds in code-written words and, on `show`, the budget before and
//! after; only the card's Allow gives it. It is a row of its own, so `goal_set`
//! stays the one ask that makes a goal, and no goal ever holds it
//! (`agentid::goalgrant::PERMISSION_ROWS`): a goal never widens itself.
//!
//! - **What it reads.** `steps` and `tokens` are counts; `wall` is more time,
//!   and `by` a new deadline from now, each written `90m`, `2h` or `1d` and
//!   parsed by code (`goalscope::duration_ms`); anything else is refused, never
//!   guessed. A deadline not later than the goal's own is refused before the ask.
//! - **The yes** queues `goal-extend` (`goalcore::queue`) for `goals`, which
//!   gives it all or nothing (`goalcore::Goals::give`): a goal its budget or its
//!   deadline stopped goes on if that was what it lacked, one the person paused
//!   stays paused. Its entry has no undo: `goal_pause` stops a goal given more.

use crate::actions::{How, Pending};
use crate::actlog::Change;
use crate::goalrows::{Before, Waiting, value};
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use goalcore::Budget;
use termcore::once::{CallArg, call_text};

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

impl Shell {
    /// `goal_extend`: what it adds checked, then the one ask.
    pub(crate) fn goal_extend(
        &mut self,
        id: u64,
        request: &str,
        goal: u64,
        values: &[(&'static str, String)],
    ) -> Reply {
        let now = goalcore::now_ms(self.host.now_ns());
        let (more, by_ms) = match given(values, now) {
            Ok(given) => given,
            Err(why) => return Reply::err(format!("not extended: {why}")),
        };
        let kept = match self.goal_book.goal(goal) {
            Ok(kept) if matches!(kept.state, "running" | "paused") => kept,
            Ok(kept) => return Reply::err(format!("goal {goal} is {}", kept.state)),
            Err(why) => return Reply::err(why),
        };
        let after = match total(kept.budget, more) {
            Ok(after) => after,
            Err(why) => return Reply::err(format!("not extended: {why}")),
        };
        if let (Some(by), Some(old)) = (by_ms, kept.by_ms)
            && by <= old
        {
            return Reply::err(format!(
                "not extended: goal {goal}'s deadline is later than that already"
            ));
        }
        let call = call_text("goal_extend", &[CallArg::Int(goal as i64)]).unwrap_or_default();
        let wall_from_now = kept
            .stop
            .contains(&goalcore::Pause::Budget(goalcore::Resource::Wall));
        let question = gives(
            &call,
            (more, after),
            by_ms.map(|by| (by, now)),
            wall_from_now,
        );
        let note = format!(
            "goal {goal}, \"{}\": {}; if its budget or its deadline stopped it, it goes on",
            kept.text,
            before_after(kept.budget, kept.by_ms, more, by_ms, now)
        );
        let waiting = Waiting::Extend {
            goal,
            more,
            by_ms,
            stopped: None,
        };
        self.goal_ask(id, request, &call, note, waiting, question)
    }

    /// The person's yes to `goal_extend`, its own ask's or a resume's: queued
    /// for `goals`, and logged. A resume's (`stopped`) gives only while the goal
    /// is still stopped for what its card said, so its Allow never gives twice.
    pub(crate) fn goal_extended(
        &mut self,
        pending: &Pending,
        goal: u64,
        (more, by_ms): (Budget, Option<u64>),
        stopped: Option<Vec<goalcore::Pause>>,
        how: How,
    ) -> Reply {
        let before = match self.goal_book.goal(goal) {
            Ok(kept) if !matches!(kept.state, "running" | "paused") => {
                return Reply::err(format!("not extended: goal {goal} is {}", kept.state));
            }
            Ok(kept) if stopped.as_ref().is_some_and(|stop| *stop != kept.stop) => {
                let now = match kept.stop.is_empty() {
                    true => kept.state,
                    false => "stopped for something else",
                };
                return Reply::err(format!("not extended: goal {goal} is {now} now"));
            }
            Ok(kept) => (kept.budget, kept.by_ms, kept.stop.clone()),
            Err(why) => return Reply::err(why),
        };
        let command = goalcore::queue::extend(goal, more, by_ms);
        // Until goals reports it, the shell's copy is the yes's; a refusal
        // puts the goal back as it was, its resume card included.
        let was = Before {
            budget: before.0,
            by_ms: before.1,
            stop: before.2,
        };
        if let Err(why) = self.goal_book.queue_from(goal, command, Some(was)) {
            return Reply::err(why);
        }
        let after = match total(before.0, more) {
            Ok(budget) => (budget, by_ms.or(before.1)),
            Err(why) => return Reply::err(format!("not extended: {why}")),
        };
        if let Ok(kept) = self.goal_book.goal(goal) {
            (kept.budget, kept.by_ms) = after;
            // `goals` gives it and goes on: what stopped it is behind it.
            kept.stop.clear();
        }
        let change = Change {
            action: String::from("goal_extend"),
            owner: String::from("goals"),
            res: format!("goal {goal}"),
            before: budget_words(before.0),
            after: budget_words(after.0),
            inverse: None,
        };
        let call = pending.checked.script.clone();
        self.goal_logged(pending.id, &pending.request, &call, how, change);
        Reply::ok(format!(
            "Goal {goal} given more; if it had stopped, the goals agent goes on with it"
        ))
    }
}

/// What `values` add, read by code: at least one of them.
fn given(values: &[(&'static str, String)], now: u64) -> Result<(Budget, Option<u64>), String> {
    let count = |arg: &str| -> Result<u64, String> {
        match value(values, arg) {
            Some(v) => v.parse::<u64>().map_err(|_| format!("{arg} is a count")),
            None => Ok(0),
        }
    };
    let more = Budget {
        steps: u32::try_from(count("steps")?).map_err(|_| String::from("too many steps"))?,
        tokens: count("tokens")?,
        wall_ms: match value(values, "wall") {
            Some(wall) => crate::goalscope::duration_ms(wall)?,
            None => 0,
        },
    };
    let by_ms = match value(values, "by") {
        Some(by) => Some(
            now.checked_add(crate::goalscope::duration_ms(by)?)
                .ok_or_else(|| format!("{by:?}: write a time as 90m, 2h or 1d"))?,
        ),
        None => None,
    };
    if more == Budget::NONE && by_ms.is_none() {
        return Err(String::from("say how much more: steps, tokens, wall or by"));
    }
    Ok((more, by_ms))
}

/// `budget` with `more` added, if each total stays within `goal_set`'s own
/// limits: [`agentabi::MAX_STEPS`] steps, [`agentabi::MAX_TOKENS`] tokens and
/// `goalcore::MAX_WALL_MS` of time. Checked: nothing wraps or is cut silently.
pub(crate) fn total(budget: Budget, more: Budget) -> Result<Budget, String> {
    let steps = budget
        .steps
        .checked_add(more.steps)
        .filter(|steps| i64::from(*steps) <= agentabi::MAX_STEPS)
        .ok_or_else(|| format!("a goal runs at most {} steps", agentabi::MAX_STEPS))?;
    let tokens = budget
        .tokens
        .checked_add(more.tokens)
        .filter(|tokens| i64::try_from(*tokens).is_ok_and(|t| t <= agentabi::MAX_TOKENS))
        .ok_or_else(|| format!("a goal spends at most {} tokens", agentabi::MAX_TOKENS))?;
    let wall_ms = budget
        .wall_ms
        .checked_add(more.wall_ms)
        .filter(|wall| *wall <= goalcore::MAX_WALL_MS)
        .ok_or_else(|| String::from("a goal takes at most 30 days"))?;
    Ok(Budget {
        steps,
        tokens,
        wall_ms,
    })
}

/// The card's face for `goal_extend`'s `call`, an extend's or a resume's: each
/// part the call gives, what it adds and the total after, in one compact form
/// that holds every part within the card's 120 characters, whatever the goal's
/// id ("Give with goal_extend(1): steps +5 to 15, time +1h to 3h, deadline in
/// 3h?"). Time a goal is past (`wall_from_now`) counts from now, as
/// `goalcore::Goal::give` gives it.
pub(crate) fn gives(
    call: &str,
    (more, after): (Budget, Budget),
    by: Option<(u64, u64)>,
    wall_from_now: bool,
) -> String {
    let mut parts: Vec<String> = Vec::new();
    if more.steps > 0 {
        parts.push(format!("steps +{} to {}", more.steps, after.steps));
    }
    if more.tokens > 0 {
        parts.push(format!("tokens +{} to {}", more.tokens, after.tokens));
    }
    match (more.wall_ms, wall_from_now) {
        (0, _) => {}
        (wall, true) => parts.push(format!("time {} from now", span(wall))),
        (wall, false) => parts.push(format!("time +{} to {}", span(wall), span(after.wall_ms))),
    }
    if let Some((by, now)) = by {
        parts.push(format!("deadline in {}", span(by.saturating_sub(now))));
    }
    format!("Give with {call}: {}?", parts.join(", "))
}

/// `show`'s words: each limit before and after.
fn before_after(
    budget: Budget,
    by: Option<u64>,
    more: Budget,
    new_by: Option<u64>,
    now: u64,
) -> String {
    let after = budget.plus(more);
    let deadline = |by: Option<u64>| match by {
        Some(by) => format!("{} from now", span(by.saturating_sub(now))),
        None => String::from("none"),
    };
    format!(
        "steps {} to {}, tokens {} to {}, time {} to {}, deadline {} to {}",
        budget.steps,
        after.steps,
        budget.tokens,
        after.tokens,
        span(budget.wall_ms),
        span(after.wall_ms),
        deadline(by),
        deadline(new_by.or(by)),
    )
}

/// A budget as its entry keeps it.
fn budget_words(budget: Budget) -> String {
    format!(
        "{} steps, {} tokens, {}",
        budget.steps,
        budget.tokens,
        span(budget.wall_ms)
    )
}

/// `ms` as `goalscope::duration_ms` reads it: whole days, else whole hours,
/// else minutes (rounded up).
pub(crate) fn span(ms: u64) -> String {
    match ms {
        ms if ms > 0 && ms % DAY == 0 => format!("{}d", ms / DAY),
        ms if ms > 0 && ms % HOUR == 0 => format!("{}h", ms / HOUR),
        ms => format!("{}m", ms.div_ceil(MINUTE)),
    }
}
