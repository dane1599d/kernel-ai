//! The file: header, then blocks split on empty lines. Line ends are made LF
//! and NUL is made U+FFFD first, as the spec's preprocessing has it; a block
//! is read as a region, a style, or a cue, else dropped. Lines are read by a
//! byte position, so nothing is built per line.

use crate::settings;
use crate::text::{self, Fail};
use crate::time::timing;
use crate::{Cue, Error, Limits, Track};
use alloc::string::String;

/// The deepest nesting whatever `Limits` says.
const MAX_DEPTH: usize = 256;

/// CR and CRLF are LF; NUL is U+FFFD.
fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\0' => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
    out
}

struct Src<'a>(&'a str);

impl<'a> Src<'a> {
    /// The line at `pos`, and where the next starts.
    fn line(&self, pos: usize) -> (&'a str, usize) {
        let rest = &self.0[pos..];
        match rest.find('\n') {
            Some(i) => (&rest[..i], pos + i + 1),
            None => (rest, self.0.len()),
        }
    }

    fn done(&self, pos: usize) -> bool {
        pos >= self.0.len()
    }

    /// Past the lines from `pos` up to an empty line or one with `-->`, which
    /// is left for the next block. Returns where the lines end (the last one's
    /// last byte) and where the next block starts.
    fn block(&self, mut pos: usize) -> (usize, usize) {
        let mut end = pos;
        while !self.done(pos) {
            let (l, next) = self.line(pos);
            if l.is_empty() || l.contains("-->") {
                break;
            }
            end = pos + l.len();
            pos = next;
        }
        (end, pos)
    }
}

/// `REGION` or `STYLE` alone on a line, with trailing space or tab allowed.
fn is_head(line: &str, word: &str) -> bool {
    line.strip_prefix(word)
        .is_some_and(|r| r.trim_matches([' ', '\t', '\u{c}']).is_empty())
}

fn check(len: usize, max: usize, what: &'static str) -> Result<(), Error> {
    if len > max {
        return Err(Error::TooBig(what));
    }
    Ok(())
}

pub(crate) fn run(input: &[u8], limits: &Limits) -> Result<Track, Error> {
    check(input.len(), limits.max_input, "input")?;
    let text = core::str::from_utf8(input).map_err(|_| Error::BadUtf8)?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let norm = normalize(text);
    let src = Src(&norm);
    let (first, mut pos) = src.line(0);
    let rest = first.strip_prefix("WEBVTT").ok_or(Error::BadHeader)?;
    if !(rest.is_empty() || rest.starts_with([' ', '\t', '\u{c}'])) {
        return Err(Error::BadHeader);
    }
    let title = rest.trim_matches([' ', '\t', '\u{c}']);
    check(title.len(), limits.max_block, "header")?;
    let mut track = Track {
        header: String::from(title),
        ..Track::default()
    };
    let depth = limits.max_depth.min(MAX_DEPTH);
    let mut nodes = limits.max_nodes;
    // The rest of the header block; a timing line there starts the cues.
    let mut bytes = title.len();
    while !src.done(pos) {
        let (l, next) = src.line(pos);
        if l.is_empty() || l.contains("-->") {
            break;
        }
        bytes += l.len();
        check(bytes, limits.max_block, "header")?;
        track.header_lines.push(String::from(l));
        pos = next;
    }
    let mut blocks = 0;
    // A timing line has parsed: no more regions or styles, though the cue
    // may be dropped.
    let mut seen_cue = false;
    while !src.done(pos) {
        let (first, next) = src.line(pos);
        if first.is_empty() {
            pos = next;
            continue;
        }
        let second = (!src.done(next)).then(|| src.line(next));
        let arrow_second = second.is_some_and(|(l, _)| l.contains("-->"));
        let head = match () {
            _ if seen_cue || arrow_second => None,
            _ if is_head(first, "REGION") => Some(true),
            _ if is_head(first, "STYLE") => Some(false),
            _ => None,
        };
        if let Some(region) = head {
            // The lines up to a blank or timing line, kept; that line is next.
            let (end, after) = src.block(next);
            let body = &norm[next.min(end)..end];
            blocks += 1;
            check(blocks, limits.max_blocks, "blocks")?;
            check(body.len(), limits.max_block, "block")?;
            let list = if region {
                &mut track.regions
            } else {
                &mut track.styles
            };
            list.push(String::from(body));
            pos = after;
            continue;
        }
        // A cue: the timing line is this one, or the next with this an id.
        let (id, line, from) = match second {
            _ if first.contains("-->") => (None, first, next),
            Some((l, n)) if l.contains("-->") => (Some(first), l, n),
            _ => {
                // Not a cue: drop the block, to a blank or timing line.
                track.skipped += 1;
                pos = src.block(next).1;
                continue;
            }
        };
        let Some((start, end, tail)) = timing(line) else {
            track.skipped += 1;
            pos = src.block(from).1;
            continue;
        };
        seen_cue = true;
        let (last, after) = src.block(from);
        let payload = &norm[from.min(last)..last];
        pos = after;
        // Past a per-cue ceiling, the cue is dropped and the rest read.
        if payload.len() > limits.max_cue
            || id.is_some_and(|i| i.len() > limits.max_cue)
            || line.len() > limits.max_timing
        {
            track.skipped += 1;
            continue;
        }
        check(track.cues.len() + 1, limits.max_cues, "cues")?;
        let spans = match text::parse(payload, depth, &mut nodes) {
            Ok(spans) => spans,
            Err(Fail::Deep) => {
                track.skipped += 1;
                continue;
            }
            Err(Fail::Budget) => {
                // Out of nodes. A cue that nesting would drop anyway is
                // dropped, not fatal: read it once more without a budget
                // (one cue's text, so bounded) to see.
                let mut unlimited = usize::MAX;
                if matches!(text::parse(payload, depth, &mut unlimited), Err(Fail::Deep)) {
                    track.skipped += 1;
                    continue;
                }
                return Err(Error::TooBig("cue text nodes"));
            }
        };
        track.cues.push(Cue {
            id: id.map(String::from),
            start,
            end,
            settings: settings::parse(tail),
            text: spans,
        });
    }
    Ok(track)
}
