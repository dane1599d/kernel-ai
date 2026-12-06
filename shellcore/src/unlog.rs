//! The console log after a memory (agents M2, "forgetting really forgets"
//! for `:log`). Two kinds of request may hold a memory's words in their
//! console log lines, and each masks them ([`crate::Host::unlog`]):
//!
//! - one in which a memory row runs: the line the person typed ("script N
//!   requested: …"), a refusal or outcome that quotes it;
//! - one in which the model may repeat a memory: its State carried one, or
//!   an earlier request's did since llm last took a `new`, so its history
//!   may hold the model's answer to it. The model's call line ("request N:
//!   the model called …") then quotes the words.
//!
//! Every such line the shell writes starts with "script N " or "request N:",
//! so both are masked: the kernel's log book keeps the prefix alone, for the
//! lines written and those still to come in that request (an Allow on its
//! card, its outcome). A memory row's call line already names the row alone,
//! and llm writes no request's words to the log.
//!
//! What this cannot reach: serial output already written; a request that
//! names the same words with no memory in the model's view, which
//! `/system/log` keeps too; a memory row refused before it runs, which keeps
//! no memory; and the terminal's scrollback, for a line that reached the
//! screen.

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
