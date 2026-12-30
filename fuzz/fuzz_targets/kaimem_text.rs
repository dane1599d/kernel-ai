//! libFuzzer's `kaimem_text` target: [`harness::kaimem_text`].

#![no_main]

#[path = "../kaimem_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::kaimem_text(data);
});
