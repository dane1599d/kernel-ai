//! Founder test 2: "Kai is getting ready" while llm fills its prompt slots,
//! after a rebuild that changed the prompt (`user/src/bin/shell/warmth.rs`).
//! And `model-restart`: the slots come back from `kai-cache` on the next boot.

use super::{TestCase, case};
use crate::blklog::Data;
use crate::disk::Fixture;

/// `kai-data` on a virtio disk, as `desk-default` boots it.
const VIRTIO: Data = Data {
    nvme: false,
    log: None,
    gpt: true,
};

/// Boot 2 of `model-restart`, on the disk boot 1 left.
const RESTARTED: TestCase = TestCase {
    server: false,
    disk: Some(Fixture::LiveLocal),
    data: Some(VIRTIO),
    expect: &["local: KV slot 0 restored, ", "local: KV slot 1 restored, "],
    stops: true,
    ..case("model-restart (boot 2)", "")
};

pub(super) const CASES: &[TestCase] = &[
    // The default system with a small generated model, booted twice on one data
    // disk: the first boot computes both prompts and saves them in `kai-cache`,
    // the second reads them back. Nothing is typed, so no request cuts a
    // warm-up short.
    TestCase {
        server: false,
        disk: Some(Fixture::LiveLocal),
        data: Some(VIRTIO),
        expect: &[
            "block: kai-cache is ",
            "local: KV slot 0 saved in ",
            "local: KV slot 1 saved in ",
        ],
        stops: true,
        then: Some(&RESTARTED),
        ..case("model-restart", "")
    },
    // llm says it is not warm for its first 20 s (`llm.cold_ms`, a test word),
    // as a local model filling its slots would. The shell tells `desktop`,
    // whose pane and tray chip then say "Kai is getting ready", and then that
    // it is ready once llm says so. The system is the default boot's, as
    // `desk-default` boots it, with the mock model: there the shell has its
    // route to `desktop` (`kabi::plan::SHELL_DESK`). `test=desk-warming` only
    // keeps the boot up past the warm-up; QEMU stops once both lines are in.
    // The desktop and the shell come up within a second of llm, under TCG too,
    // so 20 s leaves room to see llm still say no.
    TestCase {
        server: true,
        data: Some(VIRTIO),
        memory_mib: Some(2048),
        expect: &[
            "desktop: the model is getting ready",
            "desktop: the model is ready",
        ],
        stops: true,
        ..case("desk-warming", "test=desk-warming llm.cold_ms=20000")
    },
];
