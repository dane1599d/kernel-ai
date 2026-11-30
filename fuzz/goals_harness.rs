//! The `goals_text` fuzz target's body (ADR 0013 section 5; P8 row 1): a
//! `kai-goals 1` file, which the shell's goal-add carries to the goals agent
//! and which comes back from disk. `fuzz_targets/goals_text.rs` calls
//! [`goals_text`] with libFuzzer's input, and `goalcore/tests/hostile.rs`
//! includes this file and runs it over a good file's mutations and prefixes.
//! It must return for any input. What `Goals::parse` accepts writes back as
//! the same text, which parses again to the same goals.

#![allow(dead_code)]

use goalcore::Goals;

pub fn goals_text(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Ok(goals) = Goals::parse(&text) {
        let written = goals.to_text();
        assert_eq!(written, text, "accepted but changed");
        let again = Goals::parse(&written).expect("what was written parses");
        assert_eq!(again.to_text(), written);
    }
}
