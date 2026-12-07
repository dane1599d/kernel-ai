//! CUE sheets.

use crate::path::{Location, clean_base, locate};
use crate::text::{Lines, decode, strip_bom, trim};
use crate::{Budget, Ceiling, Encoding, Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueTrack {
    /// 1 to 99. Every `TRACK` is taken as audio whatever its data type says.
    pub number: u8,
    pub title: Option<String>,
    pub performer: Option<String>,
    /// `INDEX 00`, in 75ths of a second.
    pub pregap_frames: Option<u64>,
    /// `INDEX 01`, in 75ths of a second.
    pub start_frames: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CueFile {
    pub location: Location,
    pub tracks: Vec<CueTrack>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CueSheet {
    pub title: Option<String>,
    pub performer: Option<String>,
    /// `REM DATE`.
    pub date: Option<String>,
    /// `REM GENRE`.
    pub genre: Option<String>,
    pub files: Vec<CueFile>,
}

/// An audio file's rate and length, as `kaiaudio` gives them (`rate` and
/// `frames()`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Media {
    pub sample_rate: u32,
    /// Samples per channel.
    pub frames: u64,
}

/// A track in samples (per channel) of its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackSpan {
    /// Index into `CueSheet::files`.
    pub file: usize,
    pub number: u8,
    pub title: Option<String>,
    pub performer: Option<String>,
    /// Where `INDEX 00` puts the pregap, if there is one.
    pub pregap: Option<u64>,
    pub start: u64,
    /// Where the next track in the file starts, or the end of the file.
    pub end: u64,
}

fn samples(frames: u64, rate: u32) -> Result<u64, Error> {
    Ok(frames.checked_mul(rate as u64).ok_or(Error::Overflow)? / 75)
}

impl CueSheet {
    /// Each track's start and end in samples. `media` holds one entry per
    /// `FILE`, in order.
    pub fn spans(&self, media: &[Media]) -> Result<Vec<TrackSpan>, Error> {
        if media.len() != self.files.len() || media.iter().any(|m| m.sample_rate == 0) {
            return Err(Error::Media);
        }
        let total: usize = self.files.iter().map(|f| f.tracks.len()).sum();
        let mut out = Vec::with_capacity(total);
        // The fields are public, so a sheet may not be what `read_cue` makes.
        for f in &self.files {
            let mut prev = 0;
            for t in &f.tracks {
                if t.start_frames < prev || t.pregap_frames.is_some_and(|g| g > t.start_frames) {
                    return Err(Error::SpanBackwards(t.number));
                }
                prev = t.start_frames;
            }
        }
        for (fi, (f, m)) in self.files.iter().zip(media).enumerate() {
            let at = |frames: u64| samples(frames, m.sample_rate);
            for (i, t) in f.tracks.iter().enumerate() {
                let start = at(t.start_frames)?;
                if start > m.frames {
                    return Err(Error::PastEnd(t.number));
                }
                let end = match f.tracks.get(i + 1) {
                    Some(next) => {
                        let e = at(next.start_frames)?;
                        // The next one is checked on its own turn; here it
                        // only has to leave this one a place to end.
                        e.min(m.frames)
                    }
                    None => m.frames,
                };
                out.push(TrackSpan {
                    file: fi,
                    number: t.number,
                    title: t.title.clone(),
                    performer: t.performer.clone(),
                    pregap: {
                        let g = t.pregap_frames.map(at).transpose()?;
                        if g.is_some_and(|g| g > m.frames) {
                            return Err(Error::PastEnd(t.number));
                        }
                        g
                    },
                    start,
                    end,
                });
            }
        }
        Ok(out)
    }
}

/// A quoted string, or what is left of the line.
fn value(rest: &str, n: usize) -> Result<&str, Error> {
    let rest = rest.trim();
    match rest.strip_prefix('"') {
        Some(r) => r.split_once('"').map(|(v, _)| v).ok_or(Error::Syntax(n)),
        None => Ok(rest),
    }
}

/// `mm:ss:ff` in 75ths of a second.
fn time(s: &str, n: usize) -> Result<u64, Error> {
    let mut p = s.split(':');
    let (Some(m), Some(sec), Some(f), None) = (p.next(), p.next(), p.next(), p.next()) else {
        return Err(Error::Syntax(n));
    };
    let num = |x: &str, max_len: usize| -> Result<u64, Error> {
        if x.is_empty() || x.len() > max_len || !x.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::Syntax(n));
        }
        x.parse().map_err(|_| Error::Syntax(n))
    };
    let (m, sec, f) = (num(m, 6)?, num(sec, 2)?, num(f, 2)?);
    if sec >= 60 {
        return Err(Error::Time(n));
    }
    if f >= 75 {
        return Err(Error::Frame(n));
    }
    // 6 digits of minutes cannot overflow.
    Ok((m * 60 + sec) * 75 + f)
}

struct Building {
    number: u8,
    title: Option<String>,
    performer: Option<String>,
    i0: Option<u64>,
    i1: Option<u64>,
}

fn finish(sheet: &mut CueSheet, cur: &mut Option<Building>) -> Result<(), Error> {
    if let Some(b) = cur.take() {
        let start_frames = b.i1.ok_or(Error::NoIndex(b.number))?;
        if let Some(f) = sheet.files.last_mut() {
            f.tracks.push(CueTrack {
                number: b.number,
                title: b.title,
                performer: b.performer,
                pregap_frames: b.i0,
                start_frames,
            });
        }
    }
    Ok(())
}

/// Reads a cue sheet. `base` is the folder it is in, for its `FILE`s.
pub fn read_cue(bytes: &[u8], base: &str, enc: Encoding, l: &Limits) -> Result<CueSheet, Error> {
    if bytes.len() > l.max_input {
        return Err(Error::TooBig(Ceiling::Input));
    }
    let base = clean_base(base, l).map_err(Error::Path)?;
    let (bytes, enc) = strip_bom(bytes, enc);
    let mut lines = Lines::new(bytes, l);
    let mut sheet = CueSheet::default();
    let mut cur: Option<Building> = None;
    let mut last_number = 0u8;
    let mut count = 0usize;
    let mut budget = Budget::new(l);
    let keep = |s: &str, b: &mut Budget| -> Result<Option<String>, Error> {
        if s.is_empty() || s.len() > l.max_text || s.chars().any(char::is_control) {
            return Ok(None);
        }
        b.take(s.len())?;
        Ok(Some(String::from(s)))
    };
    while let Some((n, raw)) = lines.next_line()? {
        let line = decode(trim(raw), enc, n)?;
        if line.is_empty() {
            continue;
        }
        let (cmd, rest) = line.split_once([' ', '\t']).unwrap_or((&line, ""));
        let rest = rest.trim();
        let is = |c: &str| cmd.eq_ignore_ascii_case(c);
        if is("FILE") {
            finish(&mut sheet, &mut cur)?;
            count += 1;
            if count > l.max_entries {
                return Err(Error::TooBig(Ceiling::Entries));
            }
            let name = if rest.starts_with('"') {
                value(rest, n)?
            } else {
                rest.split_whitespace().next().unwrap_or("")
            };
            let location = locate(name, &base, l).map_err(Error::Path)?;
            budget.take(match &location {
                Location::Local(s) | Location::Remote(s) => s.len(),
            })?;
            sheet.files.push(CueFile {
                location,
                tracks: Vec::new(),
            });
        } else if is("TRACK") {
            finish(&mut sheet, &mut cur)?;
            if sheet.files.is_empty() {
                return Err(Error::TrackBeforeFile(n));
            }
            count += 1;
            if count > l.max_entries {
                return Err(Error::TooBig(Ceiling::Entries));
            }
            let num = rest.split_whitespace().next().unwrap_or("");
            let number = match num.parse::<u8>() {
                Ok(v) if (1..=99).contains(&v) && num.bytes().all(|b| b.is_ascii_digit()) => v,
                _ => return Err(Error::TrackNumber(n)),
            };
            if number <= last_number {
                return Err(Error::TrackOrder(n));
            }
            last_number = number;
            cur = Some(Building {
                number,
                title: None,
                performer: None,
                i0: None,
                i1: None,
            });
        } else if is("INDEX") {
            let Some(b) = cur.as_mut() else {
                return Err(Error::IndexBeforeTrack(n));
            };
            let mut p = rest.split_whitespace();
            let (Some(idx), Some(t), None) = (p.next(), p.next(), p.next()) else {
                return Err(Error::Syntax(n));
            };
            if idx.len() > 2 || !idx.bytes().all(|c| c.is_ascii_digit()) || idx.is_empty() {
                return Err(Error::Syntax(n));
            }
            let at = time(t, n)?;
            match idx.parse::<u8>().unwrap_or(u8::MAX) {
                0 => {
                    if b.i0.replace(at).is_some() {
                        return Err(Error::Duplicate(n));
                    }
                    if b.i1.is_some_and(|i1| at > i1) {
                        return Err(Error::Backwards(n));
                    }
                    // The pregap begins after the track before it starts.
                    let before = sheet
                        .files
                        .last()
                        .and_then(|f| f.tracks.last())
                        .map(|t| t.start_frames);
                    if before.is_some_and(|p| at < p) {
                        return Err(Error::Backwards(n));
                    }
                }
                1 => {
                    if b.i1.replace(at).is_some() {
                        return Err(Error::Duplicate(n));
                    }
                    if b.i0.is_some_and(|i0| i0 > at) {
                        return Err(Error::Backwards(n));
                    }
                    let before = sheet
                        .files
                        .last()
                        .and_then(|f| f.tracks.last())
                        .map(|t| t.start_frames);
                    if before.is_some_and(|p| at < p) {
                        return Err(Error::Backwards(n));
                    }
                }
                _ => {}
            }
        } else if is("TITLE") || is("PERFORMER") {
            let v = keep(value(rest, n)?, &mut budget)?;
            let (title, performer) = match cur.as_mut() {
                Some(b) => (&mut b.title, &mut b.performer),
                None => (&mut sheet.title, &mut sheet.performer),
            };
            if is("TITLE") {
                *title = v;
            } else {
                *performer = v;
            }
        } else if is("REM") && cur.is_none() && sheet.files.is_empty() {
            let (what, v) = rest.split_once(' ').unwrap_or((rest, ""));
            if what.eq_ignore_ascii_case("DATE") {
                sheet.date = keep(value(v, n)?, &mut budget)?;
            } else if what.eq_ignore_ascii_case("GENRE") {
                sheet.genre = keep(value(v, n)?, &mut budget)?;
            }
        }
        // CATALOG, ISRC, FLAGS, PREGAP, SONGWRITER, ...: not read.
    }
    finish(&mut sheet, &mut cur)?;
    Ok(sheet)
}
