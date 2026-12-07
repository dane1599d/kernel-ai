//! libFuzzer's `goals_text` target: [`harness::goals_text`].

#![no_main]

#[path = "../goals_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::goals_text(data);
});
