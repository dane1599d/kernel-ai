//! libFuzzer's `espfat_read` target (P8 row 1): the input is a slot volume with
//! records written over its boot sector, FATs and directories, which the
//! recovery slot's reads (`boot/slot`, a blob, `check`) must refuse or read, and
//! never write. The body is espfat/tests/hostile/harness.rs, which espfat's own
//! hostile tests also run.

#![no_main]

#[path = "../../espfat/tests/common/mod.rs"]
mod common;
#[path = "../../espfat/tests/hostile/harness.rs"]
mod harness;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    harness::espfat_read(data);
});
