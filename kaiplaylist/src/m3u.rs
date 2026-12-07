//! M3U and extended M3U, and the M3U8 writer.

use crate::path::{Location, clean_base, locate};
use crate::text::{Lines, clean_title, decode, seconds_ms, starts_with_ci, strip_bom, trim};
use crate::{Budget, Ceiling, Encoding, Entry, Error, Limits, Playlist, Refused};
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

fn encoding_named(s: &str) -> Option<Encoding> {
    let s = s.trim();
    let is = |n: &str| s.eq_ignore_ascii_case(n);
    if is("utf-8") || is("utf8") {
        Some(Encoding::Utf8)
    } else if is("iso-8859-1") || is("iso8859-1") || is("latin1") || is("latin-1") {
        Some(Encoding::Latin1)
    } else {
        None
    }
}

/// `#EXTENC:` as the first thing after `#EXTM3U`, if it is there.
fn detect(bytes: &[u8], l: &Limits) -> Result<Option<Encoding>, Error> {
    let mut lines = Lines::new(bytes, l);
    let mut seen = 0;
    while let Some((n, raw)) = lines.next_line()? {
        let line = trim(raw);
        if line.is_empty() {
            continue;
        }
        // These lines are ASCII or the file is not one that names its encoding.
        let Ok(s) = core::str::from_utf8(line) else {
            return Ok(None);
        };
        if starts_with_ci(s, "#EXTENC:") {
            return encoding_named(&s[8..]).map(Some).ok_or(Error::Encoding(n));
        }
        seen += 1;
        if seen >= 2 || !starts_with_ci(s, "#EXTM3U") {
            return Ok(None);
        }
    }
    Ok(None)
}

/// `#EXTINF:` after the colon: a duration, maybe attributes, a comma, a title.
fn extinf(rest: &str, l: &Limits) -> (Option<u64>, Option<String>) {
    let (head, title) = match rest.split_once(',') {
        Some((h, t)) => (h, Some(t)),
        None => (rest, None),
    };
    let dur = head.split_whitespace().next().and_then(seconds_ms);
    let title = title
        .and_then(|t| clean_title(t, l.max_text))
        .map(String::from);
    (dur, title)
}

/// Reads an M3U or extended M3U. `base` is the playlist's folder.
pub fn read_m3u(bytes: &[u8], base: &str, enc: Encoding, l: &Limits) -> Result<Playlist, Error> {
    if bytes.len() > l.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    let base = clean_base(base, l).map_err(Error::Path)?;
    let (bytes, mut enc) = strip_bom(bytes, enc);
    if let Some(e) = detect(bytes, l)? {
        enc = e;
    }
    let mut out = Playlist {
        entries: Vec::new(),
        refused: Vec::new(),
        encoding: enc,
    };
    let mut budget = Budget::new(l);
    let mut pending: (Option<u64>, Option<String>) = (None, None);
    let mut lines = Lines::new(bytes, l);
    while let Some((n, raw)) = lines.next_line()? {
        let line = decode(trim(raw), enc, n)?;
        if line.is_empty() {
            continue;
        }
        if line.starts_with('#') {
            if starts_with_ci(&line, "#EXT-X-") {
                return Err(Error::Hls);
            }
            if starts_with_ci(&line, "#EXTINF:") {
                pending = extinf(&line[8..], l);
            }
            continue;
        }
        if out.entries.len() + out.refused.len() >= l.max_entries {
            return Err(Error::TooBig(Ceiling::Entries));
        }
        let (duration_ms, title) = core::mem::take(&mut pending);
        match locate(&line, &base, l) {
            Ok(location) => {
                let size = match &location {
                    Location::Local(s) | Location::Remote(s) => s.len(),
                };
                budget.take(size + title.as_ref().map_or(0, String::len))?;
                out.entries.push(Entry {
                    location,
                    title,
                    duration_ms,
                });
            }
            Err(why) => out.refused.push(Refused { line: n, why }),
        }
    }
    Ok(out)
}

/// Writes UTF-8 extended M3U: `#EXTM3U`, then for each entry an `#EXTINF`
/// (whole seconds, `-1` for unknown) and the path or URL. The same checks as
/// reading apply to each entry, so what is written reads back as what it was
/// (read with an empty folder); a title with a control character is `Title`.
pub fn write_m3u8(entries: &[Entry], l: &Limits) -> Result<String, Error> {
    if entries.len() > l.max_entries {
        return Err(Error::TooBig(Ceiling::Entries));
    }
    let mut out = String::from("#EXTM3U\n");
    for e in entries {
        let path = match &e.location {
            Location::Local(s) | Location::Remote(s) => s,
        };
        // Reading trims a line, so a path may not begin or end in space.
        if path.trim() != path.as_str() {
            return Err(Error::Path(crate::Refusal::Unclean));
        }
        // Must come back from `locate` as it is.
        match (locate(path, "", l), &e.location) {
            (Ok(Location::Local(p)), Location::Local(q)) if p == *q => {}
            (Ok(Location::Remote(p)), Location::Remote(q)) if p == *q => {}
            (Err(why), _) => return Err(Error::Path(why)),
            // A path that would have to change to be safe is not safe as is.
            _ => return Err(Error::Path(crate::Refusal::Unclean)),
        }
        let secs = e.duration_ms.map_or(-1, |m| (m / 1000) as i64);
        let title = match &e.title {
            Some(t) if clean_title(t, l.max_text) == Some(t.as_str()) => t.as_str(),
            Some(_) => return Err(Error::Title),
            None => "",
        };
        if out.len() + path.len() + title.len() + 34 > l.max_output {
            return Err(Error::TooBig(Ceiling::Output));
        }
        // A line that begins with `#` is a comment: `./` keeps it an entry,
        // and reading drops the `./` again.
        let dot = if path.starts_with('#') { "./" } else { "" };
        // Writing to a String cannot fail.
        let _ = write!(out, "#EXTINF:{secs},{title}\n{dot}{path}\n");
    }
    Ok(out)
}
