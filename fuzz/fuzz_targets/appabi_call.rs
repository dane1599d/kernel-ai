//! libFuzzer's `appabi_call` target (ADR 0003's plan, P8): the input is a guest's memory behind a header of the call's result type and the numbers the guest answers with; `appabi::call` lifts the result, which prints as WAVE and reads back the same. The body is
//! fuzz/appabi_harness.rs, which the crate's own hostile tests also run.

#![no_main]

#[path = "../appabi_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::appabi_call(data);
});
