//! libFuzzer's `llm_answer` target: [`harness::llm_answer`].

#![no_main]

#[path = "../llm_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::llm_answer(data);
});
