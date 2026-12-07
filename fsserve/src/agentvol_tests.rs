//! ADR 0013's `memory` and `index` volumes through `fs`: a disk gains both at
//! start, once. Only the shell reaches `memory`: `fs` mints its root for a
//! `MemoryRoot` asked on the `/system/state` `Dir` by the caller named
//! `shell`, and that root reaches its own volume alone. No agent, app or other
//! caller reaches it, whatever badge it holds. `index` is reached through the
//! fixed `INDEX_ROOT` alone, which only the `index` agent's `dir=index`
//! grants; the embedder's folder, read only, through `MODELS_EMBEDDER`. A
//! purge, on `memory` alone, drops the snapshots that still hold a forgotten
//! record.

use super::tests::{ALICE, BLOCKS, BOB, Client};
use super::*;
use fsproto::{decode_reply, encode_request};
use kaifs::MemDisk;
use kaifs::vol::{AGENT_VOLUMES, INDEX};

/// The shell's pid in these tests.
const SHELL: u64 = 3;
/// A built-in agent's process (`goals`).
const AGENT: u64 = 9;
/// The `index` agent's process.
const INDEXER: u64 = 11;

/// SHELL runs as `shell`, AGENT as `goals`, ALICE as `notes-window` and BOB
/// as `kai`, the shell's agent name, which is not its process's; no one else
/// has a name.
fn names(pid: u64, out: &mut [u8; kabi::MAX_NAME]) -> Option<usize> {
    let name: &[u8] = match pid {
        SHELL => b"shell",
        AGENT => b"goals",
        INDEXER => b"index",
        ALICE => b"notes-window",
        BOB => b"kai",
        _ => return None,
    };
    out[..name.len()].copy_from_slice(name);
    Some(name.len())
}

fn start(disk: &mut MemDisk) -> Client<'_> {
    let (mut c, _) = Client::start(disk);
    c.server.set_name_of(names);
    c
}

/// `caller`'s MemoryRoot on `badge`.
fn ask_root(c: &mut Client, caller: u64, badge: u64) -> (Reply, Option<Mint>) {
    c.call(caller, badge, DIR_RIGHTS, Request::MemoryRoot)
}

/// The shell's memory root, through its `/system/state`.
fn root(c: &mut Client) -> Mint {
    match ask_root(c, SHELL, SYSTEM_STATE) {
        (Reply::Opened(..), Some(mint)) => mint,
        other => panic!("{other:?}"),
    }
}

fn shell(c: &mut Client, badge: u64, request: Request) -> Reply {
    c.call(SHELL, badge, DIR_RIGHTS, request).0
}

/// The shell's new file `name` beneath `dir`.
fn create(c: &mut Client, dir: u64, name: &str) -> Mint {
    let request = Request::Open {
        path: name.into(),
        rights: DIR_RIGHTS.bits(),
        how: How::CreateFile,
    };
    match c.call(SHELL, dir, DIR_RIGHTS, request) {
        (Reply::Opened(..), Some(mint)) => mint,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_disk_gains_memory_and_index_at_start_and_only_the_shell_reaches_memory() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let volumes = c.server.fs().volumes();
    for (id, name) in AGENT_VOLUMES {
        assert!(volumes.contains(&(id, name.into())), "{name}");
    }
    assert_eq!(u64::from(MEMORY), kaifs::vol::MEMORY);
    // The shell's root, asked on its `/system/state`: a `Dir` in `memory`,
    // with no more rights than the state handle had.
    let root = root(&mut c);
    let parsed = Badge::parse(root.badge);
    assert_eq!(
        (parsed.volume, parsed.file, parsed.object),
        (MEMORY, false, kaifs::ROOT)
    );
    assert_eq!(root.rights, DIR_RIGHTS | BASE);
    let narrow = Rights::READ | Rights::ENUMERATE;
    let (_, read_only) = c.call(SHELL, SYSTEM_STATE, narrow, Request::MemoryRoot);
    assert_eq!(read_only.unwrap().rights, narrow | BASE);
    let record = create(&mut c, root.badge, "memories");
    let write = Request::Write {
        off: 0,
        data: b"metric units".to_vec(),
    };
    assert_eq!(
        c.call(SHELL, record.badge, record.rights, write).0,
        Reply::Done
    );
    // Every other caller, an agent's process among them, finds nothing
    // through the shell's memory handles, with any rights.
    let read = || Request::Read { off: 0, len: 64 };
    for caller in [AGENT, ALICE, BOB, 0, 42] {
        for (badge, request) in [
            (root.badge, Request::Stat),
            (
                root.badge,
                Request::List {
                    after: None,
                    max: 8,
                },
            ),
            (root.badge, Request::MemoryRoot),
            (root.badge, Request::Purge { object: 1 }),
            (record.badge, read()),
            (record.badge, Request::Stat),
        ] {
            let reply = c.call(caller, badge, DIR_RIGHTS, request).0;
            assert_eq!(reply, Reply::Failed(Error::NotFound), "caller {caller}");
        }
    }
    // A restart finds them and adds nothing, and serves the same badges.
    // (Its commit of the skipped id counters, #1137, moves the generation,
    // so the volumes are compared.)
    drop(c);
    let mut c = start(&mut disk);
    assert_eq!(c.server.fs().volumes(), volumes);
    let reply = c.call(SHELL, record.badge, record.rights, read()).0;
    assert_eq!(reply, Reply::Data(b"metric units".to_vec()));
}

/// The root is minted on `/system/state` alone, the `state` capability's
/// `Dir`, and to the shell alone: the shell asking on any other handle is
/// refused, and so is any other caller holding the state badge.
#[test]
fn the_memory_root_is_minted_only_on_the_state_dir_and_only_to_the_shell() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let folder = c.open("notes", How::Mkdir).unwrap();
    let file = c.open("a.txt", How::CreateFile).unwrap();
    let models = kabi::fs::MODELS_ROOT;
    for badge in [
        HOME_USER,
        folder.badge,
        file.badge,
        models,
        SYSTEM_PKG,
        SYSTEM_TRUST,
        SYSTEM_UPDATES,
        SYSTEM_APPS,
        SYSTEM_SETTINGS,
        SYSTEM_RESTART,
    ] {
        let (reply, mint) = ask_root(&mut c, SHELL, badge);
        assert!(mint.is_none(), "{badge:#x}");
        assert_eq!(reply, Reply::Failed(Error::Permission), "{badge:#x}");
    }
    for caller in [AGENT, ALICE, BOB, 0, 42] {
        let (reply, mint) = ask_root(&mut c, caller, SYSTEM_STATE);
        assert_eq!(reply, Reply::Failed(Error::Permission), "caller {caller}");
        assert!(mint.is_none());
    }
    // A `/system/state` handle `fs` minted beneath it, asked by the shell, is
    // not the state capability's `Dir` either.
    let open = Request::Open {
        path: "restart".into(),
        rights: DIR_RIGHTS.bits(),
        how: How::Existing,
    };
    let (_, inner) = c.call(SHELL, SYSTEM_STATE, DIR_RIGHTS, open);
    let (reply, mint) = ask_root(&mut c, SHELL, inner.unwrap().badge);
    assert_eq!(reply, Reply::Failed(Error::Permission));
    assert!(mint.is_none());
}

/// The root reaches the `memory` volume alone: no path climbs out of it, and
/// nothing renames out of it into `/system/state` or `/home/user`.
#[test]
fn the_memory_root_never_walks_out_of_its_volume() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let root = root(&mut c);
    create(&mut c, root.badge, "kept");
    for path in [
        "..",
        "../restart",
        "a/../..",
        "/system/state",
        "/",
        "../../home",
    ] {
        for how in [How::Existing, How::CreateFile, How::Mkdir] {
            let request = Request::Open {
                path: path.into(),
                rights: DIR_RIGHTS.bits(),
                how,
            };
            let (reply, mint) = c.call(SHELL, root.badge, DIR_RIGHTS, request);
            assert!(mint.is_none(), "{path}: {reply:?}");
        }
    }
    for into in [SYSTEM_STATE, HOME_USER] {
        let bytes = encode_request(&Request::Rename {
            from: "kept".into(),
            to: "kept".into(),
        });
        let call = Call {
            caller: SHELL,
            badge: root.badge,
            rights: DIR_RIGHTS,
            request: &bytes,
            now: 1_000_000,
        };
        let reply = decode_reply(&c.server.call_into(&call, Ok((into, DIR_RIGHTS))).reply);
        assert_eq!(reply.unwrap(), Reply::Failed(Error::Invalid), "{into:#x}");
    }
    // The record is where it was, and nothing landed in `/system/state`.
    let stat = |c: &mut Client, dir, name: &str| {
        let request = Request::Open {
            path: name.into(),
            rights: Rights::READ.bits(),
            how: How::Existing,
        };
        c.call(SHELL, dir, DIR_RIGHTS, request).1.is_some()
    };
    assert!(stat(&mut c, root.badge, "kept"));
    assert!(!stat(&mut c, SYSTEM_STATE, "kept"));
    // `/system/state`'s folders and `/home/user` are not beneath it: the two
    // roots are both object 1, so a name only the other volume holds tells
    // them apart.
    for name in ["state", "pkg", "apps", "settings", "user", "restart"] {
        let request = Request::Open {
            path: name.into(),
            rights: Rights::READ.bits(),
            how: How::Existing,
        };
        let (reply, mint) = c.call(SHELL, root.badge, DIR_RIGHTS, request);
        assert_eq!(reply, Reply::Failed(Error::NotFound), "{name}");
        assert!(mint.is_none());
    }
}

/// The ids of volume `volume`'s snapshots.
fn snapshot_ids(c: &mut Client, volume: u64) -> Vec<u64> {
    let fs = c.server.fs();
    let active = fs.volume();
    fs.set_volume(volume).unwrap();
    let ids = fs.snapshots().keys().copied().collect();
    fs.set_volume(active).unwrap();
    ids
}

/// Every volume's snapshot ids but `memory`'s.
fn other_snapshots(c: &mut Client) -> Vec<Vec<u64>> {
    [SYSTEM, HOME, MODELS]
        .map(|volume| snapshot_ids(c, volume.into()))
        .to_vec()
}

/// The shell's action `action` on the memory root, `change` in it.
fn action(c: &mut Client, root: u64, action: u64, change: impl FnOnce(&mut Client)) {
    assert_eq!(shell(c, root, Request::Begin { action }), Reply::Done);
    change(c);
    let reply = shell(c, root, Request::Commit);
    assert!(matches!(reply, Reply::Committed { .. }), "{reply:?}");
}

/// Memory as the purge tests leave it, each action's undo snapshot the tree
/// before it (kaifs's `txn.rs`): action 1 makes `kept` (its snapshot holds
/// neither record), action 2 makes `forgotten` (holds `kept` alone), action
/// 3 trashes `forgotten` (holds both). A home action leaves a snapshot of
/// another volume. The root's badge, `kept`'s and `forgotten`'s, and the
/// three memory snapshots in order.
fn three_snapshots(c: &mut Client) -> (u64, Mint, Mint, [u64; 3]) {
    let root = root(c).badge;
    let mut kept = None;
    let mut forgotten = None;
    let mut ids = Vec::new();
    action(c, root, 1, |c| kept = Some(create(c, root, "kept")));
    ids.push(snapshot_ids(c, MEMORY.into()));
    action(c, root, 2, |c| {
        forgotten = Some(create(c, root, "forgotten"))
    });
    ids.push(snapshot_ids(c, MEMORY.into()));
    action(c, root, 3, |c| {
        let trash = Request::Trash {
            name: "forgotten".into(),
        };
        assert_eq!(shell(c, root, trash), Reply::Done);
    });
    ids.push(snapshot_ids(c, MEMORY.into()));
    // One new snapshot an action, and only of `memory`.
    assert_eq!(ids.iter().map(Vec::len).collect::<Vec<_>>(), [1, 2, 3]);
    let ids = [ids[0][0], ids[1][1], ids[2][2]];
    assert_eq!(c.home(Request::Begin { action: 4 }).0, Reply::Done);
    c.open("home.txt", How::CreateFile).unwrap();
    assert!(matches!(c.home(Request::Commit).0, Reply::Committed { .. }));
    (root, kept.unwrap(), forgotten.unwrap(), ids)
}

/// The root, a kept record and a record still in the trash are refused, and
/// drop nothing: every snapshot holds the root, and a live record's snapshots
/// are other records' open undo windows too.
#[test]
fn a_purge_of_the_root_or_a_live_record_is_refused_and_drops_nothing() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let (root, kept, forgotten, ids) = three_snapshots(&mut c);
    let others = other_snapshots(&mut c);
    assert!(others.iter().any(|ids| !ids.is_empty()));
    let objects = [
        kaifs::ROOT,
        Badge::parse(kept.badge).object,
        Badge::parse(forgotten.badge).object,
    ];
    for object in objects {
        for badge in [root, kept.badge] {
            let reply = shell(&mut c, badge, Request::Purge { object });
            assert_eq!(reply, Reply::Failed(Error::Invalid), "object {object}");
        }
    }
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), ids);
    assert_eq!(other_snapshots(&mut c), others);
}

#[test]
fn a_purge_drops_the_memory_snapshots_holding_a_record_and_nothing_else() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let (root, kept, forgotten, [none, kept_only, both]) = three_snapshots(&mut c);
    // Forgotten for good: out of the trash, so out of the live tree. An
    // emptied trash takes no undo snapshot.
    let reply = shell(&mut c, root, Request::EmptyTrash);
    assert_eq!(reply, Reply::Emptied { count: 1 });
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), [none, kept_only, both]);
    let others = other_snapshots(&mut c);
    let purge = Request::Purge {
        object: Badge::parse(forgotten.badge).object,
    };
    // Refused inside an action, the shell's own or another caller's.
    assert_eq!(
        shell(&mut c, root, Request::Begin { action: 5 }),
        Reply::Done
    );
    let reply = shell(&mut c, root, purge.clone());
    assert_eq!(reply, Reply::Failed(Error::Invalid));
    assert_eq!(shell(&mut c, root, Request::Abort), Reply::Done);
    assert_eq!(c.home(Request::Begin { action: 6 }).0, Reply::Done);
    let reply = shell(&mut c, root, purge.clone());
    assert_eq!(reply, Reply::Failed(Error::Busy));
    assert_eq!(c.home(Request::Abort).0, Reply::Done);
    // Refused without DELETE, and on any other volume, the shell's own
    // `/home/user` and `/system/state` too: nothing else's snapshots go.
    let no_delete = DIR_RIGHTS.difference(Rights::DELETE);
    let reply = c.call(SHELL, root, no_delete, purge.clone()).0;
    assert_eq!(reply, Reply::Failed(Error::Permission));
    for badge in [HOME_USER, SYSTEM_STATE, kabi::fs::MODELS_ROOT] {
        for caller in [SHELL, ALICE] {
            let reply = c.call(caller, badge, DIR_RIGHTS, purge.clone()).0;
            assert_eq!(reply, Reply::Failed(Error::Permission), "{badge:#x}");
        }
    }
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), [none, kept_only, both]);
    // The shell's purge drops the one snapshot that holds the record, keeps
    // the two that do not, and commits: a restart finds the same.
    let reply = shell(&mut c, kept.badge, purge.clone());
    assert_eq!(reply, Reply::Emptied { count: 1 });
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), [none, kept_only]);
    assert_eq!(other_snapshots(&mut c), others);
    assert_eq!(shell(&mut c, root, purge), Reply::Emptied { count: 0 });
    drop(c);
    let mut c = start(&mut disk);
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), [none, kept_only]);
    assert_eq!(other_snapshots(&mut c), others);
    // The kept record reads as it was.
    let reply = c.call(SHELL, kept.badge, kept.rights, Request::Stat).0;
    assert!(matches!(reply, Reply::Stat(_)));
}

/// The ids of the items in the trash beneath `dir`, by path.
fn trashed(c: &mut Client, dir: u64) -> Vec<(String, u64)> {
    match shell(c, dir, Request::TrashList { after: None }) {
        Reply::Trash { items, .. } => items.into_iter().map(|i| (i.path, i.id)).collect(),
        other => panic!("{other:?}"),
    }
}

/// Forgetting a memory is a trash, whose restore is its undo; once that has
/// passed, TrashDrop takes that one item for good and purges the snapshots
/// holding it. The other forgotten memory keeps its restore and the
/// snapshots that do not hold the dropped one stay. Action 1 makes `b` (its
/// snapshot holds neither), 2 makes `a` (holds `b`), 3 trashes `a` and 4
/// trashes `b` (both hold both: a trashed item is still in the live tree).
#[test]
fn a_trash_drop_takes_one_forgotten_memory_and_its_snapshots_alone() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let root = root(&mut c).badge;
    let mut a = None;
    action(&mut c, root, 1, |c| {
        create(c, root, "b");
    });
    action(&mut c, root, 2, |c| a = Some(create(c, root, "a")));
    for (n, name) in [(3, "a"), (4, "b")] {
        action(&mut c, root, n, |c| {
            let trash = Request::Trash { name: name.into() };
            assert_eq!(shell(c, root, trash), Reply::Done);
        });
    }
    let ids = snapshot_ids(&mut c, MEMORY.into());
    assert_eq!(ids.len(), 4);
    // A home file in its trash, and a home snapshot.
    assert_eq!(c.home(Request::Begin { action: 5 }).0, Reply::Done);
    c.open("home.txt", How::CreateFile).unwrap();
    assert!(matches!(c.home(Request::Commit).0, Reply::Committed { .. }));
    let trash = Request::Trash {
        name: "home.txt".into(),
    };
    assert_eq!(c.home(trash).0, Reply::Done);
    let others = other_snapshots(&mut c);
    let items = trashed(&mut c, root);
    let paths: Vec<&str> = items.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, ["a", "b"]);
    let (a_id, b_id) = (items[0].1, items[1].1);
    let take = |id| Request::TrashDrop { id };

    // Refused: another volume (its own item's id too), no DELETE, inside an
    // action, a caller that is not the shell, an id not in this trash or not
    // beneath this Dir. Nothing goes.
    let home_items = trashed(&mut c, HOME_USER);
    assert_eq!(home_items.len(), 1);
    for (badge, id) in [
        (HOME_USER, home_items[0].1),
        (HOME_USER, a_id),
        (SYSTEM_STATE, a_id),
    ] {
        let reply = c.call(SHELL, badge, DIR_RIGHTS, take(id)).0;
        assert_eq!(reply, Reply::Failed(Error::Permission), "{badge:#x}");
    }
    let no_delete = DIR_RIGHTS.difference(Rights::DELETE);
    let reply = c.call(SHELL, root, no_delete, take(a_id)).0;
    assert_eq!(reply, Reply::Failed(Error::Permission));
    assert_eq!(
        shell(&mut c, root, Request::Begin { action: 6 }),
        Reply::Done
    );
    assert_eq!(
        shell(&mut c, root, take(a_id)),
        Reply::Failed(Error::Invalid)
    );
    assert_eq!(shell(&mut c, root, Request::Abort), Reply::Done);
    for caller in [AGENT, ALICE, BOB, 42] {
        let reply = c.call(caller, root, DIR_RIGHTS, take(a_id)).0;
        assert_eq!(reply, Reply::Failed(Error::NotFound), "caller {caller}");
    }
    let sub = {
        let request = Request::Open {
            path: "sub".into(),
            rights: DIR_RIGHTS.bits(),
            how: How::Mkdir,
        };
        c.call(SHELL, root, DIR_RIGHTS, request).1.unwrap().badge
    };
    for (badge, id) in [
        (root, u64::MAX),
        (root, 0),
        (root, home_items[0].1),
        (sub, a_id),
    ] {
        let reply = shell(&mut c, badge, take(id));
        assert_eq!(reply, Reply::Failed(Error::NotFound), "{id}");
    }
    assert_eq!(trashed(&mut c, root), items);
    assert_eq!(trashed(&mut c, HOME_USER), home_items);
    // A trashed folder is refused: a purge takes only the item's own object.
    let trash_sub = Request::Trash { name: "sub".into() };
    assert_eq!(shell(&mut c, root, trash_sub), Reply::Done);
    let folder = trashed(&mut c, root);
    let (path, sub_id) = folder.last().unwrap().clone();
    assert_eq!(path, "sub");
    let reply = shell(&mut c, root, take(sub_id));
    assert_eq!(reply, Reply::Failed(Error::Invalid));
    assert_eq!(trashed(&mut c, root), folder);
    let restore = Request::TrashRestore { path: "sub".into() };
    assert_eq!(shell(&mut c, root, restore), Reply::Done);
    assert_eq!(trashed(&mut c, root), items);

    // `a` goes, with the two snapshots that hold it, in one commit.
    let memory = snapshot_ids(&mut c, MEMORY.into());
    let reply = shell(&mut c, root, take(a_id));
    assert_eq!(reply, Reply::Emptied { count: 2 });
    let kept = [ids[0], ids[1]];
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), kept);
    assert!(memory.len() > kept.len());
    assert_eq!(other_snapshots(&mut c), others);
    assert_eq!(trashed(&mut c, root), [("b".into(), b_id)]);
    assert_eq!(
        shell(&mut c, root, take(a_id)),
        Reply::Failed(Error::NotFound)
    );
    let gone = Badge::parse(a.unwrap().badge).object;
    let reply = shell(&mut c, root, Request::Purge { object: gone });
    assert_eq!(reply, Reply::Emptied { count: 0 });
    // After a restart: the same, and `b`'s undo still brings it back.
    drop(c);
    let mut c = start(&mut disk);
    let root = self::root(&mut c).badge;
    assert_eq!(snapshot_ids(&mut c, MEMORY.into()), kept);
    assert_eq!(other_snapshots(&mut c), others);
    assert_eq!(trashed(&mut c, root), [("b".into(), b_id)]);
    let restore = Request::TrashRestore { path: "b".into() };
    assert_eq!(shell(&mut c, root, restore), Reply::Done);
    let open = Request::Open {
        path: "b".into(),
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    assert!(matches!(shell(&mut c, root, open), Reply::Opened(..)));
    assert_eq!(trashed(&mut c, HOME_USER), home_items);
}

/// The index agent's two grants: `INDEX_ROOT`, the `index` volume's root,
/// where a file it keeps lands in `index` alone, never in the home folder; and
/// `MODELS_EMBEDDER`, the `models` volume's `/embedder`, which finds nothing
/// until the folder is made (after `fs` started too), then reads and lists it
/// and refuses every change, whatever rights the handle claims. Neither
/// climbs out of its folder, and the memory root stays the shell's.
#[test]
fn the_index_agent_keeps_its_index_and_only_reads_its_embedder() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let parsed = Badge::parse(INDEX_ROOT);
    assert_eq!((u64::from(parsed.volume), parsed.object), (INDEX, 0));
    let open = |path: &str, how| Request::Open {
        path: path.into(),
        rights: DIR_RIGHTS.bits(),
        how,
    };
    let file = match c.call(
        INDEXER,
        INDEX_ROOT,
        DIR_RIGHTS,
        open("kai-index", How::CreateFile),
    ) {
        (Reply::Opened(..), Some(mint)) => mint,
        other => panic!("{other:?}"),
    };
    assert_eq!(u64::from(Badge::parse(file.badge).volume), INDEX);
    let write = Request::Write {
        off: 0,
        data: b"kai-index 1\n".to_vec(),
    };
    assert_eq!(
        c.call(INDEXER, file.badge, file.rights, write).0,
        Reply::Done
    );
    let read = || Request::Read { off: 0, len: 64 };
    let data = c.call(INDEXER, file.badge, file.rights, read()).0;
    assert_eq!(data, Reply::Data(b"kai-index 1\n".to_vec()));
    assert!(c.open("kai-index", How::Existing).is_err());
    let climb = c.call(
        INDEXER,
        INDEX_ROOT,
        DIR_RIGHTS,
        open("../user", How::Existing),
    );
    assert!(matches!(climb.0, Reply::Failed(_)) && climb.1.is_none());

    // No `/embedder` yet: nothing. Made later, in `models` (as an import
    // would), it is found, read only.
    let stat = c
        .call(INDEXER, MODELS_EMBEDDER, DIR_RIGHTS, Request::Stat)
        .0;
    assert_eq!(stat, Reply::Failed(Error::NotFound));
    let fs = c.server.fs();
    fs.set_volume(MODELS.into()).unwrap();
    let folder = fs.mkdir(kaifs::ROOT, "embedder").unwrap();
    let model = fs.create(folder, "model.gguf").unwrap();
    fs.write_file(model, b"GGUF").unwrap();
    fs.commit().unwrap();
    let read_only = Request::Open {
        path: "model.gguf".into(),
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    // Asking for more than reading is refused.
    let reply = c.call(
        INDEXER,
        MODELS_EMBEDDER,
        DIR_RIGHTS,
        open("model.gguf", How::Existing),
    );
    assert_eq!(reply, (Reply::Failed(Error::Permission), None));
    let reply = c.call(INDEXER, MODELS_EMBEDDER, DIR_RIGHTS, read_only);
    let model = match reply {
        (Reply::Opened(..), Some(mint)) => mint,
        other => panic!("{other:?}"),
    };
    assert!(!model.rights.contains(Rights::WRITE));
    let data = c.call(INDEXER, model.badge, DIR_RIGHTS, read()).0;
    assert_eq!(data, Reply::Data(b"GGUF".to_vec()));
    let write = Request::Write {
        off: 0,
        data: b"evil".to_vec(),
    };
    let reply = c.call(INDEXER, model.badge, model.rights, write).0;
    assert!(matches!(reply, Reply::Failed(_)), "{reply:?}");
    for how in [How::CreateFile, How::Mkdir] {
        let reply = c.call(INDEXER, MODELS_EMBEDDER, DIR_RIGHTS, open("more", how));
        assert!(matches!(reply.0, Reply::Failed(_)) && reply.1.is_none());
    }
    let climb = c.call(
        INDEXER,
        MODELS_EMBEDDER,
        DIR_RIGHTS,
        open("..", How::Existing),
    );
    assert!(matches!(climb.0, Reply::Failed(_)) && climb.1.is_none());

    let (reply, mint) = ask_root(&mut c, INDEXER, SYSTEM_STATE);
    assert_eq!((reply, mint), (Reply::Failed(Error::Permission), None));
    let memory = root(&mut c);
    let reply = c.call(INDEXER, memory.badge, DIR_RIGHTS, Request::Stat).0;
    assert_eq!(reply, Reply::Failed(Error::NotFound));
}

/// How the `index` agent rewrites its index without holding an action open
/// while the bytes are written (`search`'s store): into one of two scratch
/// names, each write its own commit, then one action that only renames, the
/// index's name taken by the scratch file and the old index left under the
/// free one.
#[test]
fn the_index_is_rewritten_beside_itself_and_swapped_in_by_renames() {
    let mut disk = MemDisk::new(BLOCKS);
    let mut c = start(&mut disk);
    let on_root = |c: &mut Client, request| c.call(INDEXER, INDEX_ROOT, DIR_RIGHTS, request).0;
    let file = |c: &mut Client, name: &str, how| {
        let open = Request::Open {
            path: name.into(),
            rights: DIR_RIGHTS.bits(),
            how,
        };
        match c.call(INDEXER, INDEX_ROOT, DIR_RIGHTS, open) {
            (Reply::Opened(..), Some(mint)) => mint,
            other => panic!("{name}: {other:?}"),
        }
    };
    let write = |c: &mut Client, name: &str, off: u64, data: &[u8]| {
        // As the store opens a scratch file: the one there, else a new one.
        let open = Request::Open {
            path: name.into(),
            rights: DIR_RIGHTS.bits(),
            how: How::Existing,
        };
        let mint = match c.call(INDEXER, INDEX_ROOT, DIR_RIGHTS, open) {
            (Reply::Opened(..), Some(mint)) => mint,
            _ => file(c, name, How::CreateFile),
        };
        let request = Request::Write {
            off,
            data: data.to_vec(),
        };
        c.call(INDEXER, mint.badge, mint.rights, request).0
    };
    let read = |c: &mut Client, name: &str| {
        let mint = file(c, name, How::Existing);
        let request = Request::Read { off: 0, len: 64 };
        match c.call(INDEXER, mint.badge, mint.rights, request).0 {
            Reply::Data(bytes) => bytes,
            other => panic!("{name}: {other:?}"),
        }
    };
    let rename = |c: &mut Client, from: &str, to: &str| {
        let request = Request::Rename {
            from: from.into(),
            to: to.into(),
        };
        on_root(c, request)
    };
    assert_eq!(write(&mut c, "kai-index", 0, b"old"), Reply::Done);

    // The scratch file is written outside any action: a caller whose own
    // action waits gets in between two of its writes.
    assert_eq!(write(&mut c, "kai-index.a", 0, b"new "), Reply::Done);
    assert_eq!(c.home(Request::Begin { action: 1 }).0, Reply::Done);
    assert_eq!(c.home(Request::Abort).0, Reply::Done);
    assert_eq!(write(&mut c, "kai-index.a", 4, b"index"), Reply::Done);
    assert_eq!(read(&mut c, "kai-index"), b"old");

    // A swap that is dropped leaves the index as it was.
    let begin = Request::Begin { action: 1 };
    assert_eq!(on_root(&mut c, begin.clone()), Reply::Done);
    assert_eq!(rename(&mut c, "kai-index", "kai-index.b"), Reply::Done);
    assert_eq!(on_root(&mut c, Request::Abort), Reply::Done);
    assert_eq!(read(&mut c, "kai-index"), b"old");

    // Swapped in, one action of two renames.
    assert_eq!(on_root(&mut c, Request::Begin { action: 2 }), Reply::Done);
    assert_eq!(rename(&mut c, "kai-index", "kai-index.b"), Reply::Done);
    assert_eq!(rename(&mut c, "kai-index.a", "kai-index"), Reply::Done);
    assert!(matches!(
        on_root(&mut c, Request::Commit),
        Reply::Committed { .. }
    ));
    assert_eq!(read(&mut c, "kai-index"), b"new index");
    assert_eq!(read(&mut c, "kai-index.b"), b"old");
    // `kai-index.a` is the free name now, and a rename onto a name taken is
    // refused, so a store that found both scratch files could not swap.
    let missing = Request::Open {
        path: "kai-index.a".into(),
        rights: DIR_RIGHTS.bits(),
        how: How::Existing,
    };
    assert_eq!(on_root(&mut c, missing), Reply::Failed(Error::NotFound));
    assert_eq!(on_root(&mut c, Request::Begin { action: 3 }), Reply::Done);
    assert_eq!(
        rename(&mut c, "kai-index", "kai-index.b"),
        Reply::Failed(Error::Exists)
    );
    assert_eq!(on_root(&mut c, Request::Abort), Reply::Done);
}
