//! libFuzzer's `cc_entry` target: [`harness::cc_entry`].

#![no_main]

#[path = "../cc_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::cc_entry(data);
});
