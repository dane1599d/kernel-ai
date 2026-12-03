//! `kai-agents 1`: the roster's packaged agents and the next badge it mints,
//! as the shell keeps them in `/system/state/agents` (agents plan P4a, P4c-1).
//!
//! The roster lives in the shell, so a shell that restarted would start again
//! at the first packaged badge and hand out one this boot already gave, and
//! would know no agent installed before. The shell therefore saves the file
//! before each badge it mints and after each agent it retires, and at start
//! resumes minting at `next` ([`crate::Roster::resume_at`]) and gives each
//! saved agent its badge back ([`crate::Roster::restore`]) once `pkg` shows
//! that agent installed with the same SHA-256.
//!
//! The text is a header line, a `next <n>` line, then one `agent <badge>
//! <name> <sha256>` line for each packaged agent, in rising badge order. It
//! holds no manifest: the manifest comes from `pkg`'s verified package, never
//! from this file. [`parse`] is strict: a line out of place or shape, a number
//! with a sign, a leading zero or too many digits, a badge below the first
//! packaged one or at or past `next`, a name twice or a bad one, or more agents
//! than the roster holds refuses the whole file.

use crate::name::Name;
use crate::roster::{Builtin, FIRST_PACKAGED, MAX_PACKAGED};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The file's first line.
pub const HEADER: &str = "kai-agents 1";

/// One packaged agent the roster held: its badge, its name and its package's
/// SHA-256.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Saved {
    pub badge: u32,
    pub name: String,
    pub sha: [u8; 32],
}

/// What the file holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct File {
    pub next: u32,
    pub agents: Vec<Saved>,
}

/// The file's text for `file`, its agents in rising badge order.
pub fn format(file: &File) -> String {
    let mut agents: Vec<&Saved> = file.agents.iter().collect();
    agents.sort_by_key(|saved| saved.badge);
    let mut text = format!("{HEADER}\nnext {}\n", file.next);
    for saved in agents {
        text.push_str(&format!(
            "agent {} {} {}\n",
            saved.badge,
            saved.name,
            hex(&saved.sha)
        ));
    }
    text
}

/// What `text` holds.
pub fn parse(text: &str) -> Result<File, &'static str> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let mut lines = text.split('\n');
    if lines.next() != Some(HEADER) {
        return Err("its first line is not kai-agents 1");
    }
    let next = lines
        .next()
        .and_then(|line| line.strip_prefix("next "))
        .ok_or("it has no next line")?;
    let next = number(next).ok_or("its next badge is not a number")?;
    if next < FIRST_PACKAGED {
        return Err("its next badge is a built-in agent's");
    }
    let mut agents: Vec<Saved> = Vec::new();
    for line in lines {
        let saved = agent(line).ok_or("a line is not agent <badge> <name> <sha256>")?;
        let last = agents.last().map_or(FIRST_PACKAGED - 1, |a| a.badge);
        if saved.badge <= last || saved.badge >= next {
            return Err("its badges do not rise from the first packaged one to below next");
        }
        if agents.iter().any(|a| a.name == saved.name) {
            return Err("it names an agent twice");
        }
        if agents.len() == MAX_PACKAGED {
            return Err("it holds more agents than the roster");
        }
        agents.push(saved);
    }
    Ok(File { next, agents })
}

fn agent(line: &str) -> Option<Saved> {
    let mut words = line.split(' ');
    let (Some("agent"), Some(badge), Some(name), Some(sha), None) = (
        words.next(),
        words.next(),
        words.next(),
        words.next(),
        words.next(),
    ) else {
        return None;
    };
    Name::new(name).ok()?;
    if Builtin::ALL.iter().any(|which| which.name() == name) {
        return None;
    }
    Some(Saved {
        badge: number(badge)?,
        name: String::from(name),
        sha: unhex(sha)?,
    })
}

/// Whole digits with no sign and no leading zero, within a `u32`.
fn number(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    if !digits || (text.len() > 1 && text.starts_with('0')) {
        return None;
    }
    text.parse().ok()
}

fn hex(sha: &[u8; 32]) -> String {
    sha.iter().map(|b| format!("{b:02x}")).collect()
}

/// 64 lower-case hex digits as a SHA-256.
fn unhex(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 || !bytes.iter().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return None;
    }
    let mut sha = [0u8; 32];
    for (at, pair) in bytes.chunks(2).enumerate() {
        sha[at] = u8::from_str_radix(core::str::from_utf8(pair).ok()?, 16).ok()?;
    }
    Some(sha)
}
