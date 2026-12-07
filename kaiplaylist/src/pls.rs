//! PLS.

use crate::path::{clean_base, locate};
use crate::text::{Lines, clean_title, decode, seconds_ms, starts_with_ci, strip_bom, trim};
use crate::{Budget, Ceiling, Encoding, Entry, Error, Limits, Location, Playlist, Refused};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Default)]
struct Slot {
    file: Option<(usize, String)>,
    title: Option<String>,
    has_title: bool,
    length: Option<u64>,
    has_length: bool,
}

/// The index of `File3` (3); held to `1..=max`, which also bounds the
/// entries: there is at most one slot for each.
fn key_index(key: &str, name: &str, max: usize) -> Option<Result<u32, ()>> {
    if !starts_with_ci(key, name) {
        return None;
    }
    let digits = &key[name.len()..];
    Some(match digits.parse::<u32>() {
        Ok(i) if i >= 1 && i as usize <= max && digits.bytes().all(|b| b.is_ascii_digit()) => Ok(i),
        _ => Err(()),
    })
}

/// Reads a PLS. `base` is the playlist's folder.
pub fn read_pls(bytes: &[u8], base: &str, enc: Encoding, l: &Limits) -> Result<Playlist, Error> {
    if bytes.len() > l.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    let base = clean_base(base, l).map_err(Error::Path)?;
    let (bytes, enc) = strip_bom(bytes, enc);
    let mut lines = Lines::new(bytes, l);
    let mut slots: BTreeMap<u32, Slot> = BTreeMap::new();
    let mut declared: Option<u64> = None;
    let mut started = false;
    let mut budget = Budget::new(l);
    while let Some((n, raw)) = lines.next_line()? {
        let line = decode(trim(raw), enc, n)?;
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        if !started {
            if !line.eq_ignore_ascii_case("[playlist]") {
                return Err(Error::NotPls);
            }
            started = true;
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(Error::Syntax(n));
        };
        let (key, value) = (key.trim(), value.trim());
        if key.eq_ignore_ascii_case("NumberOfEntries") {
            if declared.is_some() {
                return Err(Error::Duplicate(n));
            }
            declared = Some(value.parse().map_err(|_| Error::Syntax(n))?);
        } else if let Some(i) = key_index(key, "File", l.max_entries) {
            let i = i.map_err(|()| Error::Index(n))?;
            let s = slots.entry(i).or_default();
            if s.file.is_some() {
                return Err(Error::Duplicate(n));
            }
            budget.take(value.len())?;
            s.file = Some((n, String::from(value)));
        } else if let Some(i) = key_index(key, "Title", l.max_entries) {
            let i = i.map_err(|()| Error::Index(n))?;
            let s = slots.entry(i).or_default();
            if s.has_title {
                return Err(Error::Duplicate(n));
            }
            s.has_title = true;
            s.title = clean_title(value, l.max_text).map(String::from);
            budget.take(s.title.as_ref().map_or(0, String::len))?;
        } else if let Some(i) = key_index(key, "Length", l.max_entries) {
            let i = i.map_err(|()| Error::Index(n))?;
            let s = slots.entry(i).or_default();
            if s.has_length {
                return Err(Error::Duplicate(n));
            }
            s.has_length = true;
            s.length = seconds_ms(value);
        } else if key.starts_with('[') {
            return Err(Error::Syntax(n));
        }
        // Version and anything else: not read.
    }
    if !started {
        return Err(Error::NotPls);
    }
    // 1, 2, 3 ... with a File for each: nothing missing, nothing past.
    let mut out = Playlist {
        entries: Vec::new(),
        refused: Vec::new(),
        encoding: enc,
    };
    for (expect, (i, s)) in (1u32..).zip(slots) {
        if i != expect {
            return Err(Error::Missing(expect));
        }
        let Some((n, file)) = s.file else {
            return Err(Error::Missing(i));
        };
        match locate(&file, &base, l) {
            Ok(location) => {
                let size = match &location {
                    Location::Local(p) | Location::Remote(p) => p.len(),
                };
                budget.take(size)?;
                out.entries.push(Entry {
                    location,
                    title: s.title,
                    duration_ms: s.length,
                });
            }
            Err(why) => out.refused.push(Refused { line: n, why }),
        }
    }
    let found = out.entries.len() + out.refused.len();
    if let Some(d) = declared.filter(|&d| d != found as u64) {
        return Err(Error::Count { declared: d, found });
    }
    Ok(out)
}
