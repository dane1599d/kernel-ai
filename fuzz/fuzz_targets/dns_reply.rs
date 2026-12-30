//! libFuzzer's `dns_reply` target: [`harness::dns_reply`].

#![no_main]

#[path = "../dns_harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::dns_reply(data);
});
