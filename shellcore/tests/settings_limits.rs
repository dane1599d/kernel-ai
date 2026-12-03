//! The Settings app's page of memories holds what the shell keeps. The app
//! cannot see `kaimem` (it is a wasm component with its own dependencies), so its
//! limits are copies; this test, which can see both, keeps them equal.

use comp_settings_window::replies;

#[test]
fn settings_window_reaches_every_memory_the_shell_keeps() {
    assert_eq!(replies::MAX_MEMORIES, kaimem::record::MAX_MEMORIES);
    // A line the page keeps is as long as the longest memory's text.
    assert_eq!(replies::MAX_LINE, kaimem::record::MAX_TEXT);
    // The most the answer can come to is every memory at its longest: an id of
    // at most 19 digits, a space, the text and a newline.
    assert_eq!(
        replies::MAX_MEMORIES_ANSWER,
        kaimem::record::MAX_MEMORIES * (19 + 1 + kaimem::record::MAX_TEXT + 1)
    );
}
