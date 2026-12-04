//! Which file in `/embedder` is the pinned embedder, and whether there is room
//! to map it: the part of the OS half's [`Models`](crate::Models) that decides,
//! with the OS behind a [`Source`] so a host test can drive it.
//!
//! - **Admission before the hash.** A version admission has no room for is
//!   never hashed, and is asked again only after [`WAIT_NS`].
//! - **The hash goes a slice a call** ([`SLICE_NS`]), so the service answers
//!   requests between slices. It is of the version the open handle states when
//!   it begins and again when it ends, and of no other; a file that goes or is
//!   replaced meanwhile drops the hash, and the room kept for it.
//! - **A hash that fails, or a pinned file that fails its check as it is mapped**
//!   ([`Pinning::refused`]), gives its room back and waits [`WAIT_NS`]; the
//!   second also forgets the pin, on disk too, so a restart does not begin
//!   again from it.
//! - **The pin is kept on disk** ([`semindex::pinfile`]): a start whose file is
//!   exactly that version is pinned with no hash. It is a hint only; the model
//!   is made from bytes hashed again as mapped.
//! - **None is asked while the model is mapped**: its region is the room.

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use semindex::pinfile::{self, Version};
use sha2::{Digest as _, Sha256};

/// Bytes read at a time while the file is hashed.
pub const STEP: usize = 64 << 10;
/// How long one call hashes before it returns, so requests are answered.
pub const SLICE_NS: u64 = 50 * 1_000_000;
/// How long a version admission had no room for, or that could not be hashed or
/// failed its check, waits before it is tried again.
pub const WAIT_NS: u64 = 5 * 60 * 1_000_000_000;

/// What the OS half gives: the file in `/embedder`, the pin file on the `index`
/// volume, and memory under the line's quota.
pub trait Source {
    /// Memory reserved and committed for the model; given back when dropped.
    type Region;

    fn now_ns(&self) -> u64;
    /// The file's version now, `None` when there is none (or it is empty).
    fn stat(&mut self) -> Result<Option<Version>, String>;
    /// Opens the file for reading: the version the open handle states.
    fn open(&mut self) -> Result<Version, String>;
    /// Reads at `at` from the open file.
    fn read(&mut self, at: u64, buf: &mut [u8]) -> Result<usize, String>;
    /// The open file's version now.
    fn stat_open(&mut self) -> Result<Version, String>;
    /// Closes the open file, if any.
    fn close(&mut self);
    /// Reserves and commits `bytes`.
    fn reserve(&mut self, bytes: u64) -> Result<Self::Region, String>;
    /// The pin file's text, empty when there is none.
    fn read_pin(&mut self) -> Vec<u8>;
    /// Writes (or, with nothing, blanks) the pin file.
    fn write_pin(&mut self, text: &[u8]) -> Result<(), String>;
    /// A line for the log.
    fn say(&mut self, line: &str);
}

/// A hash begun and not finished.
struct Hashing {
    version: Version,
    at: u64,
    sha: Sha256,
}

/// The pin, the hash and the room.
pub struct Pinning<S: Source> {
    src: S,
    /// The SHA-256 the build pins.
    want: [u8; 32],
    /// The version hashed whole and found to be the pinned one.
    pinned: Option<Version>,
    /// The last version hashed, pinned or not: none is hashed twice.
    hashed: Option<Version>,
    hashing: Option<Hashing>,
    /// A version admission had no room for, or that failed, and when.
    waiting: Option<(Version, u64)>,
    /// The room admission gave, for the version it was asked of.
    room: Option<(Version, S::Region, u64)>,
    /// Whether the model is mapped, set by whoever maps it.
    pub mapped: Rc<Cell<bool>>,
}

impl<S: Source> Pinning<S> {
    /// With the pin file's version, if the file there is exactly it.
    pub fn new(mut src: S, want: [u8; 32]) -> Self {
        let kept = src.read_pin();
        let pinned = match src.stat() {
            Ok(Some(now)) if pinfile::pins(&kept, &want, now) => Some(now),
            _ => None,
        };
        Self {
            src,
            want,
            pinned,
            hashed: pinned,
            hashing: None,
            waiting: None,
            room: None,
            mapped: Rc::new(Cell::new(false)),
        }
    }

    pub fn source(&mut self) -> &mut S {
        &mut self.src
    }

    /// Whether a hash is under way.
    pub fn hashing(&self) -> bool {
        self.hashing.is_some()
    }

    /// The file's version now. What was kept for another version, or for a file
    /// that is gone (a hash under way, a room), is given up.
    pub fn present(&mut self) -> Result<Option<Version>, String> {
        let now = match self.src.stat() {
            Ok(now) => now,
            Err(why) => {
                // fs cannot say: a hash under way ends, and waits, rather than
                // holding the service's loop on it.
                if let Some(h) = self.hashing.take() {
                    self.src.close();
                    self.room = None;
                    self.waiting = Some((h.version, self.src.now_ns()));
                }
                return Err(why);
            }
        };
        if self
            .hashing
            .as_ref()
            .is_some_and(|h| Some(h.version) != now)
        {
            self.hashing = None;
            self.src.close();
        }
        if self.room.as_ref().is_some_and(|(v, ..)| Some(*v) != now) {
            self.room = None;
        }
        Ok(now)
    }

    /// The current file, if it is the version hashed and pinned.
    pub fn pinned_now(&mut self) -> Option<Version> {
        let now = self.present().ok()??;
        (self.pinned == Some(now)).then_some(now)
    }

    /// Whether the index should embed with `version`: `Some(true)` once it is
    /// the pinned file and admission has room for it; `Some(false)` when it is
    /// not, or there is no room, or it failed; `None` while its hash is under
    /// way. An index that embeds with the version already keeps it, with no room
    /// asked for.
    pub fn usable(&mut self, version: Version, embeds: bool) -> Option<bool> {
        if embeds && self.pinned == Some(version) {
            return Some(true);
        }
        if self.hashed != Some(version) {
            // A hash begun for another version is not this one's.
            if self.hashing.as_ref().is_some_and(|h| h.version != version) {
                self.hashing = None;
                self.src.close();
            }
            let now = self.src.now_ns();
            if self
                .waiting
                .is_some_and(|(v, at)| v == version && now.saturating_sub(at) < WAIT_NS)
            {
                return Some(false);
            }
            if self.hashing.is_none() && !self.room_for(version) {
                return Some(false);
            }
            match self.slice(version) {
                Ok(None) => return None,
                Ok(Some(true)) => {
                    self.hashed = Some(version);
                    self.pinned = Some(version);
                    let text = pinfile::encode(version, &self.want);
                    if let Err(why) = self.src.write_pin(text.as_bytes()) {
                        let line = alloc::format!("the embedder's pin was not kept: {why}");
                        self.src.say(&line);
                    }
                }
                Ok(Some(false)) => {
                    self.hashed = Some(version);
                    self.room = None;
                    self.src
                        .say("/embedder's file is not the pinned file; keyword only");
                }
                Err(why) => {
                    // Its room goes back, and it is tried again after a wait.
                    self.hashing = None;
                    self.src.close();
                    self.room = None;
                    self.waiting = Some((version, now));
                    let line = alloc::format!("/embedder's file could not be hashed: {why}");
                    self.src.say(&line);
                    return Some(false);
                }
            }
        }
        Some(self.pinned == Some(version) && self.room_for(version))
    }

    /// Hashes `version` for up to [`SLICE_NS`] more: `Some` once all of it was,
    /// whether it is the pin; `None` while more is left.
    fn slice(&mut self, version: Version) -> Result<Option<bool>, String> {
        if self.hashing.is_none() {
            // The file the handle is, and not the one the version was read from.
            let opened = self.src.open()?;
            if opened != version {
                self.src.close();
                return Err(String::from("the file changed before it was hashed"));
            }
            self.hashing = Some(Hashing {
                version,
                at: 0,
                sha: Sha256::new(),
            });
        }
        let began = self.src.now_ns();
        let mut buf = alloc::vec![0u8; STEP];
        loop {
            let Some(hashing) = self.hashing.as_mut() else {
                return Err(String::from("no hash under way"));
            };
            if hashing.at >= version.size {
                break;
            }
            if self.src.now_ns().saturating_sub(began) >= SLICE_NS {
                return Ok(None);
            }
            let want = STEP.min((version.size - hashing.at) as usize);
            match self.src.read(hashing.at, &mut buf[..want])? {
                0 => return Err(String::from("the file was cut short")),
                got => {
                    hashing.sha.update(&buf[..got]);
                    hashing.at += got as u64;
                }
            }
        }
        // Whole, and still the version it was begun on.
        let done = self.hashing.take().ok_or("no hash under way")?;
        let after = self.src.stat_open();
        self.src.close();
        if after? != version {
            return Err(String::from("the file changed while it was hashed"));
        }
        Ok(Some(done.sha.finalize().as_slice() == self.want.as_slice()))
    }

    /// Whether admission has room for `version`: a reservation of its size,
    /// kept for the load. None is asked while the model is mapped, and a refusal
    /// is asked again only after [`WAIT_NS`].
    fn room_for(&mut self, version: Version) -> bool {
        if self.mapped.get() {
            return true;
        }
        let now = self.src.now_ns();
        if self
            .waiting
            .is_some_and(|(v, at)| v == version && now.saturating_sub(at) < WAIT_NS)
        {
            return false;
        }
        if self
            .room
            .as_ref()
            .is_some_and(|(v, _, len)| *v == version && *len >= version.size)
        {
            return true;
        }
        self.room = None;
        match self.src.reserve(version.size) {
            Ok(region) => {
                self.room = Some((version, region, version.size));
                true
            }
            Err(why) => {
                let line = alloc::format!("{why}; keyword only for now");
                self.src.say(&line);
                self.waiting = Some((version, now));
                false
            }
        }
    }

    /// Admission's answer for the pinned file now there.
    pub fn room(&mut self) -> bool {
        match self.pinned_now() {
            Some(version) => self.room_for(version),
            None => false,
        }
    }

    /// The room kept for `version`, for the load that follows.
    pub fn take_room(&mut self, version: Version) -> Option<S::Region> {
        match self.room.take() {
            Some((held, region, len)) if held == version && len >= version.size => Some(region),
            _ => None,
        }
    }

    /// The pinned file failed its check as it was mapped (or read short): it is
    /// no longer the pinned one. The pin is forgotten, on disk too, its room
    /// goes back, and the version waits [`WAIT_NS`] before it is hashed again.
    pub fn refused(&mut self, version: Version) {
        self.pinned = None;
        self.hashed = None;
        self.room = None;
        self.waiting = Some((version, self.src.now_ns()));
        if let Err(why) = self.src.write_pin(&[]) {
            let line = alloc::format!("the embedder's pin was not cleared: {why}");
            self.src.say(&line);
        }
    }
}
