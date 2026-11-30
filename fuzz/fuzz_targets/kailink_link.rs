//! libFuzzer's `kailink_link` target: [`harness::kailink_link`].

#![no_main]

#[path = "../kailink_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::kailink_link(data);
});
