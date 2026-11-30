//! libFuzzer's `kaipkg_store` target: [`harness::kaipkg_store`].

#![no_main]

#[path = "../../kaipkg/tests/hostile/store.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::kaipkg_store(data);
});
