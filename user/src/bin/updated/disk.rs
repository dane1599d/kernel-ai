//! An update from the update disk (ADR 0008 §12): the disk holds a copy of the
//! TUF repository as a `kai-bundle 1` (`metadata/<role>.json` and
//! `targets/slot.img`, under its own path since a bundle path is at most 64
//! bytes), and `updated` checks it exactly as it will a
//! download from P5 on: `kaituf` refreshes from the root this slot was built
//! with, finds `slot.img`, and the release it names must be newer than every
//! release this machine has committed. The image then goes into the other slot,
//! marked Updating first so a half-written slot never boots. Its first piece is
//! written last, once the slot is read back and its SHA-256 matches, and only
//! then does the slot become a trial.

use crate::folders::{self, Folders};
use crate::window::Staged;
use crate::{pause, record, restore, set, slot_of};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use bootslot::Nv;
use kabi::handle::Handle;
use kabi::update::{DISK, MAX_IO, SECTOR};
use kaituf::Error as TufError;
use kaituf::meta::Root;
use kaituf::updater::{Cache, Remote, Updater};
use sha2::{Digest, Sha256};
use updatenet::{blocks, plan};
use user::{println, sys};

/// The target an update disk carries.
pub const TARGET: &str = "slot.img";
/// The most a root may be, as `kaituf`'s limit.
const ROOT_MAX: usize = kaituf::updater::ROOT_MAX as usize;

/// The update disk's bundle table, read once.
struct Repo {
    handle: Handle,
    table: Vec<u8>,
    total: u64,
}

impl Repo {
    fn open(handle: Handle) -> Result<Repo, String> {
        let info = sys::slot_info(handle, DISK).map_err(|e| format!("no update disk: {e:?}"))?;
        let total = info.sectors * SECTOR;
        let head = read(handle, 0, kaibundle::HEADER_BYTES as u64)?;
        let size = kaibundle::table_bytes(&head).map_err(|e| format!("update disk: {e:?}"))?;
        let table = read(handle, 0, size as u64)?;
        Ok(Repo {
            handle,
            table,
            total,
        })
    }

    fn entry(&self, path: &str) -> Option<kaibundle::TableEntry<'_>> {
        let count = (self.table.len() - kaibundle::HEADER_BYTES) / kaibundle::ENTRY_BYTES;
        (0..count)
            .filter_map(|i| kaibundle::table_entry(&self.table, i, self.total).ok())
            .find(|e| e.path == path)
    }
}

/// `len` bytes from byte `offset` (a sector boundary) of the update disk.
fn read(handle: Handle, offset: u64, len: u64) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut buf = vec![0u8; MAX_IO as usize];
    let (mut at, end) = (offset, offset + len);
    while at < end {
        let want = (end - at).min(MAX_IO).next_multiple_of(SECTOR);
        let chunk = &mut buf[..want as usize];
        sys::slot_read(handle, DISK, at / SECTOR, chunk)
            .map_err(|e| format!("reading the update disk: {e:?}"))?;
        let take = (end - at).min(want) as usize;
        out.extend_from_slice(&chunk[..take]);
        at += take as u64;
    }
    Ok(out)
}

impl Remote for Repo {
    fn fetch(&mut self, name: &str, max: u64) -> Result<Option<Vec<u8>>, TufError> {
        let Some(entry) = self.entry(&format!("metadata/{name}")) else {
            return Ok(None);
        };
        if entry.length > max {
            return Err(TufError::TooLarge(name.into()));
        }
        let (offset, length) = (entry.offset, entry.length);
        read(self.handle, offset, length)
            .map(Some)
            .map_err(TufError::Io)
    }
}

/// The verified metadata: `/system/trust/<role>.json` when `kai-data` is there
/// (ADR 0008 §7's cache, so the next refresh starts from the newest root and
/// refuses replayed metadata), and this refresh's copies in memory. The root
/// starts as the newer of `/system/trust`'s and the slot's own.
pub(crate) struct Trust {
    memory: BTreeMap<String, Vec<u8>>,
    dir: Option<Handle>,
}

/// The top-level roles, read from `/system/trust` before the refresh starts.
const ROLES: [&str; 4] = ["root", "timestamp", "snapshot", "targets"];

impl Trust {
    /// `dir`'s copies of [`ROLES`]. A read that fails refuses the update: taken
    /// as "nothing cached", it would let an older root or a replayed timestamp
    /// through.
    fn open(dir: Option<Handle>) -> Result<Trust, String> {
        let mut memory = BTreeMap::new();
        if let Some(dir) = dir {
            for role in ROLES {
                let name = format!("{role}.json");
                let read = folders::read(dir, &name)
                    .map_err(|e| format!("refused: /system/trust/{name}: {e}"))?;
                if let Some(bytes) = read {
                    memory.insert(role.into(), bytes);
                }
            }
        }
        Ok(Trust { memory, dir })
    }
}

/// The version of a root's bytes, or `None` if they do not parse.
fn root_version(bytes: &[u8]) -> Option<u64> {
    Root::parse(bytes).ok().map(|root| root.version)
}

impl Cache for Trust {
    fn load(&mut self, role: &str) -> Result<Option<Vec<u8>>, TufError> {
        if let Some(bytes) = self.memory.get(role) {
            return Ok(Some(bytes.clone()));
        }
        let Some(dir) = self.dir else {
            return Ok(None);
        };
        // A copy that cannot be read is an error, never "nothing kept".
        let bytes = folders::read(dir, &format!("{role}.json")).map_err(TufError::Io)?;
        if let Some(bytes) = &bytes {
            self.memory.insert(role.into(), bytes.clone());
        }
        Ok(bytes)
    }

    fn save(&mut self, role: &str, bytes: &[u8]) -> Result<(), TufError> {
        self.memory.insert(role.into(), bytes.into());
        match self.dir {
            Some(dir) => folders::write(dir, &format!("{role}.json"), bytes).map_err(TufError::Io),
            None => Ok(()),
        }
    }
}

/// What an update of either kind starts from: the date, the folders `updated`
/// holds, and the cache of verified metadata with the newer of the slot's own
/// root and `/system/trust`'s in it.
pub(crate) struct Trusted {
    pub dirs: Folders,
    pub cache: Trust,
    pub now: u64,
}

/// The slot's own root (TRUST_ROOT) and the date (TRUST_TIME), the folders, and
/// the cache seeded as ADR 0008 §7 says.
pub(crate) fn trusted(handle: Handle) -> Result<Trusted, String> {
    let mut root = vec![0u8; ROOT_MAX];
    let len = sys::trust_root(handle, &mut root).map_err(|e| format!("TRUST_ROOT: {e:?}"))?;
    root.truncate(len);
    let now = sys::trust_time(handle).map_err(|e| format!("TRUST_TIME: {e:?}"))?;
    let dirs = Folders::from_startup()?;
    let mut cache = Trust::open(dirs.trust)?;
    // The newer root wins (ADR 0008 §7): an older one would let keys a rotation
    // revoked sign the chain again. At the same version the cached one stays.
    let own = root_version(&root).ok_or("refused: the slot's own root does not parse")?;
    let cached = cache
        .memory
        .get("root")
        .and_then(|bytes| root_version(bytes));
    match cached {
        Some(version) if version >= own => {
            println!("updated: the trusted root is /system/trust's, version {version}");
        }
        _ => {
            println!("updated: the trusted root is the slot's own, version {own}");
            cache.save("root", &root).map_err(|e| format!("{e}"))?;
        }
    }
    Ok(Trusted { dirs, cache, now })
}

/// `step=update`: stages the update disk's release into the other slot, and
/// restarts into it at once when `restart_now`; otherwise its one-shot is set
/// and the restart waits (`window.rs`).
/// `agreed` gets the release and version once every check passed; its error stops it there.
pub fn update(
    handle: Handle,
    restart_now: bool,
    agreed: impl FnOnce(u32, &str) -> Result<(), String>,
) -> Result<Staged, String> {
    let mut repo = Repo::open(handle)?;
    let Trusted {
        dirs,
        mut cache,
        now,
    } = trusted(handle)?;
    let (target, file) = {
        let mut updater = Updater::new(&mut repo, &mut cache, now).map_err(|e| format!("{e}"))?;
        updater.refresh().map_err(|e| format!("refused: {e}"))?;
        // Only the top-level role signs the release, never a delegation.
        let target = updater
            .top_level_target(TARGET)
            .map_err(|e| format!("refused: {e}"))?
            .ok_or("refused: the repository has no slot.img")?;
        let file = format!("targets/{}", target.path);
        (target, file)
    };
    let release_seq = target.custom["kai"]["release_seq"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or("refused: slot.img names no release_seq")?;
    println!(
        "updated: the update disk's repository verifies: {TARGET} is release {release_seq}, {} bytes",
        target.length
    );
    let want = target
        .hashes
        .iter()
        .find(|(alg, _)| alg == "sha256")
        .map(|(_, digest)| digest.clone())
        .ok_or("refused: slot.img has no sha256")?;
    let info = sys::slot_info(handle, 1).map_err(|e| format!("SLOT_INFO: {e:?}"))?;
    let active = slot_of(info.active)?;
    let other = active.other().ok_or("this boot runs in R")?;
    let mut nv = Nv {
        record: record(handle)?,
        one_shot: Some(active),
    };
    // From a trial, the other slot may be the only committed one: staging it
    // would leave nothing to fall back to.
    if !bootslot::may_stage(&nv.record, active) {
        return Err(format!(
            "refused: {active:?} is a trial and {other:?} is committed; staging {other:?} would leave nothing to fall back to"
        ));
    }
    let newest = nv
        .record
        .slot(active)
        .release_seq
        .max(nv.record.min_release_seq);
    if release_seq <= newest {
        return Err(format!(
            "refused: release {release_seq} is not newer than {newest} (anti-rollback)"
        ));
    }
    let entry = repo
        .entry(&file)
        .ok_or_else(|| format!("refused: the update disk has no {file}"))?;
    let (offset, length) = (entry.offset, entry.length);
    let room = sys::slot_info(handle, other as u64)
        .map_err(|e| format!("SLOT_INFO: {e:?}"))?
        .sectors
        * SECTOR;
    // The last write is whole blocks, and never stages an empty slot.
    if length != target.length || !blocks::fits(length, room) {
        return Err(format!(
            "refused: {file} is {}, the target {} and the slot {room}",
            blocks::shown(length),
            target.length
        ));
    }
    // The signed `tag` is the version, if it is short enough for a question.
    let tag = target.custom["kai"]["tag"].as_str();
    let tag = tag.filter(|tag| plan::tag_ok(tag) && tag.len() <= 16);
    agreed(release_seq, tag.unwrap_or(&format!("{release_seq}")))?;
    bootslot::stage_begin(&mut nv, other);
    set(handle, &nv, false)?;
    let started = sys::time_ns();
    let first = read(handle, offset, length.min(MAX_IO))?;
    // On an error the slot stays Updating: it never boots, and the next update rewrites it.
    let start = |piece: &[u8]| write_start(handle, other as u64, piece);
    blocks::start_last(&first, start, || {
        let got = stream(handle, offset, length, other as u64, &first)?;
        let same = (got[..] == want[..]).then_some(());
        let why = "does not match its signed sha256";
        same.ok_or_else(|| format!("refused: {TARGET} {why}; {other:?} stays unbootable"))
    })?;
    let ms = (sys::time_ns() - started) / 1_000_000;
    println!("updated: wrote release {release_seq} into {other:?} and checked its sha256, {ms} ms");
    if dirs.trust.is_some() {
        println!("updated: the verified metadata is in /system/trust");
    }
    // Before the new slot's first boot: if it fails before it commits, the old
    // slot boots on this snapshot of `system` (ADR 0008 §10). `home` is never in it.
    let mut snapshot = None;
    if let Some(updates) = dirs.updates {
        let id = folders::update_snapshot(updates)?;
        snapshot = Some(id);
        println!("updated: took update snapshot {id} of the system volume");
        let pending = bootslot::pending::Pending {
            snapshot: id,
            slot: other,
            release_seq,
        };
        restore::record_pending(updates, pending)?;
    }
    bootslot::stage_end(&mut nv, other, release_seq);
    bootslot::restart_into(&mut nv, other);
    if restart_now {
        println!("updated: restarting into {other:?}");
    }
    let staged = set(handle, &nv, restart_now);
    if staged.is_err()
        && let Some(updates) = dirs.updates
    {
        // BOOTREC_SET writes the record before the one-shot, so a failure may
        // have left the record staging the slot. Only while it is still
        // Updating, so it never boots, is the restore point given up.
        let updating =
            record(handle).is_ok_and(|now| now.slot(other).reason == bootslot::Reason::Updating);
        if updating {
            let _ = folders::write(updates, restore::PENDING, b"");
            if let Some(id) = snapshot {
                restore::drop_snapshot(updates, id);
            }
        } else {
            println!(
                "updated: the record stages {other:?} though BOOTREC_SET failed; the restore point stays"
            );
        }
    }
    staged.map(|()| Staged {
        slot: other,
        release_seq,
    })
}

/// Writes slot `to`'s first piece, zero past `start`, flushes it and reads it back.
fn write_start(handle: Handle, to: u64, start: &[u8]) -> Result<(), String> {
    let (mut piece, mut back) = (vec![0u8; MAX_IO as usize], vec![0u8; MAX_IO as usize]);
    piece[..start.len()].copy_from_slice(start);
    sys::slot_write(handle, to, 0, &piece).map_err(|e| format!("SLOT_WRITE: {e:?}"))?;
    sys::slot_flush(handle, to).map_err(|e| format!("SLOT_FLUSH: {e:?}"))?;
    sys::slot_read(handle, to, 0, &mut back).map_err(|e| format!("SLOT_READ: {e:?}"))?;
    let same = (back == piece).then_some(());
    same.ok_or("the slot's start does not read back as written".into())
}

/// Copies `length` bytes from `at` of the update disk, all but their `first`
/// piece, into slot `to` and flushes it, then reads the slot back and returns the
/// SHA-256 of `first` and the rest: the read-back hash ADR 0008's *stage* asks for.
fn stream(handle: Handle, at: u64, length: u64, to: u64, first: &[u8]) -> Result<Vec<u8>, String> {
    let (mut from, mut buf) = (vec![0u8; MAX_IO as usize], vec![0u8; MAX_IO as usize]);
    let mut done = first.len() as u64;
    while done < length {
        let want = (length - done).min(MAX_IO);
        let read = &mut from[..want.next_multiple_of(SECTOR) as usize];
        sys::slot_read(handle, DISK, (at + done) / SECTOR, read)
            .map_err(|e| format!("reading the update disk: {e:?}"))?;
        // A last partial block is written whole, zero past the image's end.
        let image = &from[..want as usize];
        blocks::write_blocks(done, image, &mut buf, |sector, piece| {
            let wrote = sys::slot_write(handle, to, sector, piece);
            wrote.map(|_| ()).map_err(|e| format!("SLOT_WRITE: {e:?}"))
        })?;
        done += want;
        pause(done / SECTOR);
    }
    sys::slot_flush(handle, to).map_err(|e| format!("SLOT_FLUSH: {e:?}"))?;
    let mut hash = Sha256::new_with_prefix(first);
    let mut done = first.len() as u64;
    while done < length {
        let want = (length - done).min(MAX_IO);
        let chunk = &mut buf[..want.next_multiple_of(SECTOR) as usize];
        sys::slot_read(handle, to, done / SECTOR, chunk)
            .map_err(|e| format!("SLOT_READ: {e:?}"))?;
        hash.update(&chunk[..want as usize]);
        done += want;
        pause(done / SECTOR);
    }
    Ok(hash.finalize().to_vec())
}
