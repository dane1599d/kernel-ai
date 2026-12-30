//! libFuzzer's `kai_profile` target: [`harness::kai_profile`].

#![no_main]

#[path = "../profile_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::kai_profile(data);
});
