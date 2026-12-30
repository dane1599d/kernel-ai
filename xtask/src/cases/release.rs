//! The release boot (P4 task 19's exit case): `release-image --test-root`'s
//! bytes as the one boot disk, no `kai-data` disk of its own (the image's
//! partition 5 is it) and no `test=` mode, so no "ready for keys" and no
//! isa-debug-exit. `release_boot.rs` boots it; `cargo xtask test` never does.
//!
//! A person's first steps on a fresh install: R installs the release in
//! `kai-a` and `kai-b` and resets (`release_boot.rs` lets the VM restart),
//! then on `kai-a` the desk comes up, Ctrl+Alt+F12
//! gives the console the screen (the keys wait for `slots: up in kai-a`, a
//! line only that boot prints, and after its display claim: keys sent before
//! that are lost with no log line), `models import` asks once, and `y` allows
//! it. The import line, with the model's id, hash and length, is added by
//! `release_boot.rs` from the catalog.
//!
//! Then what every later day hangs on: `models use` and a restart, a question
//! the imported model answers, a file saved, and after one more restart the
//! file is still there. The image names no LLM server, so an answer is the
//! model's; that one came is checked, never what it says.

use super::typed::typed;
use super::{TestCase, case, key};
use crate::pkgrepo::models::{Model, RELEASE_TEST};
use crate::qemu::{Limit, REPLY};
use std::time::Duration;

/// What `pkg` would print had the image no packages to install: a release
/// installs its built-in apps (`release_boot.rs` expects them kept).
pub const NO_PACKAGES: &str = "generation 1 is its packages: no packages";

/// The lines no release boot may print: every case's ([`super::FORBID`]),
/// [`NO_PACKAGES`], a program the kernel killed, and the ends of a download, of a
/// start that gives up on the stored model, and of a model that did not load.
const FORBID: &[&str] = &[
    "pkg: FAIL",
    "cannot ask yet",
    "dropped a result",
    "did not reach the app",
    "supervision: supervisor died",
    super::ROOM_WARNING,
    NO_PACKAGES,
    ") killed: ",
    "updated: model download stopped: ",
    "; the boot runs without",
    " rolled back: ",
];

/// The line only the `kai-a` boot prints, after its display claim and just
/// before boot-ok: the first keys wait for it, not for `desktop: claimed`.
pub const KAI_A_UP: &str = "slots: up in kai-a";
/// The console has the screen: its prompt takes the keys from here.
const AT_CONSOLE: &str = "desktop: lost the screen to the console";
/// A menu's first row.
const ASKED: &str = "1 Allow";
/// qwen3-0.6b loaded and its trial is over. A restart before this would go
/// back to no model.
pub const MODEL_KEPT: &str = "updated: model 9465e63a22ad kept";
/// `updated` has the whole model in the store, each part and the whole checked.
const DOWNLOADED: &str = "updated: downloaded ";
/// qwen3-0.6b's length, for the import's rate.
pub const MODEL_BYTES: u64 = 639_446_688;

const TO_CONSOLE: &[&str] = &["~1000", "ctrl-alt-f12"];
const ALLOW: &[&str] = &["~1000", "y"];
const RESTART: &[&str] = typed!("restart\n");

/// Every stage of keys, after the line it waits for.
const STEPS: &[(&str, &[&str])] = &[
    (KAI_A_UP, TO_CONSOLE),
    (AT_CONSOLE, typed!("models import\n")),
    (ASKED, ALLOW),
    ("updated: imported ", typed!("models use qwen3-0.6b\n")),
    ("= Done: the next restart uses it", RESTART),
    (ASKED, ALLOW),
    // The second start, on the model.
    (MODEL_KEPT, TO_CONSOLE),
    (AT_CONSOLE, typed!("ask what is 2 plus 2\n")),
    (REPLY, typed!(":c fs_create(\"todo\",\"milk\")\n")),
    ("= = 0", RESTART),
    (ASKED, ALLOW),
    // The third.
    (KAI_A_UP, TO_CONSOLE),
    (
        AT_CONSOLE,
        typed!(":c char b[9];fs_read(\"todo\",b,9);(const char*)b\n"),
    ),
];

/// The steps' lines, then their keys, as [`TestCase`] takes them.
const fn lines(steps: &[(&'static str, &[&str])]) -> [&'static str; STEPS.len()] {
    let mut lines = [""; STEPS.len()];
    let mut at = 0;
    while at < STEPS.len() {
        lines[at] = steps[at].0;
        at += 1;
    }
    lines
}
const fn keys(steps: &[(&str, &'static [&'static str])]) -> [&'static [&'static str]; STEPS.len()] {
    let mut keys = [TO_CONSOLE; STEPS.len()];
    let mut at = 0;
    while at < STEPS.len() {
        keys[at] = steps[at].1;
        at += 1;
    }
    keys
}

/// What a person waits for. Runners differ two times in speed, so each limit is
/// more than twice CI's usual time; one stall of 30 s, as first boots once had,
/// goes over any of them. The console shows an answer all at once, so its wait
/// covers writing it too.
const LIMITS: &[Limit] = &[
    Limit {
        what: "first start to Ready",
        from: None,
        to: "Ready on ",
        most: Duration::from_secs(20),
        bytes: 0,
    },
    Limit {
        what: "import, from Enter to its question",
        from: Some("kai> models import"),
        to: ASKED,
        most: Duration::from_secs(5),
        bytes: 0,
    },
    Limit {
        what: "import, from the Allow to stored",
        from: Some("allow? allow"),
        to: "updated: imported ",
        most: Duration::from_secs(32),
        bytes: MODEL_BYTES,
    },
    Limit {
        what: "Enter to the answer",
        from: Some("kai> ask "),
        to: REPLY,
        most: Duration::from_secs(10),
        bytes: 0,
    },
];

pub const RELEASE_BOOT: TestCase = TestCase {
    keys: &keys(STEPS),
    keys_on: &lines(STEPS),
    limits: LIMITS,
    expect: &[
        "slots: in R with no record: installed release ",
        KAI_A_UP,
        // Where llm keeps its prompts across boots; without it every start
        // computes them again.
        "block: kai-cache is ",
        "desktop: claimed",
        "Importing qwen3-0.6b (",
        // The file, read back after the last restart.
        "= = \"milk\"",
    ],
    stops: true,
    server: false,
    forbid: FORBID,
    ..case("release-boot", "")
};

/// [`RELEASE_BOOT`] with no import disk: `model` comes from Hugging Face over
/// the VM's own network, as for a person whose VM cannot attach one.
pub fn download(model: &Model) -> TestCase {
    let typed = |line: String| -> &'static [&'static str] {
        let key = |c| key(c).expect("a character with no key");
        line.bytes().map(key).collect::<Vec<_>>().leak()
    };
    let mut steps = STEPS.to_vec();
    steps[1].1 = typed(format!("models download {}\n", model.id));
    steps[3] = (DOWNLOADED, typed(format!("models use {}\n", model.id)));
    steps[6].0 = format!("updated: model {} kept", &model.sha256[..12]).leak();
    let mut limits = LIMITS.to_vec();
    limits[1].what = "download, from Enter to its question";
    limits[1].from = Some("kai> models download");
    limits[2] = Limit {
        what: "download, from the Allow to stored and checked",
        to: DOWNLOADED,
        // Down to 0.5 MB/s: the internet's speed is not ours.
        most: Duration::from_secs(model.length / 500_000),
        bytes: model.length,
        ..LIMITS[2]
    };
    if model.id != RELEASE_TEST {
        // The default model's first two answers in CI took 2.6 s and 3.3 s.
        limits[3].most = Duration::from_secs(30);
    }
    let asked = format!("Downloading {}, ", model.id).leak();
    TestCase {
        keys: Box::leak(Box::new(keys(&steps))),
        keys_on: Box::leak(Box::new(lines(&steps))),
        limits: limits.leak(),
        expect: vec![KAI_A_UP, asked, "= = \"milk\""].leak(),
        ..RELEASE_BOOT
    }
}
