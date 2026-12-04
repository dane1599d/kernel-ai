//! The embedder in `/embedder` on the `models` volume (`dir=embedder`, read
//! only): mapped only after its SHA-256 matches `semindex`'s pin (`checked`,
//! never `checked_as`, which no shipped build has), into memory reserved
//! under this line's page quota, and given back when the embedder is dropped
//! (5 idle minutes, `searchcore::IDLE_NS`). With no file the index is keyword
//! only; a reservation admission refuses is an error, and the walk tries again.

use crate::lease::Llm;
use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use fsproto::{Reply, Request};
use kabi::handle::{Handle, Rights};
use quant::Tier;
use searchcore::{Leased, Models};
use semindex::qwen::{self, DIMS, NAME, Qwen3Embedder};
use semindex::{EmbedError, Embedder, EmbedderId};
use user::kaifs::{ask, open, read_at};
use user::sys;

/// The embedder's file in `/embedder`.
pub const FILE: &str = "qwen3-embedding-0.6b.gguf";
/// The context a text is embedded in: a chunk's 400 tokens, with room.
const CONTEXT: usize = 1024;
const PAGE: u64 = 4096;

pub struct Embedders {
    /// `/embedder`'s `Dir`, if the line has one.
    pub dir: Option<Handle>,
}

impl Embedders {
    /// The file's size, or `None` when there is none.
    pub fn present(&self) -> Option<u64> {
        let file = open(self.dir?, FILE, fsproto::How::Existing, Rights::READ).ok()??;
        let size = match ask(file, Request::Stat) {
            Ok((Reply::Stat(stat), _)) if stat.size > 0 => Some(stat.size),
            _ => None,
        };
        let _ = sys::handle_close(file);
        size
    }
}

impl Models for Embedders {
    /// The pinned embedder's, when its file is there: what the index's vectors
    /// are to come from. Its bytes are checked when it is mapped.
    fn id(&self) -> Option<EmbedderId> {
        self.present().map(|_| EmbedderId {
            name: String::from(NAME),
            sha256: qwen::SHA256,
            dims: DIMS,
        })
    }

    /// Admission is asked when it is mapped: a refusal is the walk's error,
    /// and it tries again.
    fn room(&self) -> bool {
        true
    }

    fn load(&mut self) -> Result<Box<dyn Embedder>, String> {
        let size = self.present().ok_or("the embedder's file is gone")?;
        let dir = self.dir.ok_or("no /embedder")?;
        let region = Region::reserve(size)?;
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
        // The model and its tokenizer are made from the checked bytes alone.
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
