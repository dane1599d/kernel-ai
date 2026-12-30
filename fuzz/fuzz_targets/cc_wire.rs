//! libFuzzer's `cc_wire` target: [`harness::cc_wire`].

#![no_main]

#[path = "../cc_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::cc_wire(data);
});
