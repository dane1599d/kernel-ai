//! An archive opened: every header read and checked in one pass before
//! anything is extracted, then a second pass that extracts what the first
//! listed. Both passes walk the archive the same way ([`walk`]).

use kaizip::names::{self, Names};
use kaizip::{Kind, Unpack};
use std::collections::BTreeSet;

use crate::header::{self, BLOCK, Format, Header, Pax};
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
        b'V' => "a volume label",
        b'0' | b'\0' | b'7' | b'5' | b'L' | b'K' | b'x' | b'g' => return None,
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
            return src.finish();
        }
        let head = Header::parse(&block, at)?;
        at += BLOCK as u64;
        let padded = head.size.div_ceil(BLOCK as u64) * BLOCK as u64;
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
                if head.format != Format::Gnu {
                    return Err(Error::Chain {
                        why: "a GNU long name is in a header that is not GNU's",
                    });
                }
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
            b'x' | b'g' => {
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
                if head.kind == b'x' {
                    if pending.pax.replace(pax).is_some() {
                        return Err(Error::Chain {
                            why: "two pax headers in a row",
                        });
                    }
                } else {
                    if pax.path.is_some() || pax.linkpath.is_some() || pax.size.is_some() {
                        return Err(Error::Pax {
                            why: "a global header sets a name or a size",
                        });
                    }
                    count += 1;
                    if count > limits.max_entries {
                        return Err(Error::TooManyEntries {
                            count,
                            max: limits.max_entries,
                        });
                    }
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
        if let Some(size) = pax.size
            && size != head.size
        {
            return Err(Error::PaxSize {
                name: names::shown(raw.as_bytes()),
            });
        }
        let (path, dir) = names::check(&raw, &zip_limits)?;
        let dir = dir || head.kind == b'5';
        if dir && head.size != 0 {
            return Err(Error::Damaged {
                name: path,
                why: "a folder says it holds data",
            });
        }
        count += 1;
        if count > limits.max_entries {
            return Err(Error::TooManyEntries {
                count,
                max: limits.max_entries,
            });
        }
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
        let entry = Entry {
            path,
            kind: if dir { Kind::Folder } else { Kind::File },
            size: head.size,
            mtime: pax.mtime.unwrap_or(head.mtime),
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
