//! The embedder in `/embedder` on the `models` volume (`dir=embedder`, read
//! only): mapped only after its SHA-256 matches `semindex`'s pin (`checked`,
//! never `checked_as`, which no shipped build has), into memory reserved
//! under this line's page quota, and given back when the embedder is dropped
//! (5 idle minutes, `searchcore::IDLE_NS`).
//!
//! The index embeds only once the file there was hashed whole and is the
//! pinned one, and admission has room for it: until then it stays keyword
//! only, as with no file at all. Each version of the file (its object and
//! the generation that last changed it) is hashed once and probed for room
//! once.

use crate::lease::Llm;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use core::cell::Cell;
use fsproto::{Reply, Request};
use kabi::handle::{Handle, Rights};
use quant::Tier;
use searchcore::{Leased, Models};
use semindex::qwen::{self, DIMS, NAME, Qwen3Embedder};
use semindex::{EmbedError, Embedder, EmbedderId};
use user::kaifs::{ask, open, read_at};
use user::{println, sys};

/// The embedder's file in `/embedder`.
pub const FILE: &str = "qwen3-embedding-0.6b.gguf";
/// The context a text is embedded in: a chunk's 400 tokens, with room.
const CONTEXT: usize = 1024;
const PAGE: u64 = 4096;
/// Bytes read at a time while the file is hashed.
const HASH_STEP: usize = 64 << 10;
/// How long a version admission had no room for waits before it is asked
/// again.
const NO_ROOM_NS: u64 = 5 * 60 * 1_000_000_000;

/// One version of the embedder's file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Version {
    object: u64,
    changed: u64,
    size: u64,
}

#[derive(Default)]
pub struct Embedders {
    /// `/embedder`'s `Dir`, if the line has one.
    pub dir: Option<Handle>,
    /// The version hashed whole and found to be the pinned one.
    pinned: Cell<Option<Version>>,
    /// The last version hashed, pinned or not: none is hashed twice.
    hashed: Option<Version>,
    /// The version admission had no room for, and when.
    no_room: Cell<Option<(Version, u64)>>,
    /// The room admission gave, kept for the load that follows.
    room: Cell<Option<Region>>,
}

impl Embedders {
    pub fn new(dir: Option<Handle>) -> Self {
        Self {
            dir,
            ..Self::default()
        }
    }

    /// The file's version, `None` when there is none, or `Err` when `fs` could
    /// not say: the caller then changes nothing.
    pub fn present(&self) -> Result<Option<Version>, String> {
        let Some(dir) = self.dir else {
            return Ok(None);
        };
        let Some(file) = open(dir, FILE, fsproto::How::Existing, Rights::READ)? else {
            return Ok(None);
        };
        let stat = ask(file, Request::Stat);
        let _ = sys::handle_close(file);
        match stat? {
            (Reply::Stat(stat), _) => Ok((stat.size > 0).then_some(Version {
                object: stat.object,
                changed: stat.changed,
                size: stat.size,
            })),
            other => Err(format!("the embedder's stat: {other:?}")),
        }
    }

    /// Whether the index should embed with `version`: it is hashed (once) and
    /// is the pinned file, and admission has room for it. An index that embeds
    /// with it already keeps it, with no room asked for.
    pub fn usable(&mut self, version: Version, embeds: bool) -> bool {
        if embeds && self.pinned.get() == Some(version) {
            return true;
        }
        if self.hashed != Some(version) {
            self.hashed = Some(version);
            match self.hash(version) {
                Ok(true) => self.pinned.set(Some(version)),
                Ok(false) => {
                    println!("search: /embedder/{FILE} is not the pinned file; keyword only")
                }
                Err(why) => {
                    // Tried again at the next look.
                    self.hashed = None;
                    println!("search: /embedder/{FILE} could not be hashed: {why}");
                }
            }
        }
        self.pinned.get() == Some(version) && self.room()
    }

    /// Whether the file's SHA-256 is the pin, read [`HASH_STEP`] at a time.
    fn hash(&self, version: Version) -> Result<bool, String> {
        use sha2::{Digest as _, Sha256};
        let dir = self.dir.ok_or("no /embedder")?;
        let file = open(dir, FILE, fsproto::How::Existing, Rights::READ)?
            .ok_or("the embedder's file is gone")?;
        let mut hash = Sha256::new();
        let mut buf = alloc::vec![0u8; HASH_STEP];
        let mut at = 0;
        let read = loop {
            if at >= version.size {
                break Ok(());
            }
            match read_at(file, at, &mut buf) {
                Ok(0) => break Err(String::from("the file was cut short")),
                Ok(got) => {
                    let got = got.min((version.size - at) as usize);
                    hash.update(&buf[..got]);
                    at += got as u64;
                }
                Err(why) => break Err(why),
            }
        };
        let _ = sys::handle_close(file);
        read?;
        Ok(hash.finalize().as_slice() == qwen::SHA256.as_slice())
    }

    /// The current file, if it is the version hashed and pinned.
    fn pinned_now(&self) -> Option<Version> {
        let now = self.present().ok()??;
        (self.pinned.get() == Some(now)).then_some(now)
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

    /// Admission's answer: a reservation of the file's size committed, and
    /// kept for the load. A refusal is asked again only after [`NO_ROOM_NS`].
    fn room(&self) -> bool {
        let Some(version) = self.pinned_now() else {
            return false;
        };
        let now = sys::time_ns();
        if let Some((refused, at)) = self.no_room.get()
            && refused == version
            && now.saturating_sub(at) < NO_ROOM_NS
        {
            return false;
        }
        if let Some(region) = self.room.take() {
            let fits = region.len >= version.size;
            self.room.set(Some(region));
            if fits {
                return true;
            }
            drop(self.room.take());
        }
        match Region::reserve(version.size) {
            Ok(region) => {
                self.room.set(Some(region));
                true
            }
            Err(why) => {
                println!("search: {why}; keyword only for now");
                self.no_room.set(Some((version, now)));
                false
            }
        }
    }

    fn load(&mut self) -> Result<Box<dyn Embedder>, String> {
        let version = self
            .pinned_now()
            .ok_or("the embedder's file is not the one hashed")?;
        let size = version.size;
        let dir = self.dir.ok_or("no /embedder")?;
        let region = match self.room.take() {
            Some(region) if region.len >= size => region,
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
        Ok(Box::new(Mapped {
            leased,
            _region: region,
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
