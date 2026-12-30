//! M1, the `memory` volume (`kernel/src/memory_volume_tests.rs`): a record
//! forgotten in one boot is purged by the shell's sweep in the next, on the
//! real shell, `fs` and disk, and is then in no snapshot of the volume.
//!
//! kaifs's host tests hold the purge and the hour's retention on a memory
//! disk (`kaifs/tests/agent_volumes.rs`); what only a reboot shows is that
//! the clock `fs` ages the trash by carries across it, so a record forgotten
//! before it is dropped after it, with every snapshot that held it, while
//! the snapshots that never held it are kept. The second boot's firmware
//! date is [`AHEAD`] on: past the forget's 10-minute undo, short of the
//! snapshots' hour, so only the purge can have dropped them. Once it has
//! passed, [`no_snapshot_holds_it`] reads the disk on the host.
//!
//! `mem-volume-all` does the same for forget-all, whose yes is the card's:
//! boot 1 keeps three memories and forgets them all on the card's Allow, and
//! once boot 2 has passed, [`no_snapshot_holds_any`] finds none of the
//! three's words in any tree of the volume.

use super::agent::{DATA, KEEP_RUNNING_MIB};
use super::{TestCase, case};
use kaifs::Fs;
use kaifs::dev::BlockDev;
use kaifs::items::K_INODE;
use kaifs::tree::Key;
use kaifs::vol::MEMORY;
use std::path::Path;
use std::time::Duration;

/// Memory 1's words, forgotten in boot 1 (`memory_volume_tests::FORGOTTEN`).
const FORGOTTEN: &str = "I use metric units";
/// Memory 2's words, kept (`memory_volume_tests::KEPT`).
const KEPT: &str = "my sister is Ana";
/// The forget-all case's three memories' words
/// (`memory_volume_tests::ALL`).
const ALL_WORDS: [&str; 3] = [FORGOTTEN, KEPT, "my bike is blue"];
/// How far boot 2's date is past boot 1's: over the 10 minutes after which
/// the sweep drops a forgotten memory, under the hour `memory`'s undo
/// snapshots live (`kaifs::vol::MEMORY_UNDO_LIFE`).
const AHEAD: Duration = Duration::from_secs(30 * 60);

/// Boot 2: the sweep has dropped memory 1, and nothing brings it back.
const AFTER: TestCase = TestCase {
    expect: &[
        "mem-volume: after the reboot, memory_list shows memory 2 alone",
        "mem-volume: undo after the reboot brought back no forgotten memory",
    ],
    data: Some(DATA),
    memory_mib: Some(KEEP_RUNNING_MIB),
    rtc_ahead: Some(AHEAD),
    data_check: Some(no_snapshot_holds_it),
    min_timeout: Some(Duration::from_secs(300)),
    ..case("mem-volume (boot 2)", "test=mem-volume after")
};

/// Boot 2 of `mem-volume-all`: the sweep has dropped all three, and nothing
/// brings one back.
const ALL_AFTER: TestCase = TestCase {
    expect: &[
        "mem-volume-all: after the reboot, memory_list shows no memory",
        "mem-volume-all: undo after the reboot brought back none of the 3 memories",
    ],
    data: Some(DATA),
    memory_mib: Some(KEEP_RUNNING_MIB),
    rtc_ahead: Some(AHEAD),
    data_check: Some(no_snapshot_holds_any),
    min_timeout: Some(Duration::from_secs(300)),
    ..case("mem-volume-all (boot 2)", "test=mem-volume all after")
};

pub(super) const CASES: &[TestCase] = &[
    TestCase {
        expect: &[
            "mem-volume: the person's lines kept memories 1 and 2",
            "mem-volume: memory_forget trashed memory 1, and memory 2 stays",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(300)),
        then: Some(&AFTER),
        ..case("mem-volume", "test=mem-volume")
    },
    // Boot 1 of `mem-volume-all`: three memories kept, and forget-all, typed
    // in the Terminal, forgets them all on the card's Allow.
    TestCase {
        expect: &[
            "mem-volume-all: the person's lines kept memories 1, 2 and 3",
            "mem-volume-all: forget-all asked on the card to forget all 3 memories",
            "mem-volume-all: the card's Allow forgot all 3 memories, and the list is empty",
        ],
        data: Some(DATA),
        memory_mib: Some(KEEP_RUNNING_MIB),
        min_timeout: Some(Duration::from_secs(300)),
        then: Some(&ALL_AFTER),
        ..case("mem-volume-all", "test=mem-volume all")
    },
];

/// The disk after boot 2: no tree of the `memory` volume, the live one (its
/// trash included) or any snapshot's, holds a file with memory 1's words; the
/// live tree holds memory 2's; and some snapshot is kept, so the drop was the
/// purge's and not the hour's.
fn no_snapshot_holds_it(image: &Path) -> Result<(), String> {
    let snaps = none_holds(image, &[FORGOTTEN], Some(KEPT))?;
    println!(
        "xtask: mem-volume: no tree of the memory volume holds memory 1, {snaps} snapshots kept"
    );
    Ok(())
}

/// The disk after `mem-volume-all`'s boot 2: no tree of the `memory` volume,
/// live or any snapshot's, holds any of the three memories' words, and some
/// snapshot is kept, as [`no_snapshot_holds_it`].
fn no_snapshot_holds_any(image: &Path) -> Result<(), String> {
    let snaps = none_holds(image, &ALL_WORDS, None)?;
    println!(
        "xtask: mem-volume-all: no tree of the memory volume holds any of the 3 memories, {snaps} snapshots kept"
    );
    Ok(())
}

/// No tree of `image`'s `memory` volume, live or any snapshot's, holds a file
/// with any of `gone`; the live tree holds `kept`; and some snapshot is kept:
/// how many.
fn none_holds(image: &Path, gone: &[&str], kept: Option<&str>) -> Result<usize, String> {
    let holds = |texts: &[String]| texts.iter().any(|t| gone.iter().any(|g| t.contains(g)));
    let mut fs = crate::fs_tool::ops::open(image, false)?;
    fs.set_volume(MEMORY)
        .map_err(|e| format!("memory: {e:?}"))?;
    let live = texts(&mut fs, None)?;
    if holds(&live) {
        return Err("FAIL: the memory volume's live tree still holds a forgotten memory".into());
    }
    if kept.is_some_and(|kept| !live.iter().any(|t| t.contains(kept))) {
        return Err("FAIL: the memory volume's live tree lost the kept memory".into());
    }
    let snaps: Vec<u64> = fs.snapshots().keys().copied().collect();
    if snaps.is_empty() {
        return Err(
            "FAIL: no snapshot of the memory volume was kept, so the hour may have dropped them"
                .into(),
        );
    }
    for snap in &snaps {
        if holds(&texts(&mut fs, Some(*snap))?) {
            return Err(format!(
                "FAIL: memory snapshot {snap} still holds a forgotten memory"
            ));
        }
    }
    Ok(snaps.len())
}

/// Every file's text in the live tree (`None`) or snapshot `snap`; folders
/// are passed over.
fn texts<D: BlockDev>(fs: &mut Fs<D>, snap: Option<u64>) -> Result<Vec<String>, String> {
    let fail = |e| format!("memory: {e:?}");
    let mut inodes = Vec::new();
    let mut visit = |key: &Key, _: &[u8]| {
        if key.kind == K_INODE {
            inodes.push(key.oid);
        }
        true
    };
    match snap {
        None => fs.scan_raw(&Key::MIN, &mut visit).map_err(fail)?,
        Some(id) => {
            let root = fs.snapshots()[&id].root;
            fs.scan_tree(&root, &Key::MIN, &mut visit).map_err(fail)?;
        }
    }
    let mut texts = Vec::new();
    for ino in inodes {
        let read = match snap {
            None => fs.read_file(ino),
            Some(id) => fs.read_version(id, ino, 0, 1 << 20),
        };
        match read {
            Ok(bytes) => texts.push(String::from_utf8_lossy(&bytes).into_owned()),
            Err(kaifs::Error::IsDir) => {}
            Err(e) => return Err(fail(e)),
        }
    }
    Ok(texts)
}
