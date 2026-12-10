//! An archive opened: every header read and checked in one pass before
//! anything is extracted, then a second pass that extracts what the first
//! listed. Both passes walk the archive the same way ([`walk`]).

use kaizip::names::{self, Names};
use kaizip::{Kind, Unpack};
use std::collections::BTreeSet;

use crate::header::{self, BLOCK, Header, Pax};
use crate::source::Source;
use crate::{Error, Limits};

/// One entry, checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// A relative path of plain parts joined by `/` (kaizip's
    /// [`names::check`]).
    pub path: String,
    pub kind: Kind,
    /// Its size, in bytes (0 for a folder).
    pub size: u64,
    /// When it was last changed, in seconds since 1970 (pax's when it gives
    /// one, whole seconds).
    pub mtime: i64,
}

/// One step of extracting an archive, in order: [`Archive::plan`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Make this folder (an entry's, or one its name implies).
    Folder(String),
    /// Make this file, of this size.
    File(String, u64),
}

/// The GNU long name, long link name and pax header waiting for the entry
/// they belong to; at most one of each.
#[derive(Default)]
struct Pending {
    name: Option<Vec<u8>>,
    link: bool,
    pax: Option<Pax>,
}

/// The type flags of entries that are not read, and what each is.
fn special(kind: u8) -> Option<&'static str> {
    Some(match kind {
        b'1' => "a hard link",
        b'2' => "a symbolic link",
        b'3' => "a character device",
        b'4' => "a block device",
        b'6' => "a FIFO",
        b'S' => "a sparse file",
        b'D' => "a GNU directory dump",
        b'M' => "part of a multi-volume archive",
        b'0' | b'\0' | b'7' | b'5' | b'L' | b'K' | b'x' | b'X' | b'g' | b'V' => return None,
        _ => "an entry of an unknown type",
    })
}

/// Walks `bytes` (a tar, or a gzip member holding one), checking every header
/// and calling `each` with each entry and its data source. `each` may read up
/// to the entry's size from the source; what it leaves is skipped.
fn walk(
    bytes: &[u8],
    limits: &Limits,
    mut each: impl FnMut(&Entry, &mut Data) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut src = Source::new(bytes, limits)?;
    let zip_limits = kaizip::Limits {
        max_depth: limits.max_depth,
        ..kaizip::Limits::default()
    };
    let mut block = [0u8; BLOCK];
    let mut at = 0u64;
    let mut pending = Pending::default();
    let (mut count, mut total) = (0usize, 0u64);
    let mut names = Names::default();
    let mut folders = BTreeSet::new();
    let mut global_mtime = None;
    let counted = |count: &mut usize| {
        *count += 1;
        match *count > limits.max_entries {
            true => Err(Error::TooManyEntries {
                count: *count,
                max: limits.max_entries,
            }),
            false => Ok(()),
        }
    };
    loop {
        if !src.fill(&mut block)? {
            return Err(Error::Truncated);
        }
        if header::is_zero(&block) {
            if pending.name.is_some() || pending.link || pending.pax.is_some() {
                return Err(Error::Chain {
                    why: "a long name or pax header has no entry after it",
                });
            }
            return end(&mut src, at);
        }
        let mut head = Header::parse(&block, at)?;
        at += BLOCK as u64;
        // A pax size overrides the header's size field (POSIX), for the file
        // or folder the pax header belongs to; the long names, labels and pax
        // headers between keep their own. Its data, padding and the next
        // header follow it, and it is held to the limits below as any size.
        if !matches!(head.kind, b'L' | b'K' | b'V' | b'x' | b'X' | b'g')
            && let Some(size) = pending.pax.as_ref().and_then(|p| p.size)
        {
            head.size = size;
        }
        // Saturating: a pax size may be near u64::MAX, and is refused (too
        // large, or cut short) before any of it is read.
        let padded = head
            .size
            .div_ceil(BLOCK as u64)
            .saturating_mul(BLOCK as u64);
        at = at.saturating_add(padded);
        let shown = || names::shown(&head.name);
        if let Some(kind) = special(head.kind) {
            return Err(Error::Special {
                name: shown(),
                kind,
            });
        }
        match head.kind {
            b'L' | b'K' => {
                if head.size > names::MAX_NAME as u64 + 1 {
                    return Err(Error::Name {
                        name: String::from("a long name"),
                        why: "it is too long",
                    });
                }
                let mut data = Vec::new();
                src.take(head.size, |b| {
                    data.extend_from_slice(b);
                    Ok(())
                })?;
                skip(&mut src, padded - head.size)?;
                let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
                data.truncate(end);
                if head.kind == b'L' {
                    if pending.name.replace(data).is_some() {
                        return Err(Error::Chain {
                            why: "two long names in a row",
                        });
                    }
                } else if std::mem::replace(&mut pending.link, true) {
                    return Err(Error::Chain {
                        why: "two long link names in a row",
                    });
                }
                continue;
            }
            b'V' => {
                // A volume label names the archive, not an entry: skipped,
                // and counted so labels cannot repeat without end.
                counted(&mut count)?;
                skip(&mut src, padded)?;
                continue;
            }
            b'x' | b'X' | b'g' => {
                if head.size > limits.max_pax {
                    return Err(Error::Pax {
                        why: "it is too long",
                    });
                }
                let mut data = Vec::new();
                src.take(head.size, |b| {
                    data.extend_from_slice(b);
                    Ok(())
                })?;
                skip(&mut src, padded - head.size)?;
                let pax = header::pax(&data)?;
                if head.kind != b'g' {
                    if pending.pax.replace(pax).is_some() {
                        return Err(Error::Chain {
                            why: "two pax headers in a row",
                        });
                    }
                } else {
                    // A global size would stand for every later entry's: it
                    // is refused, never applied.
                    if pax.path.is_some() || pax.linkpath.is_some() || pax.size.is_some() {
                        return Err(Error::Pax {
                            why: "a global header sets a name or a size",
                        });
                    }
                    global_mtime = pax.mtime.or(global_mtime);
                    counted(&mut count)?;
                }
                continue;
            }
            _ => {}
        }
        // A file or a folder, with what is pending.
        let pending = std::mem::take(&mut pending);
        if pending.link {
            return Err(Error::Chain {
                why: "a long link name belongs to an entry that is not a link",
            });
        }
        let pax = pending.pax.unwrap_or_default();
        if pax.linkpath.is_some() {
            return Err(Error::Chain {
                why: "a pax link name belongs to an entry that is not a link",
            });
        }
        let raw = match (pax.path, pending.name) {
            (Some(_), Some(_)) => {
                return Err(Error::Chain {
                    why: "an entry has both a pax path and a long name",
                });
            }
            (Some(path), None) => path,
            (None, Some(name)) => utf8(name)?,
            (None, None) => utf8(head.name.clone())?,
        };
        let name = strip_dot(&raw);
        if name.is_empty() && !raw.is_empty() && (head.kind == b'5' || raw.ends_with('/')) {
            // The archive's own root, `./` (`tar -C dir -czf x.tgz .`): not
            // an entry, but counted.
            if head.size != 0 {
                return Err(Error::Damaged {
                    name: raw,
                    why: "a folder says it holds data",
                });
            }
            counted(&mut count)?;
            continue;
        }
        let (path, dir) = names::check(if name.is_empty() { &raw } else { name }, &zip_limits)?;
        let dir = dir || head.kind == b'5';
        if dir && head.size != 0 {
            return Err(Error::Damaged {
                name: path,
                why: "a folder says it holds data",
            });
        }
        counted(&mut count)?;
        if head.size > limits.max_entry {
            return Err(Error::TooLarge {
                name: path,
                size: head.size,
                max: limits.max_entry,
            });
        }
        total = total.saturating_add(head.size);
        if total > limits.max_total {
            return Err(Error::TooLarge {
                name: String::from("everything in it"),
                size: total,
                max: limits.max_total,
            });
        }
        names.take(&path, dir)?;
        // The folders a name implies are made too, so they are counted: deep
        // names could otherwise make far more folders than entries.
        for (i, _) in path.match_indices('/') {
            if !folders.contains(&path[..i]) {
                folders.insert(String::from(&path[..i]));
                counted(&mut count)?;
            }
        }
        if dir {
            folders.insert(path.clone());
        }
        let entry = Entry {
            path,
            kind: if dir { Kind::Folder } else { Kind::File },
            size: head.size,
            mtime: pax.mtime.or(global_mtime).unwrap_or(head.mtime),
        };
        let mut data = Data {
            src: &mut src,
            left: head.size,
        };
        each(&entry, &mut data)?;
        let left = data.left;
        skip(&mut src, left + (padded - head.size))?;
    }
}

/// An entry's data, read no further than its size.
struct Data<'s, 'a> {
    src: &'s mut Source<'a>,
    left: u64,
}

impl Data<'_, '_> {
    fn take(&mut self, n: u64, each: impl FnMut(&[u8]) -> Result<(), Error>) -> Result<(), Error> {
        let n = n.min(self.left);
        self.left -= n;
        self.src.take(n, each)
    }
}

/// `raw` without its leading `./` parts (`./a`, `././a`), and `.` as nothing:
/// how `tar -C dir -cf x.tar .` names entries. `.` and `..` anywhere else
/// are still refused by the name check.
fn strip_dot(raw: &str) -> &str {
    let mut name = raw;
    while let Some(rest) = name.strip_prefix("./") {
        name = rest;
    }
    if name == "." { "" } else { name }
}

/// The record size tar writes in (20 blocks): what follows two zero blocks
/// up to its end is ignored.
const RECORD: u64 = 10240;

/// The archive's end, at the zero block at `at`. One zero block, then
/// nothing, is taken. Two are its end proper, and the rest of the record
/// they end is ignored (some writers leave junk there). Past that, or after
/// one zero block, only zeros may follow, so no entry can hide after the end.
fn end(src: &mut Source, at: u64) -> Result<(), Error> {
    let mut block = [0u8; BLOCK];
    if !src.fill(&mut block)? {
        return src.finish();
    }
    if !header::is_zero(&block) {
        return Err(Error::NotTar("there is data after its end"));
    }
    let after = at + 2 * BLOCK as u64;
    let record_end = after.div_ceil(RECORD) * RECORD;
    let mut left = record_end - after;
    while left > 0 {
        let want = left.min(BLOCK as u64) as usize;
        let n = src.read(&mut block[..want])?;
        if n == 0 {
            break;
        }
        left -= n as u64;
    }
    src.finish()
}

fn utf8(name: Vec<u8>) -> Result<String, Error> {
    String::from_utf8(name).map_err(|e| Error::Name {
        name: names::shown(e.as_bytes()),
        why: "it is not UTF-8",
    })
}

fn skip(src: &mut Source, n: u64) -> Result<(), Error> {
    src.take(n, |_| Ok(()))
}

/// A tar or .tar.gz archive whose every entry passed [`Limits`].
pub struct Archive<'a> {
    bytes: &'a [u8],
    entries: Vec<Entry>,
    limits: Limits,
}

impl<'a> Archive<'a> {
    /// Reads `bytes` whole (a .tar.gz is told by its gzip magic) and checks
    /// every header and every name: the whole archive is refused at the first
    /// that fails, with why.
    pub fn open(bytes: &'a [u8], limits: Limits) -> Result<Self, Error> {
        let mut entries = Vec::new();
        walk(bytes, &limits, |entry, _| {
            entries.push(entry.clone());
            Ok(())
        })?;
        Ok(Self {
            bytes,
            entries,
            limits,
        })
    }

    /// Every entry, in the archive's order: the list.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// What [`Archive::extract`] will do, in order: each folder once (those a
    /// name implies first), each file with its size.
    pub fn plan(&self) -> Vec<Step> {
        let mut made = BTreeSet::new();
        let mut steps = Vec::new();
        for entry in &self.entries {
            let parents = entry.path.match_indices('/').map(|(i, _)| &entry.path[..i]);
            let own = (entry.kind == Kind::Folder).then_some(entry.path.as_str());
            for folder in parents.chain(own) {
                if made.insert(folder) {
                    steps.push(Step::Folder(String::from(folder)));
                }
            }
            if entry.kind == Kind::File {
                steps.push(Step::File(entry.path.clone(), entry.size));
            }
        }
        steps
    }

    /// Extracts every entry to `out`, following [`Archive::plan`]: the
    /// archive is walked again and held to what the first pass found.
    pub fn extract(&self, out: &mut dyn Unpack) -> Result<(), Error> {
        let mut made = BTreeSet::new();
        let mut at = 0;
        walk(self.bytes, &self.limits, |entry, src| {
            if self.entries.get(at) != Some(entry) {
                return Err(Error::Io(String::from(
                    "the archive changed while it was read",
                )));
            }
            at += 1;
            let parents = entry.path.match_indices('/').map(|(i, _)| &entry.path[..i]);
            let own = (entry.kind == Kind::Folder).then_some(entry.path.as_str());
            for folder in parents.chain(own) {
                if made.insert(String::from(folder)) {
                    out.folder(folder).map_err(Error::Io)?;
                }
            }
            if entry.kind == Kind::File {
                out.begin(&entry.path, entry.size).map_err(Error::Io)?;
                src.take(entry.size, |b| out.write(b).map_err(Error::Io))?;
                out.end().map_err(Error::Io)?;
            }
            Ok(())
        })
    }
}
