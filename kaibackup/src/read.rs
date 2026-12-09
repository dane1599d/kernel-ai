//! The reader: the whole stream is checked, then a plan comes out.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use sha2::{Digest as _, Sha256};

use crate::rules::{K, Tree};
use crate::write::{TAG_DIR, TAG_END, TAG_FILE, TAG_LINK};
use crate::{Error, Limits, MAGIC, VERSION};

/// Where the stream is read from, at offsets.
pub trait Source {
    fn len(&self) -> u64;
    /// Fills `buf` from `off`; false if it cannot.
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Source for [u8] {
    fn len(&self) -> u64 {
        <[u8]>::len(self) as u64
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> bool {
        let Ok(off) = usize::try_from(off) else {
            return false;
        };
        match off.checked_add(buf.len()).and_then(|e| self.get(off..e)) {
            Some(s) => {
                buf.copy_from_slice(s);
                true
            }
            None => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Dir,
    /// `data` is where the file's first chunk starts in the stream.
    File {
        size: u64,
        data: u64,
    },
    Symlink {
        target: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub mode: u32,
    pub mtime: i64,
    pub kind: Kind,
}

/// A verified stream's entries, in stream order (a directory before what is
/// in it). Applying them is the caller's; each one's path is safe to join to
/// a restore root, with the links and parents as the module doc says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub entries: Vec<Entry>,
    /// Bytes of file data in all.
    pub total: u64,
    lim: Limits,
}

struct Rd<'a, S: Source + ?Sized> {
    src: &'a S,
    pos: u64,
    hash: Sha256,
}

impl<S: Source + ?Sized> Rd<'_, S> {
    /// Reads `buf` exactly; `root` says whether it is under the root hash.
    fn take(&mut self, buf: &mut [u8], root: bool) -> Result<(), Error> {
        let end = self
            .pos
            .checked_add(buf.len() as u64)
            .ok_or(Error::Truncated)?;
        if end > self.src.len() {
            return Err(Error::Truncated);
        }
        if !self.src.read_at(self.pos, buf) {
            return Err(Error::Source);
        }
        if root {
            self.hash.update(&*buf);
        }
        self.pos = end;
        Ok(())
    }
    fn u8(&mut self, root: bool) -> Result<u8, Error> {
        let mut b = [0; 1];
        self.take(&mut b, root)?;
        Ok(b[0])
    }
    fn u16(&mut self) -> Result<u16, Error> {
        let mut b = [0; 2];
        self.take(&mut b, true)?;
        Ok(u16::from_le_bytes(b))
    }
    fn u32(&mut self) -> Result<u32, Error> {
        let mut b = [0; 4];
        self.take(&mut b, true)?;
        Ok(u32::from_le_bytes(b))
    }
    fn u64(&mut self, root: bool) -> Result<u64, Error> {
        let mut b = [0; 8];
        self.take(&mut b, root)?;
        Ok(u64::from_le_bytes(b))
    }
    fn string(&mut self, n: u16, max: usize, bad: Error) -> Result<String, Error> {
        let n = usize::from(n);
        if n == 0 || n > max {
            return Err(bad);
        }
        let mut v = vec![0; n];
        self.take(&mut v, true)?;
        String::from_utf8(v).map_err(|_| bad)
    }
}

/// Checks all of `src` and plans its restore.
pub fn verify<S: Source + ?Sized>(src: &S, lim: &Limits) -> Result<Plan, Error> {
    let mut rd = Rd {
        src,
        pos: 0,
        hash: Sha256::new(),
    };
    let mut magic = [0; 8];
    rd.take(&mut magic, true)?;
    if magic != MAGIC {
        return Err(Error::BadMagic);
    }
    let v = rd.u16()?;
    if v != VERSION {
        return Err(Error::UnknownVersion(v));
    }
    if rd.u16()? != 0 {
        return Err(Error::BadFlags);
    }
    let mut tree = Tree::default();
    let mut entries: Vec<Entry> = Vec::new();
    let (mut path_bytes, mut total) = (0u64, 0u64);
    let mut buf: Vec<u8> = Vec::new();
    loop {
        let tag = rd.u8(false)?;
        if tag == TAG_END {
            break;
        }
        if !matches!(tag, TAG_DIR | TAG_FILE | TAG_LINK) {
            return Err(Error::BadTag(tag));
        }
        rd.hash.update([tag]);
        if entries.len() as u64 >= lim.max_entries {
            return Err(Error::TooManyEntries);
        }
        let mode = rd.u32()?;
        if mode > 0o7777 {
            return Err(Error::BadMode);
        }
        let mtime = rd.u64(true)? as i64;
        let n = rd.u16()?;
        let path = rd.string(n, lim.max_path, Error::BadPath)?;
        let (k, kind) = match tag {
            TAG_DIR => (K::Dir, Kind::Dir),
            TAG_LINK => {
                let n = rd.u16()?;
                let target = rd.string(n, lim.max_path, Error::BadTarget)?;
                (K::Link, Kind::Symlink { target })
            }
            _ => {
                let size = rd.u64(true)?;
                if size > lim.max_file {
                    return Err(Error::FileTooBig);
                }
                (K::File, Kind::File { size, data: rd.pos })
            }
        };
        let target = match &kind {
            Kind::Symlink { target } => Some(target.as_str()),
            _ => None,
        };
        path_bytes += (path.len() + target.map_or(0, str::len)) as u64;
        if path_bytes > lim.max_path_bytes {
            return Err(Error::PathBytes);
        }
        tree.add(&path, k, target, lim)?;
        if let Kind::File { size, .. } = kind {
            total = total
                .checked_add(size)
                .filter(|t| *t <= lim.max_total)
                .ok_or(Error::TotalTooBig)?;
            let mut left = size;
            while left > 0 {
                let n = rd.u32()?;
                if n == 0 || n > lim.max_chunk {
                    return Err(Error::BadChunk);
                }
                if u64::from(n) > left {
                    return Err(Error::SizeMismatch);
                }
                // Before allocating: the chunk and its hash must be there.
                if rd.pos + u64::from(n) + 32 > src.len() {
                    return Err(Error::Truncated);
                }
                buf.resize(n as usize, 0);
                rd.take(&mut buf, true)?;
                let mut h = [0; 32];
                rd.take(&mut h, true)?;
                if <[u8; 32]>::from(Sha256::digest(&buf)) != h {
                    return Err(Error::ChunkHash);
                }
                left -= u64::from(n);
            }
        }
        entries.push(Entry {
            path,
            mode,
            mtime,
            kind,
        });
    }
    let root: [u8; 32] = rd.hash.clone().finalize().into();
    let count = rd.u64(false)?;
    let mut stored = [0; 32];
    rd.take(&mut stored, false)?;
    if rd.pos != src.len() {
        return Err(Error::TrailingBytes);
    }
    if count != entries.len() as u64 {
        return Err(Error::CountMismatch);
    }
    if root != stored {
        return Err(Error::RootMismatch);
    }
    Ok(Plan {
        entries,
        total,
        lim: *lim,
    })
}

impl Plan {
    /// Gives a file's data in its chunks, each hash checked again; the
    /// source may have changed since [`verify`]. `buf` is the working space.
    pub fn read_file<S: Source + ?Sized, E>(
        &self,
        src: &S,
        entry: &Entry,
        buf: &mut Vec<u8>,
        mut sink: impl FnMut(&[u8]) -> Result<(), E>,
    ) -> Result<(), ReadError<E>> {
        let Kind::File { size, data } = entry.kind else {
            return Err(ReadError::Backup(Error::Order));
        };
        let (mut pos, mut left) = (data, size);
        while left > 0 {
            let mut l = [0; 4];
            if !src.read_at(pos, &mut l) {
                return Err(ReadError::Backup(Error::Source));
            }
            let n = u32::from_le_bytes(l);
            if n == 0 || n > self.lim.max_chunk || u64::from(n) > left {
                return Err(ReadError::Backup(Error::BadChunk));
            }
            buf.resize(n as usize, 0);
            let mut h = [0; 32];
            if !src.read_at(pos + 4, buf) || !src.read_at(pos + 4 + u64::from(n), &mut h) {
                return Err(ReadError::Backup(Error::Source));
            }
            if <[u8; 32]>::from(Sha256::digest(&buf[..])) != h {
                return Err(ReadError::Backup(Error::ChunkHash));
            }
            sink(buf).map_err(ReadError::Sink)?;
            pos += 4 + u64::from(n) + 32;
            left -= u64::from(n);
        }
        Ok(())
    }
}

/// A failure of [`Plan::read_file`]: the stream's, or the sink's.
#[derive(Debug, PartialEq, Eq)]
pub enum ReadError<E> {
    Backup(Error),
    Sink(E),
}
