//! libFuzzer's `hda_codec` target (ADR 0007 section 12): the input describes a
//! codec's widgets, pins, configuration defaults and answers, and the RIRB's
//! words; the HD Audio driver brings it up and walks its graph. The body is
//! hda/src/tests/harness.rs over the fake controller, hda/src/tests/fake.rs,
//! which hda's own tests also run.

#![no_main]

#[path = "../../hda/src/tests/fake.rs"]
mod fake;
#[path = "../../hda/src/tests/harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::hda_codec(data);
});
