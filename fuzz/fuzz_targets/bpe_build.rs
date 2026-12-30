//! libFuzzer's `bpe_build` target: [`harness::bpe_build`].

#![no_main]

#[path = "../bpe_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::bpe_build(data);
});
