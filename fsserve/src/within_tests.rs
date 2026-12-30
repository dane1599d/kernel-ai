//! [`Request::Within`] (S3c): `fs`, not the caller, says where a moved `Dir`
//! is beneath the one asked on. A handle `fs` did not issue, a closed one, a
//! `File`, one on another volume or of another epoch, one outside, or one
//! without READ and ENUMERATE names no path.

use super::tests::{ALICE, BLOCKS, Client};
use super::*;
use fsproto::{decode_reply, encode_request};
use kaifs::MemDisk;

fn open(c: &mut Client<'_>, dir: u64, path: &str, how: How) -> Mint {
    let request = Request::Open {
        path: path.into(),
        rights: DIR_RIGHTS.bits(),
        how,
    };
    match c.call(ALICE, dir, DIR_RIGHTS, request) {
        (Reply::Opened(..), Some(mint)) => mint,
        other => panic!("{path}: {other:?}"),
    }
}

/// `Within` asked on `here` with `rights`, with what `fs` read of the moved
/// handle (`None`: nothing moved).
fn within(
    c: &mut Client<'_>,
    here: u64,
    rights: Rights,
    moved: Option<Result<(u64, Rights), Error>>,
) -> Reply {
    let bytes = encode_request(&Request::Within);
    let call = Call {
        caller: ALICE,
        badge: here,
        rights,
        request: &bytes,
        now: 1_000_000,
    };
    let answer = match moved {
        Some(moved) => c.server.call_into(&call, moved),
        None => c.server.call(&call),
    };
    decode_reply(&answer.reply).unwrap()
}

fn path(text: &str) -> Reply {
    Reply::Within { path: text.into() }
}

#[test]
fn a_moved_dir_is_named_by_its_path_beneath_the_one_asked_on() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let a = open(&mut c, HOME_USER, "a", How::Mkdir);
    let b = open(&mut c, a.badge, "b", How::Mkdir);
    let home = Some(Ok((HOME_USER, DIR_RIGHTS)));
    assert_eq!(within(&mut c, HOME_USER, DIR_RIGHTS, home), path(""));
    let at = |m: &Mint| Some(Ok((m.badge, m.rights)));
    assert_eq!(within(&mut c, HOME_USER, DIR_RIGHTS, at(&a)), path("a"));
    assert_eq!(within(&mut c, HOME_USER, DIR_RIGHTS, at(&b)), path("a/b"));
    assert_eq!(within(&mut c, a.badge, DIR_RIGHTS, at(&b)), path("b"));
    // Above the one asked on, or beside it with a name it starts with: none.
    let above = within(
        &mut c,
        a.badge,
        DIR_RIGHTS,
        Some(Ok((HOME_USER, DIR_RIGHTS))),
    );
    assert_eq!(above, Reply::Failed(Error::NotFound));
    let ab = open(&mut c, HOME_USER, "ab", How::Mkdir);
    assert_eq!(
        within(&mut c, a.badge, DIR_RIGHTS, at(&ab)),
        Reply::Failed(Error::NotFound)
    );
}

/// The path is the folder's now: a rename moves it, the trash takes it out.
#[test]
fn the_path_is_the_live_one_and_a_trashed_folder_has_none() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let a = open(&mut c, HOME_USER, "a", How::Mkdir);
    let b = open(&mut c, a.badge, "b", How::Mkdir);
    let at = |m: &Mint| Some(Ok((m.badge, m.rights)));
    let renamed = c.call(
        ALICE,
        a.badge,
        DIR_RIGHTS,
        Request::Rename {
            from: "b".into(),
            to: "c".into(),
        },
    );
    assert_eq!(renamed.0, Reply::Done);
    assert_eq!(within(&mut c, HOME_USER, DIR_RIGHTS, at(&b)), path("a/c"));
    let trashed = c.call(
        ALICE,
        HOME_USER,
        DIR_RIGHTS,
        Request::Trash { name: "a".into() },
    );
    assert_eq!(trashed.0, Reply::Done);
    assert_eq!(
        within(&mut c, HOME_USER, DIR_RIGHTS, at(&b)),
        Reply::Failed(Error::NotFound)
    );
    assert_eq!(
        within(&mut c, HOME_USER, DIR_RIGHTS, at(&a)),
        Reply::Failed(Error::NotFound)
    );
}

#[test]
fn a_handle_fs_did_not_issue_or_cannot_read_names_no_path() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let a = open(&mut c, HOME_USER, "a", How::Mkdir);
    let file = open(&mut c, a.badge, "x", How::CreateFile);
    // Another server's, or closed: what ENDPOINT_BADGE said is the answer.
    for why in [Error::Permission, Error::Invalid] {
        assert_eq!(
            within(&mut c, HOME_USER, DIR_RIGHTS, Some(Err(why))),
            Reply::Failed(why)
        );
    }
    // None moved, or a File.
    assert_eq!(
        within(&mut c, HOME_USER, DIR_RIGHTS, None),
        Reply::Failed(Error::Invalid)
    );
    let as_file = Some(Ok((file.badge, DIR_RIGHTS)));
    assert_eq!(
        within(&mut c, HOME_USER, DIR_RIGHTS, as_file),
        Reply::Failed(Error::Invalid)
    );
    // Another volume's folder: `/system/state` is in the system volume.
    let state = Some(Ok((kabi::fs::SYSTEM_STATE, DIR_RIGHTS)));
    assert_eq!(
        within(&mut c, HOME_USER, DIR_RIGHTS, state),
        Reply::Failed(Error::Invalid)
    );
    // Another disk's epoch: the same object, but not this disk's.
    let mut old = kabi::fs::Badge::parse(a.badge);
    old.epoch = old.epoch.wrapping_add(1) & kabi::fs::EPOCH_MASK;
    let stale = Some(Ok((old.raw(), DIR_RIGHTS)));
    assert_eq!(
        within(&mut c, HOME_USER, DIR_RIGHTS, stale),
        Reply::Failed(Error::NotFound)
    );
}

#[test]
fn both_dirs_need_read_and_enumerate() {
    let mut disk = MemDisk::new(BLOCKS);
    let (mut c, _) = Client::start(&mut disk);
    let a = open(&mut c, HOME_USER, "a", How::Mkdir);
    for lacking in [Rights::READ, Rights::ENUMERATE] {
        let moved = Some(Ok((a.badge, DIR_RIGHTS.difference(lacking))));
        assert_eq!(
            within(&mut c, HOME_USER, DIR_RIGHTS, moved),
            Reply::Failed(Error::Permission)
        );
        let here = DIR_RIGHTS.difference(lacking);
        let moved = Some(Ok((a.badge, DIR_RIGHTS)));
        assert_eq!(
            within(&mut c, HOME_USER, here, moved),
            Reply::Failed(Error::Permission)
        );
    }
}
