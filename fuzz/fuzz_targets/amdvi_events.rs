//! libFuzzer's `amdvi_events` target (ADR 0007 section 12): the input is event
//! log entries and a head pointer, read through the IOMMU driver's decoder and
//! drain, and the same head checked by the command ring. The body is
//! amdvi/tests/hostile/harness.rs, which amdvi's own hostile test also runs.

#![no_main]

#[path = "../../amdvi/tests/hostile/harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::amdvi_events(data);
});
