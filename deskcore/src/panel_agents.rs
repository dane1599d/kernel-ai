//! What the shell says to `desktop` about the agents (G3, ADR 0013 section 5): the
//! lines a goal posts for the pane's history (a check-in, "waiting for you"), and
//! how each agent stands, working, waiting or paused, for the pane's header. Like
//! the rest of the panel's requests they come from the shell alone, as text:
//!
//! - `panel goal <text>` → `ok`: one line for the history, as code's note;
//! - `panel agents <name>=<state> ...` → `ok`: every agent that shows, at most
//!   [`MAX_AGENTS`]; `panel agents -` is none.

use crate::panel_wire::MAX_SAID;
use alloc::string::String;
use alloc::vec::Vec;

const GOAL: &str = "panel goal ";
const AGENTS: &str = "panel agents ";
/// The most agents the header names.
pub const MAX_AGENTS: usize = 4;
/// The longest agent name the header shows.
pub const MAX_NAME: usize = 24;

/// How an agent stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AgentState {
    Working,
    Waiting,
    Paused,
}

impl AgentState {
    /// The word on the wire and in the header.
    pub fn word(self) -> &'static str {
        match self {
            Self::Working => "working",
            Self::Waiting => "waiting",
            Self::Paused => "paused",
        }
    }

    fn from_word(word: &str) -> Option<Self> {
        [Self::Working, Self::Waiting, Self::Paused]
            .into_iter()
            .find(|state| state.word() == word)
    }
}

/// A goal's line for the history, as its request: cut to [`MAX_SAID`] at a
/// character.
pub fn encode_goal(text: &str) -> String {
    let mut end = text.len().min(MAX_SAID);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    alloc::format!("{GOAL}{}", &text[..end])
}

/// The text a [`encode_goal`] request carries; `None` for anything else, for an
/// empty line and for one over [`MAX_SAID`].
pub fn parse_goal(request: &str) -> Option<&str> {
    request
        .strip_prefix(GOAL)
        .filter(|text| !text.trim().is_empty() && text.len() <= MAX_SAID)
}

/// The agents that show, as a request.
pub fn encode_agents(agents: &[(String, AgentState)]) -> String {
    if agents.is_empty() {
        return alloc::format!("{AGENTS}-");
    }
    let mut out = String::from(AGENTS.trim_end());
    for (name, state) in agents.iter().take(MAX_AGENTS) {
        out.push(' ');
        out.push_str(name);
        out.push('=');
        out.push_str(state.word());
    }
    out
}

fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The agents an [`encode_agents`] request names; `None` for anything else, for a
/// name that is not a package-style id, a state that is not one of the three, a
/// name twice, and for more than [`MAX_AGENTS`].
pub fn parse_agents(request: &str) -> Option<Vec<(String, AgentState)>> {
    let rest = request.strip_prefix(AGENTS)?;
    if rest == "-" {
        return Some(Vec::new());
    }
    let mut out: Vec<(String, AgentState)> = Vec::new();
    for item in rest.split(' ') {
        let (name, word) = item.split_once('=')?;
        let state = AgentState::from_word(word)?;
        if !name_ok(name) || out.iter().any(|(n, _)| n == name) || out.len() >= MAX_AGENTS {
            return None;
        }
        out.push((String::from(name), state));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    #[test]
    fn a_goals_line_goes_whole_up_to_its_bound() {
        let line = "Goal 'report': 1 steps done; next: x; waiting on: you. It is behind: 75% of the time has gone";
        assert_eq!(parse_goal(&encode_goal(line)), Some(line));
        let long = "é".repeat(MAX_SAID);
        assert!(parse_goal(&encode_goal(&long)).is_some_and(|t| t.len() <= MAX_SAID));
        assert_eq!(parse_goal("panel goal "), None);
        assert_eq!(parse_goal("panel note x"), None);
        let over = alloc::format!("{GOAL}{}", "x".repeat(MAX_SAID + 1));
        assert_eq!(parse_goal(&over), None);
    }

    #[test]
    fn the_agents_that_show_read_back() {
        let agents = vec![
            ("goals".to_string(), AgentState::Waiting),
            ("maint".to_string(), AgentState::Paused),
        ];
        let text = encode_agents(&agents);
        assert_eq!(text, "panel agents goals=waiting maint=paused");
        assert_eq!(parse_agents(&text), Some(agents));
        assert_eq!(parse_agents(&encode_agents(&[])), Some(Vec::new()));
    }

    #[test]
    fn anything_else_is_not_an_agents_request() {
        for bad in [
            "panel agents",
            "panel agents goals",
            "panel agents goals=idle",
            "panel agents Goals=working",
            "panel agents goals=working goals=paused",
            "panel agents a=working b=working c=working d=working e=working",
            "panel agents goals=working ",
            "panel goal x",
        ] {
            assert_eq!(parse_agents(bad), None, "{bad:?}");
        }
    }
}
