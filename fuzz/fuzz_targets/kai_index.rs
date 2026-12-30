//! libFuzzer's `kai_index` target: [`harness::kai_index`].

#![no_main]

#[path = "../index_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::kai_index(data);
});
