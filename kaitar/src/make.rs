//! A tar written: entries given one at a time, checked as kaitar's reader
//! checks them, and laid down as ustar, with a pax header where a field does
//! not fit.

use kaizip::names::{self, MAX_NAME, Names};
use std::collections::BTreeSet;
use std::io::{self, Read, Write};

use crate::header::BLOCK;
use crate::mkhead::{Fields, MAX_OCTAL, headers};
use crate::{Error, Limits};

/// The widest time a pax record is written as: 18 digits, which kaitar's
/// reader reads.
const MAX_TIME: i64 = 999_999_999_999_999_999;

/// A tar or .tar.gz in the making, written to `W`. [`Limits`] are the
/// reader's: what is written within them is what [`crate::Archive::open`]
/// takes with the same ones.
///
/// - **Names** are relative and `/`-separated, passing kaizip's
///   [`names::check`] (no absolute path, `..`, `.`, empty part, NUL or other
///   control character, backslash or colon; at most [`Limits::max_depth`]
///   deep); duplicates are refused (a folder named twice too), and so is a
///   file with entries under it. A folder's name may end in `/`.
/// - **Headers.** Plain ustar when every field fits: a name of 100 bytes, or
///   up to 256 split at a `/` into ustar's prefix (155) and name (100); a
///   link target of 100; a size and a time of 11 octal digits (up to 8 GiB
///   less one; 1970 to 2242). Otherwise a pax header ahead of it gives
///   `path`, `linkpath`, `size` (8 GiB and up) or `mtime` (before 1970 or
///   past 2^33), and a name or link that is not ASCII is always a pax one.
///   The ustar header then holds an ASCII stand-in, the size's largest or
///   the time's nearest value. kaitar's reader insists a pax size is the
///   header's, so it refuses a file of 8 GiB or more: until that is fixed
///   there, so does the writer ([`Error::TooLarge`], at 8 GiB less one), and
///   the pax `size` is not yet written.
/// - **Modes** are the permission bits and setuid, setgid and sticky
///   (`0o7777`). Owners are 0 and unnamed; the archive is the same bytes
///   every time.
/// - **Links** are symbolic, with a relative target that stays within the
///   archive: no absolute target, no `.` part, and `..` only as leading parts
///   (at most as many as the link's folder is deep, so a chain of links
///   cannot climb out either). kaitar's reader
///   refuses a symbolic link by name, so the archives with one are for other
///   tools.
/// - **Data** is the `size` given. A source that ends before it, or goes on
///   after it, is refused by name: but its header and some data are written
///   by then, so after such an error (or any failed write) the writer is
///   spent: every later call fails, and what was written is to be dropped.
///   Nothing is written for a name, mode, time or count that is refused.
/// - **Memory** is fixed for the data (a 64 KiB buffer, however large the
///   file); the names are held to check duplicates, bounded by
///   [`Limits::max_entries`] and 1 KiB a name.
/// - **The end** is two zero blocks, from [`Maker::finish`]. For a .tar.gz,
///   write into a [`crate::GzipWriter`] and finish it after. The reader
///   refuses a .tar.gz that inflates past [`Limits::max_ratio`] (250 times,
///   once past [`Limits::ratio_floor`]), so a few MiB of zeros, about 1000:1,
///   is written and cannot be read back at the default limits.
pub struct Maker<W: Write> {
    out: W,
    limits: Limits,
    zip: kaizip::Limits,
    names: Names,
    folders: BTreeSet<String>,
    count: usize,
    total: u64,
    spent: bool,
    buf: Vec<u8>,
}

/// What an entry is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    File,
    Link,
}

impl<W: Write> Maker<W> {
    pub fn new(out: W, limits: Limits) -> Self {
        let zip = kaizip::Limits {
            max_depth: limits.max_depth,
            ..kaizip::Limits::default()
        };
        Self {
            out,
            limits,
            zip,
            names: Names::default(),
            folders: BTreeSet::new(),
            count: 0,
            total: 0,
            spent: false,
            buf: Vec::new(),
        }
    }

    /// A folder. `path` may end in `/`.
    pub fn dir(&mut self, path: &str, mode: u32, mtime: i64) -> Result<(), Error> {
        let path = if path.ends_with('/') {
            path.to_string()
        } else {
            format!("{path}/")
        };
        self.entry(&path, Kind::Dir, mode, mtime, 0, None)?;
        self.put(&headers(&Fields {
            path: &path,
            kind: b'5',
            mode,
            size: 0,
            mtime,
            link: None,
        }))
    }

    /// A symbolic link at `path` to `target`.
    pub fn symlink(
        &mut self,
        path: &str,
        mode: u32,
        mtime: i64,
        target: &str,
    ) -> Result<(), Error> {
        self.entry(path, Kind::Link, mode, mtime, 0, Some(target))?;
        self.put(&headers(&Fields {
            path,
            kind: b'2',
            mode,
            size: 0,
            mtime,
            link: Some(target),
        }))
    }

    /// A file of `bytes`.
    pub fn file_bytes(
        &mut self,
        path: &str,
        mode: u32,
        mtime: i64,
        bytes: &[u8],
    ) -> Result<(), Error> {
        self.file(path, mode, mtime, bytes.len() as u64, &mut &*bytes)
    }

    /// A file of `size` bytes, read from `data`: no more and no less.
    pub fn file(
        &mut self,
        path: &str,
        mode: u32,
        mtime: i64,
        size: u64,
        data: &mut dyn Read,
    ) -> Result<(), Error> {
        self.entry(path, Kind::File, mode, mtime, size, None)?;
        self.put(&headers(&Fields {
            path,
            kind: b'0',
            mode,
            size,
            mtime,
            link: None,
        }))?;
        if self.buf.is_empty() {
            self.buf = vec![0; 64 << 10];
        }
        let mut buf = std::mem::take(&mut self.buf);
        let sent = self.copy(path, size, data, &mut buf);
        self.buf = buf;
        sent?;
        let pad = (size.div_ceil(BLOCK as u64) * BLOCK as u64 - size) as usize;
        self.put(&[0u8; BLOCK][..pad])
    }

    /// Ends the archive with its two zero blocks and gives back `W`.
    pub fn finish(mut self) -> Result<W, Error> {
        self.put(&[0u8; 2 * BLOCK])?;
        self.out.flush().map_err(io_error)?;
        Ok(self.out)
    }

    /// How many entries are counted so far (folders a name implies too).
    pub fn count(&self) -> usize {
        self.count
    }

    fn put(&mut self, bytes: &[u8]) -> Result<(), Error> {
        if self.spent {
            return Err(Error::Io(String::from("an earlier write failed")));
        }
        self.out.write_all(bytes).map_err(|e| {
            self.spent = true;
            io_error(e)
        })
    }

    /// Copies `size` bytes of `data`, and finds whether it has more.
    fn copy(
        &mut self,
        path: &str,
        size: u64,
        data: &mut dyn Read,
        buf: &mut [u8],
    ) -> Result<(), Error> {
        let mut left = size;
        while left > 0 {
            let want = left.min(buf.len() as u64) as usize;
            match data.read(&mut buf[..want]) {
                Ok(0) => {
                    self.spent = true;
                    return Err(Error::DataShort {
                        name: path.into(),
                        size,
                        got: size - left,
                    });
                }
                Ok(n) => {
                    self.put(&buf[..n])?;
                    left -= n as u64;
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.spent = true;
                    return Err(io_error(e));
                }
            }
        }
        loop {
            match data.read(&mut buf[..1]) {
                Ok(0) => return Ok(()),
                Ok(_) => {
                    self.spent = true;
                    return Err(Error::DataLong {
                        name: path.into(),
                        size,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    self.spent = true;
                    return Err(io_error(e));
                }
            }
        }
    }

    /// Checks an entry whole and takes it (its name, its count, its size):
    /// nothing is changed if it is refused.
    fn entry(
        &mut self,
        raw: &str,
        kind: Kind,
        mode: u32,
        mtime: i64,
        size: u64,
        link: Option<&str>,
    ) -> Result<(), Error> {
        if self.spent {
            return Err(Error::Io(String::from("an earlier write failed")));
        }
        let (path, dir) = names::check(raw, &self.zip)?;
        if dir != (kind == Kind::Dir) {
            return Err(Error::Name {
                name: raw.into(),
                why: "only a folder's name ends in /",
            });
        }
        let field = |field, why| Error::Field {
            name: path.clone(),
            field,
            why,
        };
        if mode > 0o7777 {
            return Err(field("mode", "it has bits past the permissions"));
        }
        if !(-MAX_TIME..=MAX_TIME).contains(&mtime) {
            return Err(field("time", "it is more than 18 digits of seconds"));
        }
        if let Some(target) = link {
            link_ok(&path, target).map_err(|why| field("link", why))?;
        }
        // The reader's count: the entry, then each folder its name implies
        // that is not yet counted.
        let mut count = self.count;
        let mut made = Vec::new();
        let over = |count: usize| Error::TooManyEntries {
            count,
            max: self.limits.max_entries,
        };
        count += 1;
        if count > self.limits.max_entries {
            return Err(over(count));
        }
        for (i, _) in path.match_indices('/') {
            if !self.folders.contains(&path[..i]) {
                made.push(&path[..i]);
                count += 1;
                if count > self.limits.max_entries {
                    return Err(over(count));
                }
            }
        }
        if size > MAX_OCTAL {
            return Err(Error::TooLarge {
                name: path,
                size,
                max: MAX_OCTAL,
            });
        }
        if size > self.limits.max_entry {
            return Err(Error::TooLarge {
                name: path,
                size,
                max: self.limits.max_entry,
            });
        }
        let total = self.total.saturating_add(size);
        if total > self.limits.max_total {
            return Err(Error::TooLarge {
                name: String::from("everything in it"),
                size: total,
                max: self.limits.max_total,
            });
        }
        if !self.names.take(&path, dir)? {
            return Err(Error::Duplicate { name: path });
        }
        let made: Vec<String> = made.into_iter().map(String::from).collect();
        self.folders.extend(made);
        if dir {
            self.folders.insert(path);
        }
        self.count = count;
        self.total = total;
        Ok(())
    }
}

fn io_error(e: io::Error) -> Error {
    Error::Io(e.to_string())
}

/// Whether a symbolic link at `path` may point at `target`: `..` parts only
/// at the front, no more than the link's folder is deep, then plain names; no
/// `.` part. Counting `..` anywhere would let a chain escape: `up` to `.`,
/// then `esc` to `up/..`, is the root's parent once extracted.
fn link_ok(path: &str, target: &str) -> Result<(), &'static str> {
    if target.is_empty() {
        return Err("it is empty");
    }
    if target.len() > MAX_NAME {
        return Err("it is too long");
    }
    if target.starts_with('/') {
        return Err("it starts at the root");
    }
    if target.chars().any(char::is_control) {
        return Err("it has a control character");
    }
    // The link's own folder is as deep as its name has parents.
    let depth = path.matches('/').count();
    let (mut ups, mut plain) = (0, false);
    for part in target.split('/') {
        match part {
            "" => return Err("it has an empty part"),
            "." => return Err("it has a . part"),
            ".." if plain => return Err("it has a .. after a name"),
            ".." => ups += 1,
            _ => plain = true,
        }
    }
    if ups > depth {
        return Err("it climbs out of the archive");
    }
    Ok(())
}
