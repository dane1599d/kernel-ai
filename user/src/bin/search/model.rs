//! The embedder in `/embedder` on the `models` volume (`dir=embedder`, read
//! only), named by its pin, `<sha256>.gguf` ([`qwen::file_name`]), which
//! `updated` downloads it as (`models download qwen3-embedding-0.6b`): mapped only after its SHA-256 matches `semindex`'s pin (`checked`,
//! never `checked_as`, which no shipped build has), into memory reserved
//! under this line's page quota, and given back when the embedder is dropped
//! (5 idle minutes, `searchcore::IDLE_NS`).
//!
//! The index embeds only once the file there was hashed whole and is the
//! pinned one, and admission has room for it: until then it stays keyword
//! only, as with no file at all. The rules (admission before the hash, the
//! hash a slice a turn bound to one version, the pin kept on the `index`
//! volume, what a failure gives back) are `searchcore::pinning`'s, tested on
//! the host; this file is the OS behind them. The pin file is a hint: the model
//! is made from the bytes hashed again as mapped.

use crate::lease::Llm;
use crate::store::Volume;
use alloc::boxed::Box;
use alloc::format;
use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use fsproto::{Reply, Request};
use kabi::handle::{Handle, Rights};
use quant::Tier;
use searchcore::pinning::{Pinning, Source};
use searchcore::{Leased, Models, Store};
use semindex::pinfile::Version;
use semindex::qwen::{self, DIMS, NAME, Qwen3Embedder};
use semindex::{EmbedError, Embedder, EmbedderId};
use user::kaifs::{ask, open, read_at};
use user::{println, sys};

/// The context a text is embedded in: a chunk's 400 tokens, with room.
const CONTEXT: usize = 1024;
const PAGE: u64 = 4096;

/// The OS behind [`Pinning`]: `/embedder`'s `Dir`, the pin file on the `index`
/// volume, and the line's page quota.
#[derive(Default)]
struct Os {
    dir: Option<Handle>,
    pin_file: Option<Volume>,
    /// The file open for the hash.
    file: Option<Handle>,
}

impl Drop for Os {
    fn drop(&mut self) {
        self.close();
    }
}

impl Source for Os {
    type Region = Region;

    fn now_ns(&self) -> u64 {
        sys::time_ns()
    }

    fn stat(&mut self) -> Result<Option<Version>, String> {
        let Some(dir) = self.dir else {
            return Ok(None);
        };
        let Some(file) = open(
            dir,
            &qwen::file_name(),
            fsproto::How::Existing,
            Rights::READ,
        )?
        else {
            return Ok(None);
        };
        let stat = stat(file);
        let _ = sys::handle_close(file);
        let version = version_of(&stat?);
        Ok((version.size > 0).then_some(version))
    }

    fn open(&mut self) -> Result<Version, String> {
        self.close();
        let dir = self.dir.ok_or("no /embedder")?;
        let file = open(
            dir,
            &qwen::file_name(),
            fsproto::How::Existing,
            Rights::READ,
        )?
        .ok_or("the embedder's file is gone")?;
        self.file = Some(file);
        Ok(version_of(&stat(file)?))
    }

    fn read(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, String> {
        read_at(self.file.ok_or("no file open")?, at, buf)
    }

    fn stat_open(&mut self) -> Result<Version, String> {
        Ok(version_of(&stat(self.file.ok_or("no file open")?)?))
    }

    fn close(&mut self) {
        if let Some(file) = self.file.take() {
            let _ = sys::handle_close(file);
        }
    }

    fn reserve(&mut self, bytes: u64) -> Result<Region, String> {
        Region::reserve(bytes)
    }

    fn read_pin(&mut self) -> Vec<u8> {
        self.pin_file
            .as_mut()
            .and_then(|pin| pin.load().ok())
            .unwrap_or_default()
    }

    fn write_pin(&mut self, text: &[u8]) -> Result<(), String> {
        match self.pin_file.as_mut() {
            Some(pin) => pin.replace(text),
            None => Ok(()),
        }
    }

    fn say(&mut self, line: &str) {
        println!("search: {line}");
    }
}

pub struct Embedders {
    pin: RefCell<Pinning<Os>>,
}

impl Default for Embedders {
    fn default() -> Self {
        Self::of(Os::default())
    }
}

impl Embedders {
    fn of(os: Os) -> Self {
        Self {
            pin: RefCell::new(Pinning::new(os, qwen::SHA256)),
        }
    }

    /// The embedder in `dir`, with the pin file `index`'s volume holds: a file
    /// there that is the version the pin names is the pinned one with no hash,
    /// so the index opens as it was made. The model is still checked whole as
    /// it is mapped.
    pub fn new(dir: Option<Handle>, index: Handle) -> Self {
        Self::of(Os {
            dir,
            pin_file: Some(Volume::pin(index)),
            file: None,
        })
    }

    /// The file's version, `None` when there is none, or `Err` when `fs` could
    /// not say: the caller then changes nothing.
    pub fn present(&self) -> Result<Option<Version>, String> {
        self.pin.borrow_mut().present()
    }

    /// Whether the hash of the file is under way.
    pub fn hashing(&self) -> bool {
        self.pin.borrow().hashing()
    }

    /// See [`Pinning::usable`].
    pub fn usable(&mut self, version: Version, embeds: bool) -> Option<bool> {
        self.pin.get_mut().usable(version, embeds)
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
        self.pin.borrow_mut().pinned_now().map(|_| EmbedderId {
            name: String::from(NAME),
            sha256: qwen::SHA256,
            dims: DIMS,
        })
    }

    /// Admission's answer for the pinned file now there.
    fn room(&self) -> bool {
        self.pin.borrow_mut().room()
    }

    fn load(&mut self) -> Result<Box<dyn Embedder>, String> {
        let pin = self.pin.get_mut();
        let version = pin
            .pinned_now()
            .ok_or("the embedder's file is not the one hashed")?;
        let size = version.size;
        let mapped = pin.mapped.clone();
        let region = match pin.take_room(version) {
            Some(region) => region,
            None => Region::reserve(size)?,
        };
        let loaded = Self::map(pin.source(), region, size);
        match loaded {
            Ok((leased, region)) => {
                mapped.set(true);
                Ok(Box::new(Mapped {
                    leased,
                    _region: region,
                    mapped,
                }))
            }
            Err((why, refused)) => {
                // The pinned file did not hold up: it is not the pin now, and a
                // restart does not begin from it.
                if refused {
                    pin.refused(version);
                }
                Err(why)
            }
        }
    }
}

impl Embedders {
    /// Reads the file into `region` and makes the model from it, hashed again
    /// as mapped. `Err`'s flag says the file itself was refused (short or not the
    /// pin), as opposed to the model failing to run.
    fn map(
        os: &mut Os,
        region: Region,
        size: u64,
    ) -> Result<(Leased<'static, Llm>, Region), (String, bool)> {
        let dir = os
            .dir
            .ok_or_else(|| (String::from("no /embedder"), false))?;
        let file = open(
            dir,
            &qwen::file_name(),
            fsproto::How::Existing,
            Rights::READ,
        )
        .map_err(|e| (e, false))?
        .ok_or_else(|| (String::from("the embedder's file is gone"), false))?;
        // SAFETY: the region is committed read-write for `size` bytes and lives
        // until `Mapped` drops it, after everything that borrows it.
        let bytes: &'static mut [u8] =
            unsafe { core::slice::from_raw_parts_mut(region.at as *mut u8, size as usize) };
        let read = read_at(file, 0, bytes);
        let _ = sys::handle_close(file);
        // A bad block in the file comes back as an error, not as wrong bytes: the
        // file is refused as much as one that does not check.
        if read.map_err(|e| (e, true))? != bytes.len() {
            return Err((String::from("the embedder's file was cut short"), true));
        }
        let bytes: &'static [u8] = bytes;
        // Hashed again as mapped: the model and its tokenizer are made from
        // the checked bytes alone.
        let checked = qwen::checked(bytes, &mut || {}).map_err(|why| {
            (
                format!("the embedder's file is not the pinned one: {why:?}"),
                true,
            )
        })?;
        let inner = Qwen3Embedder::new(&checked, Tier::best(), CONTEXT, DIMS)
            .map_err(|e| (format!("the embedder cannot run: {e:?}"), false))?;
        let leased = Leased::new(inner, Llm::new()).map_err(|e| (format!("{e:?}"), false))?;
        Ok((leased, region))
    }
}

/// Memory reserved and committed for the model, given back when dropped.
struct Region {
    at: u64,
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
        Ok(Self { at })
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
