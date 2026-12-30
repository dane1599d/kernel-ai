//! libFuzzer's `appabi_wave` target (ADR 0003's plan, P8): the first byte picks a type and the rest is read as WAVE text of it; text that reads prints to text that reads and prints the same. The body is
//! fuzz/appabi_harness.rs, which the crate's own hostile tests also run.

#![no_main]

#[path = "../appabi_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::appabi_wave(data);
});
