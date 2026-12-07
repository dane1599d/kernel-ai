//! libFuzzer's `live_sections` target (ADR 0003's plan, P8): the input is read as an artifact (a module's custom sections: manifest, source bundle, actions), and its sections and bundle by their own readers. The body is
//! fuzz/livecore_harness.rs, which the crate's own hostile tests also run.

#![no_main]

#[path = "../livecore_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::live_sections(data);
});
