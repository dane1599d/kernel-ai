//! The shell's queued `goal-extend` command to `goals` (G2): one shape,
//! written and read here, so the two sides cannot drift.
//!
//! ```text
//! goal-extend <id> <steps> <tokens> <wall_ms> <by_ms|->
//! ```
//!
//! Every number is what the person said yes to on `goal_extend`'s card: more
//! steps, tokens and milliseconds of time, each 0 for none, and the new
//! deadline, or `-` for none. A number is written one way (digits, no sign, no
//! leading zero), and anything else is refused whole.
//!
//! And `goals`'s word to the shell when a goal stops by itself:
//!
//! ```text
//! agent-step goal=<id> stopped <word>( <word>)*
//! word = paused-deadline | paused-steps | paused-tokens | paused-time
//! ```
//!
//! A closed set of words ([`STOPS`]), each at most once, in that order:
//! nothing in it is free text, so the shell's resume card is only ever code's.

use crate::goal::{Budget, Pause, Resource, State};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What may stop a goal by itself, in the order [`stopped`] writes them.
pub const STOPS: [Pause; 4] = [
    Pause::Deadline,
    Pause::Budget(Resource::Steps),
    Pause::Budget(Resource::Tokens),
    Pause::Budget(Resource::Wall),
];

/// The words [`STOPS`] are written as: [`State::word`] of each.
pub fn stop_word(pause: Pause) -> &'static str {
    State::Paused(pause).word()
}

/// The words after `stopped ` for `stops`, in [`STOPS`]' order.
pub fn stopped(stops: &[Pause]) -> String {
    let words: Vec<&str> = STOPS
        .iter()
        .filter(|stop| stops.contains(stop))
        .map(|stop| stop_word(*stop))
        .collect();
    words.join(" ")
}

/// The stops `words` name, if they are exactly what [`stopped`] writes: one or
/// more of the closed set, each once, in order, one space apart.
pub fn parse_stopped(words: &str) -> Option<Vec<Pause>> {
    let mut stops = Vec::new();
    let mut from = 0;
    for word in words.split(' ') {
        let at = STOPS[from..].iter().position(|s| stop_word(*s) == word)? + from;
        stops.push(STOPS[at]);
        from = at + 1;
    }
    Some(stops)
}

/// The command's word.
pub const ANSWER: &str = "goal-answer";

/// `goal-answer` for goal `id`: the person's `text`, one printable line.
pub fn answer(id: u64, text: &str) -> String {
    format!("{ANSWER} {id} {text}")
}

/// What follows `goal-answer ` in a queued command, if it is what [`answer`]
/// writes: the goal and the words (not empty, one printable line).
pub fn parse_answer(rest: &str) -> Option<(u64, &str)> {
    let (id, text) = rest.split_once(' ')?;
    let printable = text.bytes().all(|b| (b' '..=b'~').contains(&b));
    (printable && !text.trim().is_empty() && text.len() <= crate::MAX_ANSWER)
        .then(|| number(id).map(|id| (id, text)))
        .flatten()
}

/// The command's word.
pub const EXTEND: &str = "goal-extend";

/// `goal-extend` for goal `id`: `more` and the new deadline `by_ms`.
pub fn extend(id: u64, more: Budget, by_ms: Option<u64>) -> String {
    let by = by_ms.map_or(String::from("-"), |by| format!("{by}"));
    format!(
        "{EXTEND} {id} {} {} {} {by}",
        more.steps, more.tokens, more.wall_ms
    )
}

/// What follows `goal-extend ` in a queued command, if it is exactly what
/// [`extend`] writes.
pub fn parse_extend(rest: &str) -> Option<(u64, Budget, Option<u64>)> {
    let mut fields = rest.split(' ');
    let mut next = || fields.next();
    let (id, steps, tokens, wall, by) = (next()?, next()?, next()?, next()?, next()?);
    if next().is_some() {
        return None;
    }
    let more = Budget {
        steps: u32::try_from(number(steps)?).ok()?,
        tokens: number(tokens)?,
        wall_ms: number(wall)?,
    };
    let by = match by {
        "-" => None,
        by => Some(number(by)?),
    };
    Some((number(id)?, more, by))
}

/// `text` as [`extend`] writes a number: digits, and no leading zero.
fn number(text: &str) -> Option<u64> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let one_way = text == "0" || !text.starts_with('0');
    (digits && one_way).then(|| text.parse().ok()).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extend_reads_back_what_it_wrote() {
        let more = Budget {
            steps: 10,
            tokens: 0,
            wall_ms: 7_200_000,
        };
        for by in [None, Some(99)] {
            let line = extend(3, more, by);
            let rest = line.strip_prefix("goal-extend ").unwrap();
            assert_eq!(parse_extend(rest), Some((3, more, by)), "{line}");
        }
        assert_eq!(extend(3, more, None), "goal-extend 3 10 0 7200000 -");
    }

    #[test]
    fn stopped_reads_back_only_the_closed_set_in_order() {
        let both = [Pause::Budget(Resource::Tokens), Pause::Deadline];
        assert_eq!(stopped(&both), "paused-deadline paused-tokens");
        assert_eq!(
            parse_stopped(&stopped(&both)),
            Some(alloc::vec![both[1], both[0]])
        );
        for words in [
            "",
            "paused",
            "paused-steps paused-steps",
            "paused-tokens paused-steps",
            "paused-steps  paused-time",
            "paused-steps ",
            "done",
            "paused-steps because",
            "Paused-steps",
        ] {
            assert_eq!(parse_stopped(words), None, "{words:?}");
        }
    }

    #[test]
    fn anything_out_of_shape_is_refused_whole() {
        for rest in [
            "",
            "3 10 0 0",
            "3 10 0 0 - extra",
            "3 010 0 0 -",
            "3 +1 0 0 -",
            "3 1 0 0 soon",
            "3 4294967296 0 0 -",
            "3  10 0 0 -",
            "x 1 0 0 -",
        ] {
            assert_eq!(parse_extend(rest), None, "{rest:?}");
        }
    }
}
