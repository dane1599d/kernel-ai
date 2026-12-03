//! `kai-agents 1`: the next badge a roster mints, as the shell keeps it in
//! `/system/state/agents` (agents plan P4a).
//!
//! The roster lives in the shell, so a shell that restarts would start again
//! at the first packaged badge and hand out one this boot already gave. The
//! shell therefore saves the badge after the one it is about to mint before it
//! mints it, and resumes there at start ([`crate::Roster::resume_at`]).
//!
//! The text is a header line and one `next <n>` line. [`parse`] is strict: any
//! other line, a number with a sign, a leading zero or too many digits, or a
//! badge below the first packaged one refuses the whole file.

use crate::roster::FIRST_PACKAGED;
use alloc::format;
use alloc::string::String;

/// The file's first line.
pub const HEADER: &str = "kai-agents 1";

/// The file's text for `next`.
pub fn format(next: u32) -> String {
    format!("{HEADER}\nnext {next}\n")
}

/// The next badge `text` holds.
pub fn parse(text: &str) -> Result<u32, &'static str> {
    let text = text.strip_suffix('\n').unwrap_or(text);
    let mut lines = text.split('\n');
    if lines.next() != Some(HEADER) {
        return Err("its first line is not kai-agents 1");
    }
    let next = lines
        .next()
        .and_then(|line| line.strip_prefix("next "))
        .ok_or("it has no next line")?;
    if lines.next().is_some() {
        return Err("it has a line after next");
    }
    let digits = next.bytes().all(|b| b.is_ascii_digit());
    if !digits || next.is_empty() || (next.len() > 1 && next.starts_with('0')) {
        return Err("its next badge is not a number");
    }
    let next: u32 = next.parse().map_err(|_| "its next badge is too large")?;
    if next < FIRST_PACKAGED {
        return Err("its next badge is a built-in agent's");
    }
    Ok(next)
}
