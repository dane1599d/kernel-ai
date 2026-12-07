//! The Settings app's page of memories holds what the shell keeps: the app
//! takes `kaimem`'s limits, and this test, which sees both, holds them equal.
//! `tests::memory_settings` holds the fullest list to the window's bound.

use comp_settings_window::replies;

#[test]
fn settings_window_reaches_every_memory_the_shell_keeps() {
    assert_eq!(replies::MAX_MEMORIES, kaimem::record::MAX_MEMORIES);
    // A memory's words, after an agent's `(<agent>) `, are kept whole.
    assert_eq!(
        replies::MAX_MEMORY_WORDS,
        kaimem::record::MAX_AGENT_NAME + 3 + kaimem::record::MAX_TEXT
    );
}
