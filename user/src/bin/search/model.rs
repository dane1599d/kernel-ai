//! The embedder in `/embedder` on the `models` volume (`dir=embedder`, read
//! only): mapped only after its SHA-256 matches `semindex`'s pin (`checked`,
//! never `checked_as`, which no shipped build has), into memory reserved
//! under this line's page quota, and given back when the embedder is dropped
//! (5 idle minutes, `searchcore::IDLE_NS`).
//!
//! The index embeds only once the file there was hashed whole and is the
//! pinned one, and admission has room for it: until then it stays keyword
//! only, as with no file at all. Each version of the file (its object, the
//! generation that last changed it, its time and size) is probed for room and
//! then hashed once, a slice a turn of the service's loop, and the version
//! that was hashed is kept on the `index` volume (`semindex::pinfile`), so a
//! restart opens the index for the embedder at once, with no hash. The pin
//! file is a hint: the model is made from the bytes hashed again as mapped.

use crate::lease::Llm;
use crate::store::Volume;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use core::cell::Cell;
use fsproto::{Reply, Request};
use kabi::handle::{Handle, Rights};
use quant::Tier;
use searchcore::{Leased, Models, Store};
use semindex::pinfile;
use semindex::qwen::{self, DIMS, NAME, Qwen3Embedder};
use semindex::{EmbedError, Embedder, EmbedderId};
use sha2::{Digest as _, Sha256};
use user::kaifs::{ask, open, read_at};
use user::{println, sys};

/// The embedder's file in `/embedder`.
pub const FILE: &str = "qwen3-embedding-0.6b.gguf";
/// The context a text is embedded in: a chunk's 400 tokens, with room.
const CONTEXT: usize = 1024;
const PAGE: u64 = 4096;
/// Bytes read at a time while the file is hashed.
const HASH_STEP: usize = 64 << 10;
/// How long one turn of the service's loop hashes before it serves requests
/// again: the 639 MB file takes many turns, and `status` is answered between.
const HASH_SLICE_NS: u64 = 50 * 1_000_000;
/// How long a version admission had no room for, or that could not be hashed,
/// waits before it is tried again.
const NO_ROOM_NS: u64 = 5 * 60 * 1_000_000_000;

/// One version of the embedder's file: [`pinfile::Version`].
pub type Version = pinfile::Version;

/// A hash of the file begun and not finished: the handle stays open between
/// turns, and the hash is of the one version it was begun on.
struct Hashing {
    version: Version,
    file: Handle,
    at: u64,
    sha: Sha256,
}

impl Drop for Hashing {
    fn drop(&mut self) {
        let _ = sys::handle_close(self.file);
    }
}

#[derive(Default)]
pub struct Embedders {
    /// `/embedder`'s `Dir`, if the line has one.
    pub dir: Option<Handle>,
    /// The pin file on the `index` volume, if the line has the volume.
    pin_file: Option<Volume>,
    /// The version hashed whole and found to be the pinned one.
    pinned: Cell<Option<Version>>,
    /// The last version hashed, pinned or not: none is hashed twice.
    hashed: Option<Version>,
    /// The hash under way.
    hashing: Option<Hashing>,
    /// The version admission had no room for, or that could not be hashed, and
    /// when.
    no_room: Cell<Option<(Version, u64)>>,
    failed: Option<(Version, u64)>,
    /// The room admission gave, for the version it was asked of, kept for the
    /// load that follows.
    room: Cell<Option<(Version, Region)>>,
    /// Whether the model is mapped: its region is the room, so none is asked.
    mapped: Rc<Cell<bool>>,
}

impl Embedders {
    /// The embedder in `dir`, with the pin file `index`'s volume holds: a file
    /// there that is the version the pin names is the pinned one with no hash,
    /// so the index opens as it was made. The model is still checked whole as
    /// it is mapped.
    pub fn new(dir: Option<Handle>, index: Handle) -> Self {
        let mut pin_file = Volume::pin(index);
        let embedders = Self {
            dir,
            ..Self::default()
        };
        let kept = pin_file.load().unwrap_or_default();
        if let Ok(Some(now)) = embedders.present()
            && pinfile::pins(&kept, &qwen::SHA256, now)
        {
            embedders.pinned.set(Some(now));
        }
        Self {
            hashed: embedders.pinned.get(),
            pin_file: Some(pin_file),
            ..embedders
        }
    }

    /// The file's version, `None` when there is none, or `Err` when `fs` could
    /// not say: the caller then changes nothing. A room kept for another
    /// version, or for a file that is gone, is given back.
    pub fn present(&self) -> Result<Option<Version>, String> {
        let Some(dir) = self.dir else {
            return Ok(None);
        };
        let Some(file) = open(dir, FILE, fsproto::How::Existing, Rights::READ)? else {
            self.forget_room(None);
            return Ok(None);
        };
        let stat = stat(file);
        let _ = sys::handle_close(file);
        let version = stat.map(|stat| (stat.size > 0).then_some(version_of(&stat)))?;
        self.forget_room(version);
        Ok(version)
    }

    /// A reservation kept for a version that is not `now` goes: the file went
    /// or was replaced, and the memory is not held for it.
    fn forget_room(&self, now: Option<Version>) {
        if let Some((held, region)) = self.room.take()
            && Some(held) == now
        {
            self.room.set(Some((held, region)));
        }
    }

    /// Whether the hash of the file is under way.
    pub fn hashing(&self) -> bool {
        self.hashing.is_some()
    }

    /// Whether the index should embed with `version`: `Some(true)` once it is
    /// the pinned file and admission has room for it; `Some(false)` when it is
    /// not, or no room; `None` while its hash is under way. Admission is asked
    /// before the file is hashed, and the hash goes a slice a call, so the
    /// service answers between; it is of the version the file has when it
    /// begins and again at its end, and of no other. An index that embeds with
    /// the version already keeps it, with no room asked for.
    pub fn usable(&mut self, version: Version, embeds: bool) -> Option<bool> {
        if embeds && self.pinned.get() == Some(version) {
            return Some(true);
        }
        if self.hashed != Some(version) {
            if self.hashing.as_ref().is_some_and(|h| h.version != version) {
                self.hashing = None;
            }
            let now = sys::time_ns();
            let waiting = |at: Option<(Version, u64)>| {
                at.is_some_and(|(v, at)| v == version && now.saturating_sub(at) < NO_ROOM_NS)
            };
            if waiting(self.failed) || waiting(self.no_room.get()) {
                return Some(false);
            }
            if self.hashing.is_none() && !self.room_for(version) {
                return Some(false);
            }
            match self.hash_slice(version) {
                Ok(None) => return None,
                Ok(Some(true)) => {
                    self.hashed = Some(version);
                    self.pinned.set(Some(version));
                    self.keep_pin(version);
                }
                Ok(Some(false)) => {
                    self.hashed = Some(version);
                    self.room.take();
                    println!("search: /embedder/{FILE} is not the pinned file; keyword only")
                }
                Err(why) => {
                    // Tried again after a wait, not at the next look.
                    self.failed = Some((version, now));
                    println!("search: /embedder/{FILE} could not be hashed: {why}");
                    return Some(false);
                }
            }
        }
        Some(self.pinned.get() == Some(version) && self.room_for(version))
    }

    /// Writes the pin file: this version of the file is the pinned one.
    fn keep_pin(&mut self, version: Version) {
        let text = pinfile::encode(version, &qwen::SHA256);
        if let Some(pin_file) = self.pin_file.as_mut()
            && let Err(why) = pin_file.replace(text.as_bytes())
        {
            println!("search: the embedder's pin was not kept: {why}");
        }
    }

    /// Hashes the file for up to [`HASH_SLICE_NS`] more: `Some` once all of it
    /// was, whether it is the pin; `None` while more is left. The handle's
    /// own stat must be `version` when the hash begins and when it ends.
    fn hash_slice(&mut self, version: Version) -> Result<Option<bool>, String> {
        if self.hashing.is_none() {
            let dir = self.dir.ok_or("no /embedder")?;
            let file = open(dir, FILE, fsproto::How::Existing, Rights::READ)?
                .ok_or("the embedder's file is gone")?;
            let begun = Hashing {
                version,
                file,
                at: 0,
                sha: Sha256::new(),
            };
            // The file the handle is, and not the one the version was read from.
            if version_of(&stat(file)?) != version {
                return Err(String::from("the file changed before it was hashed"));
            }
            self.hashing = Some(begun);
        }
        let began = sys::time_ns();
        let mut buf = alloc::vec![0u8; HASH_STEP];
        let hashing = self.hashing.as_mut().ok_or("no hash under way")?;
        while hashing.at < version.size {
            if sys::time_ns().saturating_sub(began) >= HASH_SLICE_NS {
                return Ok(None);
            }
            let want = HASH_STEP.min((version.size - hashing.at) as usize);
            match read_at(hashing.file, hashing.at, &mut buf[..want]) {
                Ok(0) => return Err(self.give_up("the file was cut short")),
                Ok(got) => {
                    hashing.sha.update(&buf[..got]);
                    hashing.at += got as u64;
                }
                Err(why) => return Err(self.give_up(&why)),
            }
        }
        // Whole, and still the version it was begun on.
        let done = self.hashing.take().ok_or("no hash under way")?;
        if version_of(&stat(done.file)?) != version {
            return Err(String::from("the file changed while it was hashed"));
        }
        Ok(Some(
            done.sha.clone().finalize().as_slice() == qwen::SHA256.as_slice(),
        ))
    }

    /// Drops the hash under way, with `why`.
    fn give_up(&mut self, why: &str) -> String {
        self.hashing = None;
        String::from(why)
    }

    /// Whether admission has room for `version`: a reservation of its size,
    /// kept for the load. None is asked while the model is mapped (its region
    /// is the room), and a refusal is asked again only after [`NO_ROOM_NS`].
    fn room_for(&self, version: Version) -> bool {
        if self.mapped.get() {
            return true;
        }
        let now = sys::time_ns();
        if let Some((refused, at)) = self.no_room.get()
            && refused == version
            && now.saturating_sub(at) < NO_ROOM_NS
        {
            return false;
        }
        if let Some((held, region)) = self.room.take()
            && held == version
            && region.len >= version.size
        {
            self.room.set(Some((held, region)));
            return true;
        }
        match Region::reserve(version.size) {
            Ok(region) => {
                self.room.set(Some((version, region)));
                true
            }
            Err(why) => {
                println!("search: {why}; keyword only for now");
                self.no_room.set(Some((version, now)));
                false
            }
        }
    }

    /// The current file, if it is the version hashed and pinned.
    fn pinned_now(&self) -> Option<Version> {
        let now = self.present().ok()??;
        (self.pinned.get() == Some(now)).then_some(now)
    }
}

/// `file`'s stat.
fn stat(file: Handle) -> Result<fsproto::Stat, String> {
    match ask(file, Request::Stat)? {
        (Reply::Stat(stat), _) => Ok(stat),
        other => Err(format!("the embedder's stat: {other:?}")),
    }
}

fn version_of(stat: &fsproto::Stat) -> Version {
    Version {
        object: stat.object,
        changed: stat.changed,
        mtime: stat.mtime,
        size: stat.size,
    }
}

impl Models for Embedders {
    /// The pinned embedder's, once the file there was hashed and found to be
    /// it: what the index's vectors are to come from.
    fn id(&self) -> Option<EmbedderId> {
        self.pinned_now().map(|_| EmbedderId {
            name: String::from(NAME),
            sha256: qwen::SHA256,
            dims: DIMS,
        })
    }

    /// Admission's answer for the pinned file now there.
    fn room(&self) -> bool {
        match self.pinned_now() {
            Some(version) => self.room_for(version),
            None => false,
        }
    }

    fn load(&mut self) -> Result<Box<dyn Embedder>, String> {
        let version = self
            .pinned_now()
            .ok_or("the embedder's file is not the one hashed")?;
        let size = version.size;
        let dir = self.dir.ok_or("no /embedder")?;
        let region = match self.room.take() {
            Some((held, region)) if held == version && region.len >= size => region,
            _ => Region::reserve(size)?,
        };
        let file = open(dir, FILE, fsproto::How::Existing, Rights::READ)?
            .ok_or("the embedder's file is gone")?;
        // SAFETY: the region is committed read-write for `size` bytes and lives
        // until `Mapped` drops it, after everything that borrows it.
        let bytes: &'static mut [u8] =
            unsafe { core::slice::from_raw_parts_mut(region.at as *mut u8, size as usize) };
        let read = read_at(file, 0, bytes);
        let _ = sys::handle_close(file);
        if read? != bytes.len() {
            return Err(String::from("the embedder's file was cut short"));
        }
        let bytes: &'static [u8] = bytes;
        // Hashed again as mapped: the model and its tokenizer are made from
        // the checked bytes alone.
        let checked = qwen::checked(bytes, &mut || {})
            .map_err(|why| format!("the embedder's file is not the pinned one: {why:?}"))?;
        let inner = Qwen3Embedder::new(&checked, Tier::best(), CONTEXT, DIMS)
            .map_err(|e| format!("the embedder cannot run: {e:?}"))?;
        let leased = Leased::new(inner, Llm::new()).map_err(|e| format!("{e:?}"))?;
        self.mapped.set(true);
        Ok(Box::new(Mapped {
            leased,
            _region: region,
            mapped: Rc::clone(&self.mapped),
        }))
    }
}

/// Memory reserved and committed for the model, given back when dropped.
struct Region {
    at: u64,
    len: u64,
}

impl Region {
    fn reserve(bytes: u64) -> Result<Self, String> {
        let len = bytes.div_ceil(PAGE) * PAGE;
        let at = sys::mem_reserve(len).map_err(|e| format!("no room for the embedder: {e:?}"))?;
        if let Err(e) = sys::mem_commit(at, len) {
            let _ = sys::mem_release(at);
            return Err(format!(
                "admission refused the embedder's {len} bytes: {e:?}"
            ));
        }
        Ok(Self { at, len })
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        let _ = sys::mem_release(self.at);
    }
}

/// The mapped embedder, which borrows the region: fields drop in order, so
/// the embedder goes first.
struct Mapped {
    leased: Leased<'static, Llm>,
    _region: Region,
    /// Said false when the model is unmapped, so admission is asked again.
    mapped: Rc<Cell<bool>>,
}

impl Drop for Mapped {
    fn drop(&mut self) {
        self.mapped.set(false);
    }
}

impl Embedder for Mapped {
    fn id(&self) -> EmbedderId {
        self.leased.id()
    }

    fn embed_document(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        self.leased.embed_document(text, out)
    }

    fn embed_query(&mut self, text: &str, out: &mut [f32]) -> Result<(), EmbedError> {
        self.leased.embed_query(text, out)
    }

    fn held_back(&self) -> bool {
        self.leased.held_back()
    }

    fn resume(&mut self) {
        self.leased.resume();
    }
}
