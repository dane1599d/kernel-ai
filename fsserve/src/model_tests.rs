//! The model store's writes (`models`): a blob streamed in, hashed by `fs`, kept
//! only whole and as named, and the hint written for a sealed blob only.

use crate::tests::{ALICE, BLOCKS, BOB, Client};
use crate::*;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kabi::modelhint::{FNV_ATTR, Hint};
use kaifs::MemDisk;
use sha2::{Digest, Sha256};

/// A model's bytes: GGUF's magic, then filler.
fn model(len: usize) -> Vec<u8> {
    let mut bytes = b"GGUF\x03\0\0\0".to_vec();
    bytes.extend((0..len - 8).map(|i| (i % 253) as u8));
    bytes
}

fn name_of(bytes: &[u8]) -> String {
    let sha: [u8; 32] = Sha256::digest(bytes).into();
    sha.iter().map(|b| format!("{b:02x}")).collect::<String>() + ".gguf"
}

fn store(c: &mut Client<'_>, caller: u64, request: Request) -> Reply {
    c.call(caller, MODELS_ROOT, DIR_RIGHTS, request).0
}

fn fail(reply: Reply) -> Error {
    match reply {
        Reply::Failed(e) => e,
        other => panic!("not a failure: {other:?}"),
    }
}

/// Begins an action, then streams `bytes` as blob `name` in 7 KiB pushes; the
/// finish's reply.
fn import(c: &mut Client<'_>, name: &str, bytes: &[u8]) -> Reply {
    assert_eq!(store(c, ALICE, Request::Begin { action: 1 }), Reply::Done);
    let begin = Request::SealedBegin {
        name: name.into(),
        len: bytes.len() as u64,
    };
    assert_eq!(store(c, ALICE, begin), Reply::Done);
    for piece in bytes.chunks(fsproto::MAX_DATA) {
        let push = Request::SealedPush {
            data: piece.to_vec(),
        };
        assert_eq!(store(c, ALICE, push), Reply::Done);
    }
    store(c, ALICE, Request::SealedFinish)
}

#[test]
fn a_streamed_blob_is_kept_sealed_with_its_fnv() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model((2 << 20) + 4093);
    let name = name_of(&bytes);
    assert_eq!(import(&mut c, &name, &bytes), Reply::Done);
    assert!(matches!(
        store(&mut c, ALICE, Request::Commit),
        Reply::Committed { .. }
    ));
    let sha: [u8; 32] = Sha256::digest(&bytes).into();
    let extents = c.server.model_extents(&sha).unwrap().expect("sealed");
    let blocks: u64 = extents.iter().map(|&(_, n)| n).sum();
    assert_eq!(blocks, (bytes.len() as u64).div_ceil(4096));
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    let ino = fs.lookup(ROOT, &name).unwrap().unwrap().ino;
    let mut fnv = kabi::model::Fnv1a::new();
    fnv.update(&bytes);
    let kept = fs.get_xattr(ino, FNV_ATTR).unwrap().unwrap();
    assert_eq!(kept, fnv.finish().to_le_bytes());
    assert_eq!(fs.read_file(ino).unwrap(), bytes);
}

#[test]
fn a_blob_whose_bytes_are_not_its_name_is_never_kept() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(70_000);
    let liar = name_of(b"some other model");
    assert_eq!(fail(import(&mut c, &liar, &bytes)), Error::Invalid);
    // The failed finish aborted the action: no Commit can keep the file.
    assert_eq!(fail(store(&mut c, ALICE, Request::Commit)), Error::Invalid);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    assert!(fs.lookup(ROOT, &liar).unwrap().is_none());
}

#[test]
fn a_blob_is_written_only_whole_in_its_owners_action_on_the_store() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(20_000);
    let name = name_of(&bytes);
    let begin = |name: &str| Request::SealedBegin {
        name: name.into(),
        len: bytes.len() as u64,
    };
    // Outside an action, and on any other handle, nothing is begun.
    assert_eq!(fail(store(&mut c, ALICE, begin(&name))), Error::Invalid);
    let home = c.call(ALICE, HOME_USER, DIR_RIGHTS, begin(&name)).0;
    assert_eq!(fail(home), Error::Permission);
    let read_only = DIR_RIGHTS.difference(Rights::WRITE);
    let reply = c.call(ALICE, MODELS_ROOT, read_only, begin(&name)).0;
    assert_eq!(fail(reply), Error::Permission);
    // Only a store name: 64 lower-case hex digits and `.gguf`.
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 1 }),
        Reply::Done
    );
    let upper = name.to_uppercase().replace(".GGUF", ".gguf");
    for bad in [
        "../x.gguf",
        "x.gguf",
        name.trim_end_matches(".gguf"),
        &upper,
    ] {
        assert_eq!(
            fail(store(&mut c, ALICE, begin(bad))),
            Error::Invalid,
            "{bad}"
        );
    }
    assert_eq!(store(&mut c, ALICE, begin(&name)), Reply::Done);
    // One blob at a time; another caller's change waits; no commit half way.
    assert_eq!(fail(store(&mut c, ALICE, begin(&name))), Error::Busy);
    let push = Request::SealedPush {
        data: bytes[..100].to_vec(),
    };
    assert_eq!(fail(store(&mut c, BOB, push.clone())), Error::Busy);
    assert_eq!(store(&mut c, ALICE, push), Reply::Done);
    assert_eq!(fail(store(&mut c, ALICE, Request::Commit)), Error::Invalid);
    // Finished short of its length: refused, and the action with it, so
    // nothing of the blob stays.
    let short = store(&mut c, ALICE, Request::SealedFinish);
    assert_ne!(
        short,
        Reply::Done,
        "a blob short of its length is not finished"
    );
    assert_eq!(fail(store(&mut c, ALICE, Request::Commit)), Error::Invalid);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    assert!(fs.lookup(ROOT, &name).unwrap().is_none());
    let push = Request::SealedPush {
        data: bytes[..10].to_vec(),
    };
    assert_eq!(fail(store(&mut c, ALICE, push.clone())), Error::Invalid);
    // Abort drops a blob begun in the action.
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 2 }),
        Reply::Done
    );
    assert_eq!(store(&mut c, ALICE, begin(&name)), Reply::Done);
    assert_eq!(store(&mut c, ALICE, push.clone()), Reply::Done);
    assert_eq!(store(&mut c, ALICE, Request::Abort), Reply::Done);
    assert_eq!(fail(store(&mut c, ALICE, push)), Error::Invalid);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    assert!(fs.lookup(ROOT, &name).unwrap().is_none());
}

#[test]
fn no_commit_makes_a_half_blob_durable() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(20_000);
    let name = name_of(&bytes);
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 1 }),
        Reply::Done
    );
    let begin = Request::SealedBegin {
        name: name.clone(),
        len: bytes.len() as u64,
    };
    assert_eq!(store(&mut c, ALICE, begin), Reply::Done);
    let push = Request::SealedPush {
        data: bytes[..7000].to_vec(),
    };
    assert_eq!(store(&mut c, ALICE, push), Reply::Done);
    // Neither Sync (never in its own action) nor Commit keeps it unfinished.
    assert_eq!(fail(store(&mut c, ALICE, Request::Sync)), Error::Invalid);
    assert_eq!(fail(store(&mut c, ALICE, Request::Commit)), Error::Invalid);
    assert_eq!(store(&mut c, ALICE, Request::Abort), Reply::Done);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    assert!(fs.lookup(ROOT, &name).unwrap().is_none());
}

#[test]
fn the_hint_names_only_a_sealed_blob_and_is_written_outside_an_action() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(30_000);
    let name = name_of(&bytes);
    let hint = |name: Option<&str>| Request::ModelHint {
        name: name.map(String::from),
    };
    // Not a blob of the store yet.
    assert_eq!(
        fail(store(&mut c, ALICE, hint(Some(&name)))),
        Error::Invalid
    );
    assert_eq!(import(&mut c, &name, &bytes), Reply::Done);
    // Never inside an action: the caller's own, or another's.
    assert_eq!(
        fail(store(&mut c, ALICE, hint(Some(&name)))),
        Error::Invalid
    );
    assert_eq!(fail(store(&mut c, BOB, hint(Some(&name)))), Error::Busy);
    assert!(matches!(
        store(&mut c, ALICE, Request::Commit),
        Reply::Committed { .. }
    ));
    let elsewhere = c.call(ALICE, SYSTEM_UPDATES, DIR_RIGHTS, hint(None)).0;
    assert_eq!(fail(elsewhere), Error::Permission);
    assert_eq!(store(&mut c, ALICE, hint(Some(&name))), Reply::Done);
    // What the hint names, read back without writing it.
    let mut want = kabi::model::Fnv1a::new();
    want.update(&bytes);
    let info = Request::ModelInfo { name: name.clone() };
    assert_eq!(
        store(&mut c, BOB, info.clone()),
        Reply::Model {
            len: bytes.len() as u64,
            fnv: want.finish(),
        }
    );
    let read_only = DIR_RIGHTS.difference(Rights::WRITE);
    let reply = c.call(BOB, MODELS_ROOT, read_only, info.clone()).0;
    assert!(matches!(reply, Reply::Model { .. }), "{reply:?}");
    let home = c.call(BOB, HOME_USER, DIR_RIGHTS, info).0;
    assert_eq!(fail(home), Error::Permission);
    let missing = Request::ModelInfo {
        name: name_of(b"missing"),
    };
    assert_eq!(fail(store(&mut c, BOB, missing)), Error::Invalid);
    let mut block = [0u8; kaifs::BLOCK];
    c.server.fs.io.dev.read(0, &mut block).unwrap();
    let mut fnv = kabi::model::Fnv1a::new();
    fnv.update(&bytes);
    assert_eq!(
        Hint::decode(&block[..kabi::modelhint::SIZE]),
        Some(Hint {
            len: bytes.len() as u64,
            fnv: fnv.finish(),
            sha256: Sha256::digest(&bytes).into(),
        })
    );
    // An ordinary file of a store name is not a model.
    let plain = name_of(b"plain");
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    let ino = fs.create(ROOT, &plain).unwrap();
    fs.write_file(ino, b"plain").unwrap();
    fs.commit().unwrap();
    assert_eq!(
        fail(store(&mut c, ALICE, hint(Some(&plain)))),
        Error::Invalid
    );
    // No hint: the next boot maps no model from the store.
    assert_eq!(store(&mut c, ALICE, hint(None)), Reply::Done);
    c.server.fs.io.dev.read(0, &mut block).unwrap();
    assert_eq!(Hint::decode(&block[..kabi::modelhint::SIZE]), None);
    // The filesystem is untouched by the hint: it still mounts and checks.
    assert!(
        c.server
            .model_extents(&Sha256::digest(&bytes).into())
            .unwrap()
            .is_some()
    );
    // Each request takes its volume from its own badge: after the store's
    // calls left `models` selected, `system` and `home` answer as themselves.
    assert_eq!(store(&mut c, ALICE, hint(Some(&name))), Reply::Done);
    let updates = c.call(ALICE, SYSTEM_UPDATES, DIR_RIGHTS, Request::Stat).0;
    assert!(matches!(updates, Reply::Stat(_)), "{updates:?}");
    let listed = |c: &mut Client<'_>, badge| {
        let list = Request::List {
            after: None,
            max: 16,
        };
        match c.call(ALICE, badge, DIR_RIGHTS, list).0 {
            Reply::Listed { names, .. } => names.into_iter().map(|l| l.name).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        }
    };
    let home = listed(&mut c, HOME_USER);
    let models = listed(&mut c, MODELS_ROOT);
    assert!(!home.contains(&name), "{home:?}");
    assert!(
        models.contains(&name) && models.contains(&plain),
        "{models:?}"
    );
}

/// A Write into a sealed blob inside an action is refused at once, as it is
/// outside one, and the action stays open: nothing is left to fail the next
/// request that writes the run out.
#[test]
fn a_write_into_a_sealed_blob_in_an_action_is_refused_at_once() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(20_000);
    let name = name_of(&bytes);
    assert_eq!(import(&mut c, &name, &bytes), Reply::Done);
    let committed = store(&mut c, ALICE, Request::Commit);
    assert!(
        matches!(committed, Reply::Committed { .. }),
        "{committed:?}"
    );
    let open = Request::Open {
        path: name.clone(),
        rights: DIR_RIGHTS.bits(),
        how: How::Existing,
    };
    let (opened, blob) = c.call(ALICE, MODELS_ROOT, DIR_RIGHTS, open);
    assert!(matches!(opened, Reply::Opened(..)), "{opened:?}");
    let blob = blob.expect("a handle");
    let write = |c: &mut Client<'_>| {
        let request = Request::Write {
            off: 0,
            data: alloc::vec![1],
        };
        c.call(ALICE, blob.badge, blob.rights, request).0
    };
    assert_eq!(fail(write(&mut c)), Error::Invalid);
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 2 }),
        Reply::Done
    );
    assert_eq!(fail(write(&mut c)), Error::Invalid);
    let stat = c.call(BOB, HOME_USER, DIR_RIGHTS, Request::Stat).0;
    assert!(matches!(stat, Reply::Stat(_)), "{stat:?}");
    let committed = store(&mut c, ALICE, Request::Commit);
    assert!(
        matches!(committed, Reply::Committed { .. }),
        "{committed:?}"
    );
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    let ino = fs.lookup(ROOT, &name).unwrap().unwrap().ino;
    assert_eq!(fs.read_file(ino).unwrap(), bytes);
}

/// `embedder/<name>`, the store's name for `search`'s embedding model.
fn embedder_name_of(bytes: &[u8]) -> String {
    format!("embedder/{}", name_of(bytes))
}

#[test]
fn an_embedder_is_kept_sealed_in_the_embedder_folder_and_seen_by_the_index_agent() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model((2 << 20) + 4093);
    let name = name_of(&bytes);
    // The folder is made by the action, which commits with the file.
    assert_eq!(c.server.models_embedder(), 0);
    assert_eq!(
        import(&mut c, &embedder_name_of(&bytes), &bytes),
        Reply::Done
    );
    assert!(matches!(
        store(&mut c, ALICE, Request::Commit),
        Reply::Committed { .. }
    ));
    assert_ne!(c.server.models_embedder(), 0);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    // Not a blob of the root: no hint, listing or removal can reach it.
    assert!(fs.lookup(ROOT, &name).unwrap().is_none());
    let folder = fs.lookup(ROOT, "embedder").unwrap().unwrap().ino;
    let ino = fs.lookup(folder, &name).unwrap().unwrap().ino;
    let mut fnv = kabi::model::Fnv1a::new();
    fnv.update(&bytes);
    assert_eq!(
        fs.get_xattr(ino, FNV_ATTR).unwrap().unwrap(),
        fnv.finish().to_le_bytes()
    );
    assert_eq!(fs.read_file(ino).unwrap(), bytes);
    let sha: [u8; 32] = Sha256::digest(&bytes).into();
    assert!(c.server.model_extents(&sha).unwrap().is_none());
    for request in [
        Request::ModelInfo {
            name: embedder_name_of(&bytes),
        },
        Request::ModelHint {
            name: Some(embedder_name_of(&bytes)),
        },
    ] {
        assert_eq!(fail(store(&mut c, ALICE, request)), Error::Invalid);
    }
    // The index agent reads it, by name, through its own badge.
    let open = Request::Open {
        path: name,
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    let reply = c.call(ALICE, MODELS_EMBEDDER, DIR_RIGHTS, open);
    assert!(matches!(reply.0, Reply::Opened(..)), "{reply:?}");
}

#[test]
fn a_second_embedder_goes_in_the_folder_there_already_and_a_liar_is_never_kept() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let one = model(70_000);
    let two = model(80_000);
    for bytes in [&one, &two] {
        assert_eq!(import(&mut c, &embedder_name_of(bytes), bytes), Reply::Done);
        assert!(matches!(
            store(&mut c, ALICE, Request::Commit),
            Reply::Committed { .. }
        ));
    }
    let liar = embedder_name_of(b"some other model");
    assert_eq!(fail(import(&mut c, &liar, &one)), Error::Invalid);
    assert_eq!(fail(store(&mut c, ALICE, Request::Commit)), Error::Invalid);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    let folder = fs.lookup(ROOT, "embedder").unwrap().unwrap().ino;
    assert!(fs.lookup(folder, &name_of(&one)).unwrap().is_some());
    assert!(fs.lookup(folder, &name_of(&two)).unwrap().is_some());
    assert!(
        fs.lookup(folder, &liar["embedder/".len()..])
            .unwrap()
            .is_none()
    );
    // Only a store name inside the folder, with a valid SHA-256 throughout:
    // no other folder, no path, no second level.
    let n = name_of(&one);
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 2 }),
        Reply::Done
    );
    for bad in [
        format!("other/{n}"),
        format!("embedder/embedder/{n}"),
        format!("embedder/../{n}"),
        format!("embedder//{n}"),
        format!("Embedder/{n}"),
        format!("embedder/{}", n.to_uppercase().replace(".GGUF", ".gguf")),
    ] {
        let begin = Request::SealedBegin {
            name: bad.clone(),
            len: 10,
        };
        assert_eq!(fail(store(&mut c, ALICE, begin)), Error::Invalid, "{bad}");
    }
    // A right name works with the action open.
    let fresh = model(90_000);
    let good = Request::SealedBegin {
        name: embedder_name_of(&fresh),
        len: fresh.len() as u64,
    };
    assert_eq!(store(&mut c, ALICE, good), Reply::Done);
}

#[test]
fn an_embedder_is_written_only_by_the_one_that_may_write_a_blob() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(20_000);
    let begin = || Request::SealedBegin {
        name: embedder_name_of(&bytes),
        len: bytes.len() as u64,
    };
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 1 }),
        Reply::Done
    );
    // Search's own handle on `/embedder` is read only, and so is every other
    // route: only the `models` root with WRITE (updated's) begins the file.
    let read_only = DIR_RIGHTS.difference(Rights::WRITE);
    for (badge, rights) in [
        (MODELS_EMBEDDER, DIR_RIGHTS),
        (MODELS_EMBEDDER, Rights::all()),
        (HOME_USER, DIR_RIGHTS),
        (MODELS_ROOT, read_only),
    ] {
        let reply = c.call(ALICE, badge, rights, begin()).0;
        assert_eq!(fail(reply), Error::Permission, "{badge:#x}");
    }
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    assert!(fs.lookup(ROOT, "embedder").unwrap().is_none());
    // Another caller's action holds `fs`: the holder's begin is refused too.
    assert_eq!(fail(store(&mut c, BOB, begin())), Error::Busy);
    assert_eq!(store(&mut c, ALICE, begin()), Reply::Done);
}

#[test]
fn a_failed_import_into_a_fresh_store_leaves_no_embedder_folder() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let bytes = model(70_000);
    let liar = embedder_name_of(b"some other model");
    assert_eq!(fail(import(&mut c, &liar, &bytes)), Error::Invalid);
    assert_eq!(fail(store(&mut c, ALICE, Request::Commit)), Error::Invalid);
    assert_eq!(c.server.models_embedder(), 0);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    assert!(fs.lookup(ROOT, "embedder").unwrap().is_none());
    // An action ended by Abort leaves none either.
    assert_eq!(
        store(&mut c, ALICE, Request::Begin { action: 3 }),
        Reply::Done
    );
    let begin = Request::SealedBegin {
        name: embedder_name_of(&bytes),
        len: bytes.len() as u64,
    };
    assert_eq!(store(&mut c, ALICE, begin), Reply::Done);
    assert_eq!(store(&mut c, ALICE, Request::Abort), Reply::Done);
    assert_eq!(c.server.models_embedder(), 0);
}

#[test]
fn an_embedder_is_removed_by_the_models_holder_alone_and_the_folder_stays() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let blob = model(30_000);
    let embedder = model(40_000);
    let remove = |bytes: &[u8]| Request::SealedRemove {
        name: embedder_name_of(bytes),
    };
    // No folder yet: nothing to remove.
    assert_eq!(
        fail(store(&mut c, ALICE, remove(&embedder))),
        Error::NotFound
    );
    for (name, bytes) in [
        (name_of(&blob), &blob),
        (embedder_name_of(&embedder), &embedder),
    ] {
        assert_eq!(import(&mut c, &name, bytes), Reply::Done);
        assert!(matches!(
            store(&mut c, ALICE, Request::Commit),
            Reply::Committed { .. }
        ));
    }
    // Not by search's read-only badge, nor by any other route.
    for (badge, rights) in [
        (MODELS_EMBEDDER, DIR_RIGHTS),
        (HOME_USER, DIR_RIGHTS),
        (MODELS_ROOT, DIR_RIGHTS.difference(Rights::WRITE)),
    ] {
        let reply = c.call(ALICE, badge, rights, remove(&embedder)).0;
        assert_eq!(fail(reply), Error::Permission, "{badge:#x}");
    }
    // The root's blob is not the embedder's name, and the other way round.
    let wrong = Request::SealedRemove {
        name: name_of(&embedder),
    };
    assert_eq!(fail(store(&mut c, ALICE, wrong)), Error::NotFound);
    assert_eq!(store(&mut c, ALICE, remove(&embedder)), Reply::Done);
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    let folder = fs.lookup(ROOT, "embedder").unwrap().unwrap().ino;
    assert!(fs.lookup(folder, &name_of(&embedder)).unwrap().is_none());
    assert!(fs.lookup(ROOT, &name_of(&blob)).unwrap().is_some());
    assert_eq!(
        fail(store(&mut c, ALICE, remove(&embedder))),
        Error::NotFound
    );
}
