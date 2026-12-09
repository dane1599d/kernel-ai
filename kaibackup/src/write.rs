//! The writer: bytes out through a closure, from the caller's own calls.

use sha2::{Digest as _, Sha256};

use crate::rules::{K, Tree};
use crate::{Error, Limits, MAGIC, VERSION};

pub(crate) const TAG_DIR: u8 = 1;
pub(crate) const TAG_FILE: u8 = 2;
pub(crate) const TAG_LINK: u8 = 3;
pub(crate) const TAG_END: u8 = 0xFE;

/// Writes a stream through `out`. Entries come in the order of a walk (a
/// directory before what is in it); a file's data follows its `file` call
/// through `data`, in pieces of any size, and must add up to the size given.
pub struct Encoder<F: FnMut(&[u8])> {
    out: F,
    hash: Sha256,
    tree: Tree,
    lim: Limits,
    count: u64,
    path_bytes: u64,
    total: u64,
    open: u64,
    done: bool,
}

impl<F: FnMut(&[u8])> Encoder<F> {
    /// Starts a stream: the header goes out now.
    pub fn new(lim: Limits, out: F) -> Self {
        let mut e = Encoder {
            out,
            hash: Sha256::new(),
            tree: Tree::new(lim.fold_case),
            lim,
            count: 0,
            path_bytes: 0,
            total: 0,
            open: 0,
            done: false,
        };
        e.put(&MAGIC);
        e.put(&VERSION.to_le_bytes());
        e.put(&0u16.to_le_bytes());
        e
    }

    fn put(&mut self, b: &[u8]) {
        self.hash.update(b);
        (self.out)(b);
    }

    fn head(
        &mut self,
        tag: u8,
        path: &str,
        k: K,
        target: Option<&str>,
        mode: u32,
        mtime: i64,
    ) -> Result<(), Error> {
        if self.done || self.open > 0 {
            return Err(Error::Order);
        }
        if mode > 0o7777 {
            return Err(Error::BadMode);
        }
        if self.count >= self.lim.max_entries {
            return Err(Error::TooManyEntries);
        }
        let bytes = (path.len() + target.map_or(0, str::len)) as u64;
        if self.path_bytes + bytes > self.lim.max_path_bytes {
            return Err(Error::PathBytes);
        }
        self.tree.add(path, k, target, &self.lim)?;
        self.count += 1;
        self.path_bytes += bytes;
        self.put(&[tag]);
        self.put(&mode.to_le_bytes());
        self.put(&mtime.to_le_bytes());
        self.put(&(path.len() as u16).to_le_bytes());
        self.put(path.as_bytes());
        Ok(())
    }

    pub fn dir(&mut self, path: &str, mode: u32, mtime: i64) -> Result<(), Error> {
        self.head(TAG_DIR, path, K::Dir, None, mode, mtime)
    }

    pub fn symlink(
        &mut self,
        path: &str,
        target: &str,
        mode: u32,
        mtime: i64,
    ) -> Result<(), Error> {
        self.head(TAG_LINK, path, K::Link, Some(target), mode, mtime)?;
        self.put(&(target.len() as u16).to_le_bytes());
        self.put(target.as_bytes());
        Ok(())
    }

    /// Opens a file of `size` bytes: its data follows through [`Self::data`].
    pub fn file(&mut self, path: &str, mode: u32, mtime: i64, size: u64) -> Result<(), Error> {
        if size > self.lim.max_file {
            return Err(Error::FileTooBig);
        }
        if self
            .total
            .checked_add(size)
            .is_none_or(|t| t > self.lim.max_total)
        {
            return Err(Error::TotalTooBig);
        }
        self.head(TAG_FILE, path, K::File, None, mode, mtime)?;
        self.total += size;
        self.put(&size.to_le_bytes());
        self.open = size;
        Ok(())
    }

    /// The next bytes of the open file, cut into chunks of at most `max_chunk`.
    pub fn data(&mut self, mut d: &[u8]) -> Result<(), Error> {
        if self.lim.max_chunk == 0 {
            return Err(Error::BadChunk);
        }
        if d.len() as u64 > self.open {
            return Err(Error::SizeMismatch);
        }
        self.open -= d.len() as u64;
        while !d.is_empty() {
            let n = d.len().min(self.lim.max_chunk as usize);
            let (c, rest) = d.split_at(n);
            self.put(&(n as u32).to_le_bytes());
            self.put(c);
            let h: [u8; 32] = Sha256::digest(c).into();
            self.put(&h);
            d = rest;
        }
        Ok(())
    }

    /// Ends the stream with its trailer; returns the entry count and the
    /// root hash (keep or sign it apart from the stream).
    pub fn finish(mut self) -> Result<(u64, [u8; 32]), Error> {
        if self.done || self.open > 0 {
            return Err(Error::SizeMismatch);
        }
        self.done = true;
        let root: [u8; 32] = self.hash.clone().finalize().into();
        (self.out)(&[TAG_END]);
        (self.out)(&self.count.to_le_bytes());
        (self.out)(&root);
        Ok((self.count, root))
    }
}
