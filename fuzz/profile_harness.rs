//! The `kai_profile` fuzz target's body (ADR 0013; P8 row 1): a `kai-profile 1`
//! text, as a user writes one or it comes back from disk.
//! `fuzz_targets/kai_profile.rs` calls [`kai_profile`] with libFuzzer's input,
//! and `kaiprofile/tests/hostile.rs` includes this file and runs it over a
//! sample's mutations and prefixes, with its allocation check around the call
//! (a fuzz binary cannot take testkit's allocator). It must return for any
//! input: a text that reads writes back byte for byte, and resolving what
//! reads never panics.

#![allow(dead_code)]

use kaiprofile::parse;

pub fn kai_profile(data: &[u8]) {
    let Ok(text) = core::str::from_utf8(data) else {
        return;
    };
    if let Ok(profile) = parse(text) {
        assert_eq!(profile.text(), text);
        let _ = profile.resolve(&["notes", "build-1", "game"], Some("game"));
    }
}
