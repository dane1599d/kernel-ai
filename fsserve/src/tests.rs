//! The server over kaifs's in-memory disk: what a client sees through `kai-fs 1`,
//! and what a restarted `fs` serves from the same disk.

use super::*;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use fsproto::{decode_reply, encode_request};
use kaifs::MemDisk;

pub(crate) const BLOCKS: u64 = 16 * 1024;
pub(crate) const ALICE: u64 = 7;
pub(crate) const BOB: u64 = 8;

pub(crate) struct Client<'d> {
    pub(crate) server: Server<&'d mut MemDisk>,
    now: u64,
}

impl<'d> Client<'d> {
    pub(crate) fn start(disk: &'d mut MemDisk) -> (Self, Started) {
        let (server, started) = Server::start(disk, [7; 16]).unwrap();
        (Client { server, now: 0 }, started)
    }

    pub(crate) fn call(
        &mut self,
        caller: u64,
        badge: u64,
        rights: Rights,
        request: Request,
    ) -> (Reply, Option<Mint>) {
        self.now += 1_000;
        let bytes = encode_request(&request);
        let answer = self.server.call(&Call {
            caller,
            badge,
            rights,
            request: &bytes,
            now: self.now,
        });
        (decode_reply(&answer.reply).unwrap(), answer.mint)
    }

    pub(crate) fn home(&mut self, request: Request) -> (Reply, Option<Mint>) {
        self.call(ALICE, HOME_USER, DIR_RIGHTS, request)
    }

    /// Opens `path` under /home/user; the new handle's badge and rights.
    pub(crate) fn open(&mut self, path: &str, how: How) -> Result<Mint, Error> {
        let rights = DIR_RIGHTS.bits();
        match self.home(Request::Open {
            path: path.into(),
            rights,
            how,
        }) {
            (Reply::Opened(..), Some(mint)) => Ok(mint),
            (Reply::Failed(e), None) => Err(e),
            other => panic!("{other:?}"),
        }
    }

    pub(crate) fn write(&mut self, file: &Mint, off: u64, data: &[u8]) -> Reply {
        self.call(
            ALICE,
            file.badge,
            file.rights,
            Request::Write {
                off,
                data: data.to_vec(),
            },
        )
        .0
    }

    fn read(&mut self, file: &Mint) -> Result<Vec<u8>, Error> {
        match self
            .call(
                ALICE,
                file.badge,
                file.rights,
                Request::Read { off: 0, len: 4096 },
            )
            .0
        {
            Reply::Data(data) => Ok(data),
            Reply::Failed(e) => Err(e),
            other => panic!("{other:?}"),
        }
    }
}

fn failed(reply: (Reply, Option<Mint>)) -> Error {
    match reply {
        (Reply::Failed(e), None) => e,
        other => panic!("not a failure: {other:?}"),
    }
}

#[test]
fn a_blank_disk_is_formatted_and_a_file_survives_a_restart_with_its_badge() {
    let mut disk = MemDisk::new(BLOCKS);
    let badge = {
        let (mut c, started) = Client::start(&mut disk);
        assert_eq!(started, Started::Formatted);
        let file = c.open("plan.txt", How::CreateFile).unwrap();
        assert!(file.file);
        assert_eq!(file.rights, FILE_RIGHTS);
        assert_eq!(c.write(&file, 0, b"buy milk"), Reply::Done);
        file.badge
    };
    // A restarted fs: the same disk, nothing kept in memory. The write was
    // answered after its commit, so it is there; the old badge still works.
    let (mut c, started) = Client::start(&mut disk);
    assert!(matches!(started, Started::Mounted { .. }));
    let file = Mint {
        file: true,
        rights: FILE_RIGHTS,
        badge,
    };
    assert_eq!(c.read(&file), Ok(b"buy milk".to_vec()));
    match c
        .home(Request::List {
            after: None,
            max: 8,
        })
        .0
    {
        Reply::Listed { names, more: None } => {
            assert_eq!(names.len(), 1);
            assert_eq!(names[0].name, "plan.txt");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_disk_with_anything_in_a_superblock_slot_is_never_formatted() {
    let mut disk = MemDisk::new(BLOCKS);
    disk.write(BLOCKS - 1, &[1; kaifs::BLOCK]).unwrap();
    assert!(Server::start(&mut disk, [0; 16]).is_err());
}

#[test]
fn a_path_never_leaves_its_dir() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    c.open("notes", How::Mkdir).unwrap();
    c.open("notes/a.txt", How::CreateFile).unwrap();
    for (path, why) in [
        ("..", Error::Invalid),
        ("../user", Error::Invalid),
        ("notes/../../x", Error::Invalid),
        ("/home/user", Error::Invalid),
        ("notes//a.txt", Error::Invalid),
        ("missing/a.txt", Error::NotFound),
        ("notes/a.txt/x", Error::NotDir),
    ] {
        assert_eq!(c.open(path, How::Existing), Err(why), "{path}");
    }
    let a = c.open("notes/./../notes/a.txt", How::Existing).unwrap();
    assert!(a.file);
    let here = c.open("notes/..", How::Existing).unwrap();
    assert!(!here.file);
    // The handle's folder is /home/user itself, by its real object id.
    assert_eq!(Badge::parse(here.badge).object, c.server.home_user);
}

#[test]
fn create_never_overwrites() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("a.txt", How::CreateFile).unwrap();
    c.write(&file, 0, b"one");
    assert_eq!(c.open("a.txt", How::CreateFile), Err(Error::Exists));
    assert_eq!(c.open("a.txt", How::Mkdir), Err(Error::Exists));
    assert_eq!(c.read(&file), Ok(b"one".to_vec()));
}

#[test]
fn rights_only_narrow_and_each_request_needs_its_own() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("a.txt", How::CreateFile).unwrap();
    let read_only = Rights::READ | Rights::INSPECT;
    let reader = Rights::READ | Rights::ENUMERATE;
    // Asking for more than the Dir holds.
    let wider = c.call(
        ALICE,
        HOME_USER,
        reader,
        Request::Open {
            path: "a.txt".into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how: How::Existing,
        },
    );
    assert_eq!(failed(wider), Error::Permission);
    // A Dir that cannot create.
    let make = c.call(
        ALICE,
        HOME_USER,
        reader,
        Request::Open {
            path: "b.txt".into(),
            rights: 0,
            how: How::CreateFile,
        },
    );
    assert_eq!(failed(make), Error::Permission);
    let w = c.call(
        ALICE,
        file.badge,
        read_only,
        Request::Write {
            off: 0,
            data: vec![1],
        },
    );
    assert_eq!(failed(w), Error::Permission);
    let l = c.call(
        ALICE,
        HOME_USER,
        Rights::READ,
        Request::List {
            after: None,
            max: 4,
        },
    );
    assert_eq!(failed(l), Error::Permission);
    let t = c.call(
        ALICE,
        HOME_USER,
        reader,
        Request::Trash {
            name: "a.txt".into(),
        },
    );
    assert_eq!(failed(t), Error::Permission);
    // A file opened through a narrow Dir gets no more than it asked for.
    let (_, mint) = c.call(
        ALICE,
        HOME_USER,
        DIR_RIGHTS,
        Request::Open {
            path: "a.txt".into(),
            rights: read_only.bits(),
            how: How::Existing,
        },
    );
    assert_eq!(mint.unwrap().rights, read_only | BASE);
}

#[test]
fn badges_of_another_volume_kind_or_a_gone_object_find_nothing() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("a.txt", How::CreateFile).unwrap();
    let real = Badge::parse(file.badge);
    let other = |change: fn(&mut Badge)| {
        let mut badge = real;
        change(&mut badge);
        badge.raw()
    };
    for badge in [
        other(|b| b.volume = 9),
        other(|b| b.file = false),
        other(|b| b.object += 1000),
        other(|b| b.object = 0),
        // Another disk's, or this one's before it was formatted again.
        other(|b| b.epoch ^= 1),
        other(|b| b.epoch = 0),
    ] {
        assert_eq!(
            failed(c.call(ALICE, badge, FILE_RIGHTS, Request::Stat)),
            Error::NotFound
        );
    }
    // Junk is a bad request, not a crash.
    let answer = c.server.call(&Call {
        caller: ALICE,
        badge: HOME_USER,
        rights: DIR_RIGHTS,
        request: b"\xff\x00junk",
        now: 1,
    });
    assert_eq!(
        decode_reply(&answer.reply),
        Ok(Reply::Failed(Error::BadRequest))
    );
}

#[test]
fn an_action_is_one_callers_until_commit_or_abort() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("a.txt", How::CreateFile).unwrap();
    c.write(&file, 0, b"before");
    assert_eq!(c.home(Request::Begin { action: 1 }).0, Reply::Done);
    c.write(&file, 0, b"during");
    // Bob may read, not change, while Alice's action is open.
    let bob = c.call(
        BOB,
        file.badge,
        FILE_RIGHTS,
        Request::Write {
            off: 0,
            data: vec![b'x'],
        },
    );
    assert_eq!(failed(bob), Error::Busy);
    assert_eq!(
        failed(c.call(BOB, HOME_USER, DIR_RIGHTS, Request::Commit)),
        Error::Busy
    );
    assert_eq!(c.read(&file), Ok(b"during".to_vec()));
    assert_eq!(c.home(Request::Abort).0, Reply::Done);
    assert_eq!(c.read(&file), Ok(b"before".to_vec()));
    // Committed this time, then undone by a restore of action 2.
    c.home(Request::Begin { action: 2 });
    c.write(&file, 0, b"after!");
    let Reply::Committed { generation } = c.home(Request::Commit).0 else {
        panic!("not committed");
    };
    assert_eq!(failed(c.home(Request::Commit)), Error::Invalid);
    let restored = c
        .home(Request::Restore {
            txn: generation,
            action: 3,
        })
        .0;
    assert!(matches!(restored, Reply::Restored { .. }), "{restored:?}");
    assert_eq!(c.read(&file), Ok(b"before".to_vec()));
}

#[test]
fn a_trashed_file_comes_back_with_undo() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("todo.txt", How::CreateFile).unwrap();
    c.write(&file, 0, b"milk");
    c.home(Request::Begin { action: 5 });
    assert_eq!(
        c.home(Request::Trash {
            name: "todo.txt".into()
        })
        .0,
        Reply::Done
    );
    let Reply::Committed { generation } = c.home(Request::Commit).0 else {
        panic!("not committed");
    };
    assert_eq!(c.open("todo.txt", How::Existing), Err(Error::NotFound));
    let restored = c
        .home(Request::Restore {
            txn: generation,
            action: 6,
        })
        .0;
    assert!(matches!(restored, Reply::Restored { .. }), "{restored:?}");
    let back = c.open("todo.txt", How::Existing).unwrap();
    assert_eq!(c.read(&back), Ok(b"milk".to_vec()));
}

#[test]
fn rename_in_place_refuses_a_taken_name() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    c.open("a", How::CreateFile).unwrap();
    c.open("b", How::CreateFile).unwrap();
    let taken = c.home(Request::Rename {
        from: "a".into(),
        to: "b".into(),
    });
    assert_eq!(failed(taken), Error::Exists);
    let moved = c.home(Request::Rename {
        from: "a".into(),
        to: "c".into(),
    });
    assert_eq!(moved.0, Reply::Done);
    assert!(c.open("c", How::Existing).is_ok());
}

#[test]
fn a_long_listing_goes_on_from_its_cursor() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    for i in 0..40 {
        c.open(&format!("f{i:02}"), How::CreateFile).unwrap();
    }
    let mut seen: Vec<String> = Vec::new();
    let mut after = None;
    loop {
        let Reply::Listed { names, more } = c.home(Request::List { after, max: 100 }).0 else {
            panic!("no listing");
        };
        assert!(names.len() <= MAX_LIST as usize);
        seen.extend(names.into_iter().map(|n| n.name));
        match more {
            Some(cursor) => after = Some(cursor),
            None => break,
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 40);
}

#[test]
fn changes_and_history_answer_from_the_disk() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let since = c.server.generation();
    let file = c.open("a.txt", How::CreateFile).unwrap();
    c.home(Request::Begin { action: 9 });
    c.write(&file, 0, b"v2");
    c.home(Request::Commit);
    let Reply::Changes { rows, more: false } = c.home(Request::Changes { since }).0 else {
        panic!("no changes");
    };
    let object = Badge::parse(file.badge).object;
    assert!(rows.iter().any(|s| s.object == object));
    let Reply::History(versions) = c.call(ALICE, file.badge, FILE_RIGHTS, Request::History).0
    else {
        panic!("no history");
    };
    assert!(!versions.is_empty());
    let Reply::Space { free, total } = c.home(Request::Df).0 else {
        panic!("no space");
    };
    assert!(free < total && total > 0);
}

#[test]
fn a_large_file_in_small_messages_is_written_once_per_record() {
    // 4 MiB in 7 KiB pieces on an 8 MiB disk: rewriting a 128 KiB record per
    // piece would need about 70 MiB inside the action.
    let mut disk = MemDisk::new(2048);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("big.bin", How::CreateFile).unwrap();
    let bytes: Vec<u8> = (0..4 << 20).map(|i: u32| (i * 7 % 253) as u8).collect();
    c.home(Request::Begin { action: 1 });
    for (at, piece) in bytes.chunks(MAX_DATA).enumerate() {
        let off = (at * MAX_DATA) as u64;
        assert_eq!(c.write(&file, off, piece), Reply::Done, "piece {at}");
        // A read in the middle of the run sees it.
        if at == 100 {
            let Reply::Data(back) = c
                .call(
                    ALICE,
                    file.badge,
                    FILE_RIGHTS,
                    Request::Read { off, len: 64 },
                )
                .0
            else {
                panic!("no data");
            };
            assert_eq!(back, piece[..64]);
        }
    }
    let Reply::Committed { .. } = c.home(Request::Commit).0 else {
        panic!("not committed");
    };
    let mut back = Vec::new();
    while back.len() < bytes.len() {
        let len = MAX_DATA as u32;
        let off = back.len() as u64;
        let Reply::Data(data) = c
            .call(ALICE, file.badge, FILE_RIGHTS, Request::Read { off, len })
            .0
        else {
            panic!("no data at {off}");
        };
        assert_eq!(data.len(), MAX_DATA.min(bytes.len() - back.len()));
        back.extend_from_slice(&data);
    }
    assert!(back == bytes);
}

#[test]
fn an_aborted_action_drops_its_pending_writes() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("a.txt", How::CreateFile).unwrap();
    c.write(&file, 0, b"kept");
    c.home(Request::Begin { action: 1 });
    c.write(&file, 0, b"gone");
    c.home(Request::Abort);
    assert_eq!(c.read(&file), Ok(b"kept".to_vec()));
}

/// ALICE runs as `notes-window`, BOB as `files-window`; no one else has a name.
fn app_name(pid: u64, out: &mut [u8; kabi::MAX_NAME]) -> Option<usize> {
    let name: &[u8] = match pid {
        ALICE => b"notes-window",
        BOB => b"files-window",
        _ => return None,
    };
    out[..name.len()].copy_from_slice(name);
    Some(name.len())
}

fn open_in(c: &mut Client, caller: u64, dir: u64, path: &str, how: How) -> (Reply, Option<Mint>) {
    let request = Request::Open {
        path: path.into(),
        rights: (Rights::READ | Rights::WRITE | Rights::CREATE).bits(),
        how,
    };
    c.call(caller, dir, DIR_RIGHTS, request)
}

#[test]
fn the_apps_dir_opens_only_the_caller_s_own_folder() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    c.server.set_name_of(app_name);
    let apps = kabi::fs::SYSTEM_APPS;
    assert!(c.server.system_apps != 0 && c.server.system_apps != c.server.system_pkg);
    let (reply, own) = open_in(&mut c, ALICE, apps, "notes-window", How::Mkdir);
    assert!(matches!(reply, Reply::Opened(..)), "{reply:?}");
    let own = own.unwrap();
    let (reply, again) = open_in(&mut c, ALICE, apps, "notes-window", How::Existing);
    assert!(matches!(reply, Reply::Opened(..)), "{reply:?}");
    assert_eq!(again.unwrap().badge, own.badge);
    let (_, theirs) = open_in(&mut c, BOB, apps, "files-window", How::Mkdir);
    assert!(theirs.is_some());
    // Through the root: only the caller's own name, exactly.
    for path in [
        "",
        ".",
        "..",
        "../state",
        "/notes-window",
        "/system/apps/files-window",
        "files-window",
        "Notes-Window",
        "NOTES-WINDOW",
        "notes-window ",
        "notes-window\0",
        "notes-window/",
        "notes-window/.",
        "notes-window/../files-window",
        "./notes-window",
        "notes-windo",
    ] {
        for how in [How::Existing, How::Mkdir] {
            assert_eq!(
                failed(open_in(&mut c, ALICE, apps, path, how)),
                Error::Permission,
                "{path:?}"
            );
        }
    }
    // Nothing else goes through the root, and a caller with no name opens nothing.
    let list = Request::List {
        after: None,
        max: 10,
    };
    assert_eq!(
        failed(c.call(ALICE, apps, DIR_RIGHTS, list)),
        Error::Permission
    );
    assert_eq!(
        failed(c.call(ALICE, apps, DIR_RIGHTS, Request::Stat)),
        Error::Permission
    );
    let rename = Request::Rename {
        from: "files-window".into(),
        to: "notes-window".into(),
    };
    assert_eq!(
        failed(c.call(ALICE, apps, DIR_RIGHTS, rename)),
        Error::Permission
    );
    assert_eq!(
        failed(open_in(&mut c, 99, apps, "notes-window", How::Existing)),
        Error::Permission
    );
    // Beneath its own folder, `..` stops: the sibling is out of reach.
    for path in ["..", "../files-window", "../files-window/state.0"] {
        assert_eq!(
            failed(open_in(&mut c, ALICE, own.badge, path, How::Existing)),
            Error::Invalid,
            "{path}"
        );
    }
    let (reply, _) = open_in(&mut c, ALICE, own.badge, "state.0", How::CreateFile);
    assert!(matches!(reply, Reply::Opened(..)), "{reply:?}");
}

#[test]
fn the_pkg_dir_reaches_only_beneath_system_pkg() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let pkg = |c: &mut Client, path: &str, how: How| {
        let request = Request::Open {
            path: path.into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how,
        };
        c.call(ALICE, kabi::fs::SYSTEM_PKG, DIR_RIGHTS, request)
    };
    let (reply, mint) = pkg(&mut c, "current", How::CreateFile);
    assert!(matches!(reply, Reply::Opened(..)), "{reply:?}");
    assert_eq!(Badge::parse(mint.unwrap().badge).volume, SYSTEM);
    let (_, here) = pkg(&mut c, ".", How::Existing);
    assert_eq!(
        Badge::parse(here.unwrap().badge).object,
        c.server.system_pkg
    );
    assert_ne!(c.server.system_pkg, c.server.system_state);
    for path in ["..", "../state", "../settings", "./../pkg"] {
        assert_eq!(
            failed(pkg(&mut c, path, How::Existing)),
            Error::Invalid,
            "{path}"
        );
    }
    // The state folder does not see it.
    let state = Request::Open {
        path: "current".into(),
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    assert_eq!(
        failed(c.call(ALICE, kabi::fs::SYSTEM_STATE, DIR_RIGHTS, state)),
        Error::NotFound
    );
    // A restart finds the same folder.
    let object = c.server.system_pkg;
    drop(c);
    let (c, _) = Client::start(&mut disk);
    assert_eq!(c.server.system_pkg, object);
}

#[test]
fn a_restore_reverts_only_inside_the_handles_folder() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let (pkg, state) = (kabi::fs::SYSTEM_PKG, kabi::fs::SYSTEM_STATE);
    let open = |path: &str, how| Request::Open {
        path: path.into(),
        rights: (Rights::READ | Rights::WRITE).bits(),
        how,
    };
    let (_, current) = c.call(ALICE, pkg, DIR_RIGHTS, open("current", How::CreateFile));
    let current = current.unwrap();
    c.write(&current, 0, b"v1");
    // An action in /system/pkg, committed.
    c.call(ALICE, pkg, DIR_RIGHTS, Request::Begin { action: 7 });
    c.write(&current, 0, b"v2");
    let Reply::Committed { generation } = c.call(ALICE, pkg, DIR_RIGHTS, Request::Commit).0 else {
        panic!("not committed");
    };
    let restore = |action| Request::Restore {
        txn: generation,
        action,
    };
    // The state folder's handle, with every right, may not revert it.
    let reply = c.call(ALICE, state, DIR_RIGHTS, restore(8));
    assert_eq!(failed(reply), Error::Permission);
    assert_eq!(c.read(&current), Ok(b"v2".to_vec()));
    // Nor may a handle on a folder inside the one the action changed.
    let (_, sub) = c.call(ALICE, pkg, DIR_RIGHTS, open("sub", How::Mkdir));
    let sub = sub.unwrap();
    let reply = c.call(ALICE, sub.badge, DIR_RIGHTS, restore(8));
    assert_eq!(failed(reply), Error::Permission);
    // The pkg folder's own handle may.
    let reply = c.call(ALICE, pkg, DIR_RIGHTS, restore(9)).0;
    assert!(matches!(reply, Reply::Restored { .. }), "{reply:?}");
    assert_eq!(c.read(&current), Ok(b"v1".to_vec()));
}

#[test]
fn a_restore_puts_nothing_in_the_volume_root() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let pkg = kabi::fs::SYSTEM_PKG;
    let open = |path: &str, how| Request::Open {
        path: path.into(),
        rights: DIR_RIGHTS.bits(),
        how,
    };
    let (_, x) = c.call(ALICE, pkg, DIR_RIGHTS, open("x", How::Mkdir));
    let x = x.unwrap();
    let (_, f) = c.call(ALICE, x.badge, DIR_RIGHTS, open("planted", How::CreateFile));
    let f = f.unwrap();
    c.write(&f, 0, b"v1");
    c.call(ALICE, pkg, DIR_RIGHTS, Request::Begin { action: 7 });
    c.write(&f, 0, b"v2");
    let Reply::Committed { generation } = c.call(ALICE, pkg, DIR_RIGHTS, Request::Commit).0 else {
        panic!("not committed");
    };
    // x goes to the trash, then for good: pkg's own handle does both.
    let trashed = c.call(ALICE, pkg, DIR_RIGHTS, Request::Trash { name: "x".into() });
    assert_eq!(trashed.0, Reply::Done);
    let emptied = c.call(ALICE, pkg, DIR_RIGHTS, Request::EmptyTrash).0;
    assert_eq!(emptied, Reply::Emptied { count: 1 });
    // `planted` went for good after the action, so the restore leaves it
    // (bug hunt 2, H2-2), and nothing lands in the volume's root. Bringing
    // back what the action itself removed into a folder gone since would put
    // it there, and is refused (kaifs's `a_scoped_restore_refuses_the_root`).
    let restore = Request::Restore {
        txn: generation,
        action: 8,
    };
    let reply = c.call(ALICE, pkg, DIR_RIGHTS, restore).0;
    let Reply::Restored { rows, .. } = reply else {
        panic!("{reply:?}");
    };
    assert!(
        !rows.is_empty() && rows.iter().all(|(_, o)| matches!(o, Outcome::Left { .. })),
        "{rows:?}"
    );
    let at_root = c.server.fs().lookup(ROOT, "planted").unwrap();
    assert!(at_root.is_none(), "{at_root:?}");
}

#[test]
fn a_handle_reverts_only_its_own_folders_empty_trash() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let (pkg, state) = (kabi::fs::SYSTEM_PKG, kabi::fs::SYSTEM_STATE);
    let open = |path: &str, how| Request::Open {
        path: path.into(),
        rights: DIR_RIGHTS.bits(),
        how,
    };
    let (_, s) = c.call(ALICE, state, DIR_RIGHTS, open("secret", How::CreateFile));
    c.write(&s.unwrap(), 0, b"gone for good");
    let trashed = c.call(
        ALICE,
        state,
        DIR_RIGHTS,
        Request::Trash {
            name: "secret".into(),
        },
    );
    assert_eq!(trashed.0, Reply::Done);
    c.call(ALICE, state, DIR_RIGHTS, Request::Begin { action: 7 });
    let emptied = c.call(ALICE, state, DIR_RIGHTS, Request::EmptyTrash).0;
    assert_eq!(emptied, Reply::Emptied { count: 1 });
    let Reply::Committed { generation } = c.call(ALICE, state, DIR_RIGHTS, Request::Commit).0
    else {
        panic!("not committed");
    };
    let restore = |action| Request::Restore {
        txn: generation,
        action,
    };
    let listed = |c: &mut Client| {
        let reply = c.call(ALICE, state, DIR_RIGHTS, Request::TrashList { after: None });
        match reply.0 {
            Reply::Trash { items, .. } => items.len(),
            other => panic!("{other:?}"),
        }
    };
    // pkg's handle may not revert state's purge.
    let reply = c.call(BOB, pkg, DIR_RIGHTS, restore(8));
    assert_eq!(failed(reply), Error::Permission);
    assert_eq!(listed(&mut c), 0);
    // state's own handle may.
    let reply = c.call(ALICE, state, DIR_RIGHTS, restore(9)).0;
    assert!(matches!(reply, Reply::Restored { .. }), "{reply:?}");
    assert_eq!(listed(&mut c), 1);
}

#[test]
fn the_state_dir_reaches_only_beneath_system_state() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let state = |c: &mut Client, path: &str, how: How| {
        let request = Request::Open {
            path: path.into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how,
        };
        c.call(ALICE, kabi::fs::SYSTEM_STATE, DIR_RIGHTS, request)
    };
    let (reply, mint) = state(&mut c, "log", How::CreateFile);
    assert!(matches!(reply, Reply::Opened(..)), "{reply:?}");
    let log = Badge::parse(mint.unwrap().badge);
    assert_eq!((log.volume, log.file), (SYSTEM, true));
    // Its own folder, by its real id, and nothing beside or above it.
    let (_, here) = state(&mut c, ".", How::Existing);
    assert_eq!(
        Badge::parse(here.unwrap().badge).object,
        c.server.system_state
    );
    for path in ["..", "../settings", "../pkg", "./../state"] {
        assert_eq!(
            failed(state(&mut c, path, How::Existing)),
            Error::Invalid,
            "{path}"
        );
    }
    // The home folder does not see it, and it does not see the home folder.
    assert_eq!(c.open("log", How::Existing), Err(Error::NotFound));
    assert_eq!(
        failed(state(&mut c, "plan.txt", How::Existing)),
        Error::NotFound
    );
    // A restart finds the same folder.
    let object = c.server.system_state;
    drop(c);
    let (c, _) = Client::start(&mut disk);
    assert_eq!(c.server.system_state, object);
}

#[test]
fn an_actions_generation_is_the_one_its_commit_gets() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("a.txt", How::CreateFile).unwrap();
    // Outside an action there is no commit to name.
    assert_eq!(failed(c.home(Request::Generation)), Error::Invalid);
    c.home(Request::Begin { action: 1 });
    let Reply::Generation { generation } = c.home(Request::Generation).0 else {
        panic!("no generation");
    };
    // Only the action's owner is told; Begin's lock keeps the answer true.
    assert_eq!(
        failed(c.call(BOB, HOME_USER, DIR_RIGHTS, Request::Generation)),
        Error::Busy
    );
    c.write(&file, 0, b"named");
    assert_eq!(c.home(Request::Commit).0, Reply::Committed { generation });
    assert_eq!(failed(c.home(Request::Generation)), Error::Invalid);
}

/// Sync never commits the caller's own action half done: it is refused and
/// the action stays whole, one commit with one undo record, which Abort still
/// drops all of.
#[test]
fn a_sync_in_the_callers_own_action_is_refused_and_leaves_it_whole() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let a = c.open("a.txt", How::CreateFile).unwrap();
    let b = c.open("b.txt", How::CreateFile).unwrap();
    assert_eq!(c.home(Request::Begin { action: 41 }).0, Reply::Done);
    assert_eq!(c.write(&a, 0, b"x"), Reply::Done);
    assert_eq!(failed(c.home(Request::Sync)), Error::Invalid);
    // Another caller's waits for the action, as any change does.
    let bob = c.call(BOB, HOME_USER, DIR_RIGHTS, Request::Sync);
    assert_eq!(failed(bob), Error::Busy);
    assert_eq!(c.write(&b, 0, b"y"), Reply::Done);
    let Reply::Committed { generation } = c.home(Request::Commit).0 else {
        panic!("not committed");
    };
    // Its Commit's generation undoes both writes.
    let undo = c.home(Request::Restore {
        txn: generation,
        action: 42,
    });
    assert!(matches!(undo.0, Reply::Restored { .. }), "{undo:?}");
    assert_eq!(c.read(&a), Ok(Vec::new()));
    assert_eq!(c.read(&b), Ok(Vec::new()));
    // An Abort after a refused Sync leaves none of the action on the disk.
    let d = c.open("d.txt", How::CreateFile).unwrap();
    assert_eq!(c.home(Request::Begin { action: 43 }).0, Reply::Done);
    assert_eq!(c.write(&d, 0, b"kept"), Reply::Done);
    assert_eq!(failed(c.home(Request::Sync)), Error::Invalid);
    assert_eq!(c.home(Request::Abort).0, Reply::Done);
    assert_eq!(c.read(&d), Ok(Vec::new()));
    // Outside an action it commits, as before.
    let sync = c.home(Request::Sync).0;
    assert!(matches!(sync, Reply::Committed { .. }), "{sync:?}");
}

#[test]
fn a_writer_that_never_pauses_still_gets_its_undo_space_back() {
    // A small disk: without retention, every action's undo snapshot would keep
    // the blocks its overwrite replaced, and these actions would fill it many
    // times over. (Trash is kept until it is emptied, so none is made here.)
    let mut disk = MemDisk::new(2 * 1024);
    let (mut c, _) = Client::start(&mut disk);
    let data = vec![0x5a; 6 * 1024];
    for i in 0..2_000u64 {
        assert_eq!(c.home(Request::Begin { action: i + 1 }).0, Reply::Done);
        let how = if i < 4 {
            How::CreateFile
        } else {
            How::Existing
        };
        let file = c.open(&format!("f{}", i % 4), how).unwrap();
        assert_eq!(c.write(&file, 0, &data), Reply::Done);
        match c.home(Request::Commit).0 {
            Reply::Committed { .. } => {}
            other => panic!("action {i}: {other:?}"),
        }
        let now = c.now;
        c.server.idle(now);
    }
    let (free, total) = c.server.fs().space();
    assert!(free * 20 > total, "{free} of {total} blocks free");
}

/// The pid [`a_dead_owners_action_is_aborted_and_writes_go_on`] has killed.
static DEAD: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

#[test]
fn a_dead_owners_action_is_aborted_and_writes_go_on() {
    use core::sync::atomic::Ordering;
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    c.server.set_alive(|pid| pid != DEAD.load(Ordering::SeqCst));
    // Alice opens an action, changes a file, and dies before Commit.
    assert_eq!(c.home(Request::Begin { action: 1 }).0, Reply::Done);
    let half = c.open("half.txt", How::CreateFile).unwrap();
    assert_eq!(c.write(&half, 0, b"half done"), Reply::Done);
    let bob_begins = |c: &mut Client| {
        c.call(BOB, HOME_USER, DIR_RIGHTS, Request::Begin { action: 2 })
            .0
    };
    // Alive, she holds the action: Bob waits.
    assert_eq!(bob_begins(&mut c), Reply::Failed(Error::Busy));
    DEAD.store(ALICE, Ordering::SeqCst);
    // Dead, her action goes, and nothing of it stays.
    assert_eq!(bob_begins(&mut c), Reply::Done);
    let found = c.call(
        BOB,
        HOME_USER,
        DIR_RIGHTS,
        Request::Open {
            path: "half.txt".into(),
            rights: Rights::READ.bits(),
            how: How::Existing,
        },
    );
    assert_eq!(failed(found), Error::NotFound);
    let committed = c.call(BOB, HOME_USER, DIR_RIGHTS, Request::Commit).0;
    assert!(
        matches!(committed, Reply::Committed { .. }),
        "{committed:?}"
    );
    // Idle reaps too: a dead owner's action never waits for the next writer.
    DEAD.store(BOB, Ordering::SeqCst);
    assert_eq!(bob_begins(&mut c), Reply::Done);
    let now = c.now;
    c.server.idle(now);
    assert_eq!(c.home(Request::Begin { action: 3 }).0, Reply::Done);
    DEAD.store(0, Ordering::SeqCst);
}

impl Client<'_> {
    /// Moves `name` in the folder `dir` names (its badge) to the trash.
    pub(crate) fn trash(&mut self, dir: u64, name: &str) {
        let request = Request::Trash { name: name.into() };
        assert_eq!(self.call(ALICE, dir, DIR_RIGHTS, request).0, Reply::Done);
    }

    /// The whole trash as the `Dir` `dir` sees it, page by page.
    fn trash_paths(&mut self, dir: u64) -> Vec<String> {
        let (mut paths, mut after) = (Vec::new(), None);
        loop {
            match self
                .call(ALICE, dir, DIR_RIGHTS, Request::TrashList { after })
                .0
            {
                Reply::Trash { items, more, .. } => {
                    after = items.last().map(|i| i.id);
                    paths.extend(items.into_iter().map(|i| i.path));
                    if !more {
                        return paths;
                    }
                }
                other => panic!("{other:?}"),
            }
        }
    }
}

#[test]
fn the_trash_lists_by_path_and_gives_back_by_name() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let notes = c.open("notes", How::Mkdir).unwrap();
    let plan = c.open("notes/plan.txt", How::CreateFile).unwrap();
    c.write(&plan, 0, b"buy milk");
    c.open("old.txt", How::CreateFile).unwrap();
    c.trash(notes.badge, "plan.txt");
    c.trash(HOME_USER, "old.txt");
    assert_eq!(c.trash_paths(HOME_USER), ["notes/plan.txt", "old.txt"]);
    let Reply::Trash { items, more, .. } = c.home(Request::TrashList { after: None }).0 else {
        panic!("no trash");
    };
    assert!(!more);
    assert_eq!(items[0].kind, fsproto::Kind::File);
    assert!(items[0].deleted > 0, "{items:?}");
    // A name taken since is not overwritten, and the item stays in the trash.
    let taken = c.open("old.txt", How::CreateFile).unwrap();
    let back = |c: &mut Client, path: &str| c.home(Request::TrashRestore { path: path.into() }).0;
    assert_eq!(back(&mut c, "old.txt"), Reply::Failed(Error::Exists));
    assert_eq!(c.trash_paths(HOME_USER).len(), 2);
    assert_eq!(c.write(&taken, 0, b"new"), Reply::Done);
    // Back by name, bytes and all; then it is no longer in the trash.
    assert_eq!(back(&mut c, "notes/plan.txt"), Reply::Done);
    let plan = c.open("notes/plan.txt", How::Existing).unwrap();
    assert_eq!(c.read(&plan), Ok(b"buy milk".to_vec()));
    assert_eq!(c.trash_paths(HOME_USER), ["old.txt"]);
    assert_eq!(
        back(&mut c, "notes/plan.txt"),
        Reply::Failed(Error::NotFound)
    );
    assert_eq!(back(&mut c, "../plan.txt"), Reply::Failed(Error::Invalid));
}

#[test]
fn a_file_named_info_cbor_goes_to_the_trash_and_back() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("info.cbor", How::CreateFile).unwrap();
    c.write(&file, 0, b"my own notes");
    // Inside an action, as the shell trashes.
    assert_eq!(c.home(Request::Begin { action: 7 }).0, Reply::Done);
    c.trash(HOME_USER, "info.cbor");
    let committed = c.home(Request::Commit).0;
    assert!(
        matches!(committed, Reply::Committed { .. }),
        "{committed:?}"
    );
    assert_eq!(c.trash_paths(HOME_USER), ["info.cbor"]);
    let back = c.home(Request::TrashRestore {
        path: "info.cbor".into(),
    });
    assert_eq!(back.0, Reply::Done);
    let file = c.open("info.cbor", How::Existing).unwrap();
    assert_eq!(c.read(&file), Ok(b"my own notes".to_vec()));
    assert!(c.trash_paths(HOME_USER).is_empty());
}

/// A restore from the trash refused inside an action leaves the action open:
/// the caller's next Begin is Busy until it sends Abort, as the shell's
/// `undo` of `rules refused remove` does on every failure (#1673's review).
#[test]
fn a_trash_restore_refused_in_an_action_holds_it_until_abort() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let file = c.open("rules.refused", How::CreateFile).unwrap();
    c.write(&file, 0, b"kai-grants 1");
    c.trash(HOME_USER, "rules.refused");
    c.open("rules.refused", How::CreateFile).unwrap();
    for (path, refused) in [
        ("rules.refused", Error::Exists),
        ("rules.refused.2", Error::NotFound),
    ] {
        assert_eq!(c.home(Request::Begin { action: 7 }).0, Reply::Done);
        let back = c.home(Request::TrashRestore { path: path.into() }).0;
        assert_eq!(back, Reply::Failed(refused), "{path}");
        assert_eq!(
            c.home(Request::Begin { action: 8 }).0,
            Reply::Failed(Error::Busy),
            "{path}"
        );
        assert_eq!(c.home(Request::Abort).0, Reply::Done, "{path}");
    }
    assert_eq!(c.home(Request::Begin { action: 9 }).0, Reply::Done);
    assert_eq!(c.home(Request::Abort).0, Reply::Done);
    assert_eq!(c.trash_paths(HOME_USER), ["rules.refused"]);
}

#[test]
fn a_restore_from_the_trash_is_undone_like_any_action() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    c.open("todo.txt", How::CreateFile).unwrap();
    c.trash(HOME_USER, "todo.txt");
    c.home(Request::Begin { action: 9 });
    let request = Request::TrashRestore {
        path: "todo.txt".into(),
    };
    assert_eq!(c.home(request).0, Reply::Done);
    let Reply::Committed { generation } = c.home(Request::Commit).0 else {
        panic!("not committed");
    };
    assert!(c.trash_paths(HOME_USER).is_empty());
    let undone = c
        .home(Request::Restore {
            txn: generation,
            action: 10,
        })
        .0;
    assert!(matches!(undone, Reply::Restored { .. }), "{undone:?}");
    assert_eq!(c.open("todo.txt", How::Existing), Err(Error::NotFound));
    assert_eq!(c.trash_paths(HOME_USER), ["todo.txt"]);
}

#[test]
fn emptying_reaches_only_what_was_beneath_the_dir_and_needs_delete() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let notes = c.open("notes", How::Mkdir).unwrap();
    c.open("notes/a.txt", How::CreateFile).unwrap();
    c.open("b.txt", How::CreateFile).unwrap();
    c.trash(notes.badge, "a.txt");
    c.trash(HOME_USER, "b.txt");
    // The notes Dir sees only its own, by paths relative to it.
    assert_eq!(c.trash_paths(notes.badge), ["a.txt"]);
    let reader = DIR_RIGHTS.difference(Rights::DELETE);
    let refused = c.call(ALICE, notes.badge, reader, Request::EmptyTrash);
    assert_eq!(failed(refused), Error::Permission);
    let emptied = c.call(ALICE, notes.badge, DIR_RIGHTS, Request::EmptyTrash);
    assert_eq!(emptied.0, Reply::Emptied { count: 1 });
    assert_eq!(c.trash_paths(HOME_USER), ["b.txt"]);
    assert_eq!(c.home(Request::EmptyTrash).0, Reply::Emptied { count: 1 });
    assert!(c.trash_paths(HOME_USER).is_empty());
    assert_eq!(c.home(Request::EmptyTrash).0, Reply::Emptied { count: 0 });
}

/// A folder made at the path of one that went to the trash sees none of what
/// was trashed from beneath that one: Bob, given it, can neither list, restore
/// (and so read) nor empty the person's items.
#[test]
fn a_new_folder_at_an_old_path_sees_none_of_the_old_ones_trash() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let old = c.open("old", How::Mkdir).unwrap();
    let secret = c.open("old/secret.txt", How::CreateFile).unwrap();
    assert_eq!(c.write(&secret, 0, b"s"), Reply::Done);
    c.trash(old.badge, "secret.txt");
    c.trash(HOME_USER, "old");
    let fresh = c.open("old", How::Mkdir).unwrap();
    assert!(c.trash_paths(fresh.badge).is_empty());
    let restore = Request::TrashRestore {
        path: "secret.txt".into(),
    };
    let reply = c.call(BOB, fresh.badge, DIR_RIGHTS, restore);
    assert_eq!(failed(reply), Error::NotFound);
    let emptied = c.call(BOB, fresh.badge, DIR_RIGHTS, Request::EmptyTrash);
    assert_eq!(emptied.0, Reply::Emptied { count: 0 });
    // The person's home still holds both, as they were.
    assert_eq!(c.trash_paths(HOME_USER), ["old/secret.txt", "old"]);
}

/// The same for a folder made since and renamed to the old path.
#[test]
fn a_folder_renamed_to_an_old_path_sees_none_of_the_old_ones_trash() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let a = c.open("a", How::Mkdir).unwrap();
    c.open("a/x.txt", How::CreateFile).unwrap();
    c.trash(a.badge, "x.txt");
    c.trash(HOME_USER, "a");
    let b = c.open("b", How::Mkdir).unwrap();
    let rename = Request::Rename {
        from: "b".into(),
        to: "a".into(),
    };
    assert_eq!(c.home(rename).0, Reply::Done);
    assert!(c.trash_paths(b.badge).is_empty());
    assert_eq!(c.trash_paths(HOME_USER), ["a/x.txt", "a"]);
}

#[test]
fn a_long_trash_comes_in_pages() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let count = fsproto::MAX_TRASH_ITEMS + 5;
    for i in 0..count {
        let name = format!("f{i}");
        c.open(&name, How::CreateFile).unwrap();
        c.trash(HOME_USER, &name);
    }
    let Reply::Trash { items, more, .. } = c.home(Request::TrashList { after: None }).0 else {
        panic!("no trash");
    };
    assert_eq!((items.len(), more), (fsproto::MAX_TRASH_ITEMS, true));
    let all = c.trash_paths(HOME_USER);
    let want: Vec<String> = (0..count).map(|i| format!("f{i}")).collect();
    assert_eq!(all, want);
}

#[test]
fn the_update_snapshot_is_taken_and_restored_only_on_system_updates() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let updates = kabi::fs::SYSTEM_UPDATES;
    assert_ne!(c.server.system_updates, 0);
    assert_ne!(c.server.system_trust, c.server.system_updates);
    // A file in `/system/state` before the snapshot, then changed after it.
    let state = |c: &mut Client, how: How| {
        let request = Request::Open {
            path: "marker".into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how,
        };
        c.call(ALICE, kabi::fs::SYSTEM_STATE, DIR_RIGHTS, request)
    };
    let (_, marker) = state(&mut c, How::CreateFile);
    let marker = marker.unwrap();
    c.write(&marker, 0, b"before");
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateSnapshot);
    let Reply::Snapshot { id, .. } = reply else {
        panic!("{reply:?}");
    };
    c.write(&marker, 0, b"after!");
    // Every other handle is refused, and so is a Dir without WRITE.
    for badge in [
        kabi::fs::SYSTEM_STATE,
        kabi::fs::SYSTEM_PKG,
        kabi::fs::SYSTEM_TRUST,
        kabi::fs::HOME_USER,
    ] {
        let reply = c.call(ALICE, badge, DIR_RIGHTS, Request::UpdateSnapshot);
        assert_eq!(failed(reply), Error::Permission);
        let reply = c.call(ALICE, badge, DIR_RIGHTS, Request::UpdateRestore { id });
        assert_eq!(failed(reply), Error::Permission);
    }
    let read_only = DIR_RIGHTS.difference(Rights::WRITE);
    let reply = c.call(ALICE, updates, read_only, Request::UpdateSnapshot);
    assert_eq!(failed(reply), Error::Permission);
    // Only an update snapshot restores.
    let reply = c.call(
        ALICE,
        updates,
        DIR_RIGHTS,
        Request::UpdateRestore { id: id + 99 },
    );
    assert_eq!(failed(reply), Error::Invalid);
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateRestore { id });
    assert!(matches!(reply, Reply::Committed { .. }), "{reply:?}");
    let (_, marker) = state(&mut c, How::Existing);
    assert_eq!(c.read(&marker.unwrap()).unwrap(), b"before");
}

#[test]
fn the_restart_window_is_written_through_state_and_only_read_through_its_badge() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    assert_ne!(c.server.system_restart, 0);
    let open = |path: &str, rights: Rights, how: How| Request::Open {
        path: path.into(),
        rights: rights.bits(),
        how,
    };
    // The shell writes it through its `/system/state`.
    let (_, file) = c.call(
        ALICE,
        kabi::fs::SYSTEM_STATE,
        DIR_RIGHTS,
        open(
            "restart/window",
            Rights::READ | Rights::WRITE,
            How::CreateFile,
        ),
    );
    let file = file.unwrap();
    assert!(matches!(c.write(&file, 0, b"kai-updates 1\n"), Reply::Done));
    // `updated` reads it through `dir=restart`, and changes nothing there.
    let restart = kabi::fs::SYSTEM_RESTART;
    let (_, file) = c.call(
        ALICE,
        restart,
        DIR_RIGHTS,
        open("window", Rights::READ, How::Existing),
    );
    assert_eq!(c.read(&file.unwrap()).unwrap(), b"kai-updates 1\n");
    for request in [
        open("window", Rights::READ | Rights::WRITE, How::Existing),
        open("other", Rights::READ, How::CreateFile),
        open("../log", Rights::READ, How::Existing),
        Request::Trash {
            name: "window".into(),
        },
        Request::Begin { action: 0 },
    ] {
        let reply = c.call(ALICE, restart, DIR_RIGHTS, request.clone());
        assert!(
            matches!(reply.0, Reply::Failed(_)),
            "{request:?}: {reply:?}"
        );
    }
}

#[test]
fn system_settings_is_read_only_through_its_badge() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    assert_ne!(c.server.system_settings, 0);
    // The Settings app writes through its own folder; here, `fs` itself.
    let dir = c.server.system_settings;
    let ino = {
        let fs = c.server.fs();
        fs.set_volume(SYSTEM.into()).unwrap();
        let ino = fs.create(dir, "updates.cbor").unwrap();
        fs.write_file(ino, b"window").unwrap();
        fs.commit().unwrap();
        ino
    };
    assert_ne!(ino, 0);
    let settings = kabi::fs::SYSTEM_SETTINGS;
    let read = Rights::READ | Rights::ENUMERATE;
    let open = |rights: Rights, how: How| Request::Open {
        path: "updates.cbor".into(),
        rights: rights.bits(),
        how,
    };
    let (_, file) = c.call(ALICE, settings, read, open(Rights::READ, How::Existing));
    assert_eq!(c.read(&file.unwrap()).unwrap(), b"window");
    // A read-only handle opens nothing for writing and makes nothing.
    let reply = c.call(
        ALICE,
        settings,
        read,
        open(Rights::READ | Rights::WRITE, How::Existing),
    );
    assert_eq!(failed(reply), Error::Permission);
    let reply = c.call(ALICE, settings, read, open(Rights::READ, How::CreateFile));
    assert_eq!(failed(reply), Error::Permission);
    // A handle that somehow carries WRITE still opens nothing writable, and
    // what it opens is read only.
    let reply = c.call(
        ALICE,
        settings,
        DIR_RIGHTS,
        open(Rights::READ | Rights::WRITE, How::Existing),
    );
    assert_eq!(failed(reply), Error::Permission);
    let (_, file) = c.call(
        ALICE,
        settings,
        DIR_RIGHTS,
        open(Rights::READ, How::Existing),
    );
    let file = file.unwrap();
    assert!(!file.rights.contains(Rights::WRITE));
    assert!(!matches!(c.write(&file, 0, b"x"), Reply::Done));
    let reply = c.call(
        ALICE,
        settings,
        DIR_RIGHTS,
        Request::Open {
            path: String::new(),
            rights: DIR_RIGHTS.bits(),
            how: How::Existing,
        },
    );
    assert_eq!(failed(reply), Error::Permission);
    // And `fs` refuses a change through the badge even with every right.
    for request in [
        Request::Trash {
            name: "updates.cbor".into(),
        },
        Request::Begin { action: 0 },
        open(Rights::READ, How::Mkdir),
    ] {
        let reply = c.call(ALICE, settings, DIR_RIGHTS, request);
        assert_eq!(failed(reply), Error::Permission);
    }
}

#[test]
fn an_update_restore_keeps_system_trust_and_the_standing_rules() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let updates = kabi::fs::SYSTEM_UPDATES;
    let open = |c: &mut Client, badge: u64, name: &str, how: How| {
        let request = Request::Open {
            path: name.into(),
            rights: (Rights::READ | Rights::WRITE).bits(),
            how,
        };
        c.call(ALICE, badge, DIR_RIGHTS, request).1
    };
    let (trust, state) = (kabi::fs::SYSTEM_TRUST, kabi::fs::SYSTEM_STATE);
    let root = open(&mut c, trust, "root.json", How::CreateFile).unwrap();
    c.write(&root, 0, b"root v1");
    let old = open(&mut c, trust, "old.json", How::CreateFile).unwrap();
    c.write(&old, 0, b"gone after");
    let rules = open(&mut c, state, "rules", How::CreateFile).unwrap();
    c.write(&rules, 0, b"always allow x");
    let marker = open(&mut c, state, "marker", How::CreateFile).unwrap();
    c.write(&marker, 0, b"before");
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateSnapshot);
    let Reply::Snapshot { id, .. } = reply else {
        panic!("{reply:?}");
    };
    // On the failed slot: a rotation, a newer timestamp, a removed file, a
    // revoked rule, and an ordinary change.
    c.write(&root, 0, b"root v2");
    let timestamp = open(&mut c, trust, "timestamp.json", How::CreateFile).unwrap();
    c.write(&timestamp, 0, b"timestamp v11");
    let reply = c.call(
        ALICE,
        trust,
        DIR_RIGHTS,
        Request::Trash {
            name: "old.json".into(),
        },
    );
    assert!(matches!(reply.0, Reply::Done), "{reply:?}");
    let reply = c.call(
        ALICE,
        state,
        DIR_RIGHTS,
        Request::Trash {
            name: "rules".into(),
        },
    );
    assert!(matches!(reply.0, Reply::Done), "{reply:?}");
    c.write(&marker, 0, b"after!");
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateRestore { id });
    assert!(matches!(reply, Reply::Committed { .. }), "{reply:?}");
    // The ordinary change went back; trust and the rules did not.
    let marker = open(&mut c, state, "marker", How::Existing).unwrap();
    assert_eq!(c.read(&marker).unwrap(), b"before");
    let root = open(&mut c, trust, "root.json", How::Existing).unwrap();
    assert_eq!(c.read(&root).unwrap(), b"root v2");
    let timestamp = open(&mut c, trust, "timestamp.json", How::Existing).unwrap();
    assert_eq!(c.read(&timestamp).unwrap(), b"timestamp v11");
    assert!(open(&mut c, trust, "old.json", How::Existing).is_none());
    assert!(open(&mut c, state, "rules", How::Existing).is_none());
}

#[test]
fn the_update_snapshot_is_refused_inside_any_action() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let updates = kabi::fs::SYSTEM_UPDATES;
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateSnapshot);
    let Reply::Snapshot { id, .. } = reply else {
        panic!("{reply:?}");
    };
    // Alice opens an action on the same folder and changes a file in it.
    let begin = Request::Begin { action: 1 };
    assert_eq!(c.call(ALICE, updates, DIR_RIGHTS, begin).0, Reply::Done);
    let open = Request::Open {
        path: "pending".into(),
        rights: (Rights::READ | Rights::WRITE).bits(),
        how: How::CreateFile,
    };
    let (_, file) = c.call(ALICE, updates, DIR_RIGHTS, open);
    assert_eq!(c.write(&file.unwrap(), 0, b"half"), Reply::Done);
    // Neither request may commit her action half done, nor may Bob's.
    for caller in [ALICE, BOB] {
        let want = if caller == ALICE {
            Error::Invalid
        } else {
            Error::Busy
        };
        let reply = c.call(caller, updates, DIR_RIGHTS, Request::UpdateSnapshot);
        assert_eq!(failed(reply), want);
        let reply = c.call(caller, updates, DIR_RIGHTS, Request::UpdateRestore { id });
        assert_eq!(failed(reply), want);
    }
    // Her action is still hers and still open: Abort drops the half write.
    assert_eq!(
        c.call(ALICE, updates, DIR_RIGHTS, Request::Abort).0,
        Reply::Done
    );
    let open = Request::Open {
        path: "pending".into(),
        rights: Rights::READ.bits(),
        how: How::Existing,
    };
    assert_eq!(
        failed(c.call(ALICE, updates, DIR_RIGHTS, open)),
        Error::NotFound
    );
    // Outside any action the snapshot goes through again.
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateSnapshot);
    assert!(matches!(reply, Reply::Snapshot { .. }), "{reply:?}");
}

#[test]
fn an_update_snapshot_is_dropped_only_on_system_updates_and_only_once() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let updates = kabi::fs::SYSTEM_UPDATES;
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, Request::UpdateSnapshot);
    let Reply::Snapshot { id, .. } = reply else {
        panic!("{reply:?}");
    };
    let remove = Request::UpdateDrop { id };
    let reply = c.call(ALICE, kabi::fs::SYSTEM_STATE, DIR_RIGHTS, remove.clone());
    assert_eq!(failed(reply), Error::Permission);
    let begin = Request::Begin { action: 1 };
    assert_eq!(c.call(ALICE, updates, DIR_RIGHTS, begin).0, Reply::Done);
    assert_eq!(
        failed(c.call(ALICE, updates, DIR_RIGHTS, remove.clone())),
        Error::Invalid
    );
    assert_eq!(
        failed(c.call(BOB, updates, DIR_RIGHTS, remove.clone())),
        Error::Busy
    );
    assert_eq!(
        c.call(ALICE, updates, DIR_RIGHTS, Request::Abort).0,
        Reply::Done
    );
    let (reply, _) = c.call(ALICE, updates, DIR_RIGHTS, remove.clone());
    assert!(matches!(reply, Reply::Committed { .. }), "{reply:?}");
    // Gone: a second drop, and a restore from it, are refused.
    assert_eq!(
        failed(c.call(ALICE, updates, DIR_RIGHTS, remove)),
        Error::Invalid
    );
    let restore = Request::UpdateRestore { id };
    assert_eq!(
        failed(c.call(ALICE, updates, DIR_RIGHTS, restore)),
        Error::Invalid
    );
    // It stays gone across a restart.
    drop(c);
    let (mut c, _) = Client::start(&mut disk);
    let restore = Request::UpdateRestore { id };
    assert_eq!(
        failed(c.call(ALICE, updates, DIR_RIGHTS, restore)),
        Error::Invalid
    );
}

#[test]
fn the_model_store_hands_over_a_sealed_models_runs() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let sha = [0x5a; 32];
    let name: String = sha.iter().map(|b| format!("{b:02x}")).collect::<String>() + ".gguf";
    assert_eq!(c.server.model_extents(&sha), Ok(None), "no model yet");
    let len = (5 << 20) + 1234;
    let fs = &mut c.server.fs;
    fs.set_volume(MODELS.into()).unwrap();
    let mut at = 0u64;
    fs.write_sealed(ROOT, &name, len, &mut |piece: &mut [u8]| {
        for byte in piece.iter_mut() {
            *byte = (at % 251) as u8;
            at += 1;
        }
        Ok(())
    })
    .unwrap();
    fs.commit().unwrap();
    let extents = c
        .server
        .model_extents(&sha)
        .unwrap()
        .expect("the sealed model");
    let blocks: u64 = extents.iter().map(|&(_, n)| n).sum();
    assert_eq!(blocks, len.div_ceil(4096), "{extents:?}");
    assert!(extents.len() <= 3, "few runs: {extents:?}");
    // A plain file of that name is not the model.
    assert_eq!(c.server.model_extents(&[0x11; 32]), Ok(None));
}

/// H3-7, H3-10: a restore that keeps 40 long-named old versions beside their
/// files has committed before it answers, so its answer fits one message:
/// as many rows as fit, and every copy is on the disk.
#[test]
fn a_restore_with_long_names_still_answers_in_one_message() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let names: Vec<String> = (0..40)
        .map(|i| format!("{}{i:02}", "x".repeat(240)))
        .collect();
    let files: Vec<Mint> = names
        .iter()
        .map(|name| c.open(name, How::CreateFile).unwrap())
        .collect();
    // Action `txn` changes every file and a later one changes each again, so
    // the restore keeps each old version beside it as `<name> (restored)`.
    let act = |c: &mut Client<'_>, action: u64, data: &[u8]| {
        assert_eq!(c.home(Request::Begin { action }).0, Reply::Done);
        for file in &files {
            assert_eq!(c.write(file, 0, data), Reply::Done);
        }
        match c.home(Request::Commit).0 {
            Reply::Committed { generation } => generation,
            other => panic!("{other:?}"),
        }
    };
    let txn = act(&mut c, 1, b"one");
    act(&mut c, 2, b"two");
    let before = c.server.generation();
    let request = encode_request(&Request::Restore { txn, action: 3 });
    let answer = c.server.call(&Call {
        caller: ALICE,
        badge: HOME_USER,
        rights: DIR_RIGHTS,
        request: &request,
        now: c.now + 1_000,
    });
    let len = answer.reply.len();
    assert!(len <= fsproto::MAX_MESSAGE, "{len} bytes");
    let Ok(Reply::Restored { rows, generation }) = decode_reply(&answer.reply) else {
        panic!("not a Restored reply");
    };
    assert!(generation > before);
    assert!(
        !rows.is_empty() && rows.len() < names.len(),
        "{}",
        rows.len()
    );
    assert!(
        rows.iter()
            .all(|(_, o)| matches!(o, Outcome::Beside { .. }))
    );
    for name in &names {
        let beside = format!("{name} (restored)");
        assert!(c.open(&beside, How::Existing).is_ok(), "{beside}");
    }
}
