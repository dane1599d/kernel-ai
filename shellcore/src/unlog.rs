//! The console log after a memory (agents M2, "forgetting really forgets"
//! for `:log`). Two kinds of request may hold a memory's words in their
//! console log lines ([`crate::Host::unlog`] masks them):
//!
//! - one in which a memory row runs: the line the person typed ("script N
//!   requested: …"), a refusal or outcome that quotes it. It is masked when
//!   the row runs, with its lines still to come (an Allow on its card, its
//!   outcome).
//! - one in which the model saw a memory: its State carried one, or an
//!   earlier request's did since llm last took a `new`, so its history held
//!   the model's answer to it. The model's call line ("request N: the model
//!   called …") may then repeat the words. These stay readable while the
//!   memory is kept; the shell keeps their ids (the last 64, as many as the
//!   log book has lines) and masks them all once llm takes the `new` an
//!   edit, a forget, forget-all, or a memory undo or redo sends. A `new` llm
//!   refuses stays owed and keeps them; once the host's retry gets it taken,
//!   the shell's idle tick (or its next request) masks those from before the
//!   refusal, and keeps the rest for the next.
//!
//! Every such line the shell writes starts with "script N " or "request N:",
//! so both are masked: the kernel's log book keeps the prefix alone. A memory
//! row's call line already names the row alone, and llm writes no request's
//! words to the log.
//!
//! What this cannot reach: serial output already written; a request that
//! names the same words with no memory in the model's view, which
//! `/system/log` keeps too; a memory row refused before it runs, which keeps
//! no memory; the line a left clarifying question writes (`the question
//! about "…" was left`, `crate::eval`), which has no request's prefix; the
//! requests a shell that restarts had kept to mask (the new one has none of
//! them, and another pid, so cannot mask the old one's lines); and the
//! terminal's scrollback, for a line that reached the screen.

use alloc::format;
use alloc::string::String;

/// The prefixes of request `request`'s console log lines.
pub fn prefixes(request: u64) -> [String; 2] {
    [format!("script {request} "), format!("request {request}:")]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One request's prefixes match none of another's, though its number
    /// starts the other's.
    #[test]
    fn a_requests_prefixes_match_only_its_own_lines() {
        let [script, request] = prefixes(3);
        for line in ["script 3 requested: x", "request 3: memory_remember is run"] {
            assert!(line.starts_with(&script) || line.starts_with(&request));
        }
        for line in ["script 30 requested: x", "request 31: x", "script 3x"] {
            assert!(!line.starts_with(&script) && !line.starts_with(&request));
        }
    }
}
