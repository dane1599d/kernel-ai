//! The file: header, then blocks split on empty lines. Line ends are made LF
//! and NUL is made U+FFFD first, as the spec's preprocessing has it; a block
//! is read as a region, a style, or a cue, else dropped.

use crate::settings;
use crate::text;
use crate::time::timing;
use crate::{Cue, Error, Limits, Track};
use alloc::string::String;
use alloc::vec::Vec;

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

struct Lines<'a> {
    text: &'a str,
    /// Start and end byte of each line.
    at: Vec<(usize, usize)>,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Lines<'a> {
        let mut at = Vec::new();
        let mut start = 0;
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                at.push((start, i));
                start = i + 1;
            }
        }
        if start < text.len() {
            at.push((start, text.len()));
        }
        Lines { text, at }
    }

    fn len(&self) -> usize {
        self.at.len()
    }

    fn get(&self, i: usize) -> &'a str {
        let (a, b) = self.at[i];
        &self.text[a..b]
    }

    fn blank(&self, i: usize) -> bool {
        self.at[i].0 == self.at[i].1
    }

    fn arrow(&self, i: usize) -> bool {
        self.get(i).contains("-->")
    }

    /// Lines `from..to` as one text, line ends kept between them.
    fn span(&self, from: usize, to: usize) -> &'a str {
        if from >= to {
            return "";
        }
        &self.text[self.at[from].0..self.at[to - 1].1]
    }

    /// The first blank line at or after `i`, or the end.
    fn block_end(&self, mut i: usize) -> usize {
        while i < self.len() && !self.blank(i) {
            i += 1;
        }
        i
    }
}

/// `REGION` or `STYLE` alone on a line, with trailing space or tab allowed.
fn is_head(line: &str, word: &str) -> bool {
    line.strip_prefix(word)
        .is_some_and(|r| r.trim_matches([' ', '\t']).is_empty())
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
    let lines = Lines::new(&norm);
    if lines.len() == 0 {
        return Err(Error::BadHeader);
    }
    let rest = lines
        .get(0)
        .strip_prefix("WEBVTT")
        .ok_or(Error::BadHeader)?;
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return Err(Error::BadHeader);
    }
    let mut track = Track {
        header: String::from(rest.trim_matches([' ', '\t'])),
        header_lines: Vec::new(),
        regions: Vec::new(),
        styles: Vec::new(),
        cues: Vec::new(),
        skipped: 0,
    };
    let depth = limits.max_depth.min(MAX_DEPTH);
    let n = lines.len();
    // The rest of the header block; a timing line there starts the cues.
    let mut i = 1;
    let mut bytes = 0;
    while i < n && !lines.blank(i) && !lines.arrow(i) {
        bytes += lines.get(i).len();
        check(bytes, limits.max_block, "header")?;
        track.header_lines.push(String::from(lines.get(i)));
        i += 1;
    }
    let mut blocks = 0;
    while i < n {
        if lines.blank(i) {
            i += 1;
            continue;
        }
        let first = lines.get(i);
        let head = if !track.cues.is_empty() {
            None
        } else if is_head(first, "REGION") {
            Some(true)
        } else if is_head(first, "STYLE") {
            Some(false)
        } else {
            None
        };
        if let Some(region) = head {
            let mut j = i + 1;
            while j < n && !lines.blank(j) && !lines.arrow(j) {
                j += 1;
            }
            if j < n && !lines.blank(j) {
                // A timing line inside: not a style, and the line starts a block.
                track.skipped += 1;
                i = j;
                continue;
            }
            let body = lines.span(i + 1, j);
            blocks += 1;
            check(blocks, limits.max_blocks, "blocks")?;
            check(body.len(), limits.max_block, "block")?;
            let list = if region {
                &mut track.regions
            } else {
                &mut track.styles
            };
            list.push(String::from(body));
            i = j;
            continue;
        }
        // A cue: the timing line is this one, or the next with this an id.
        let (id, at) = if lines.arrow(i) {
            (None, i)
        } else if i + 1 < n && !lines.blank(i + 1) && lines.arrow(i + 1) {
            (Some(first), i + 1)
        } else {
            track.skipped += 1;
            i = lines.block_end(i + 1);
            continue;
        };
        let Some((start, end, tail)) = timing(lines.get(at)) else {
            track.skipped += 1;
            i = lines.block_end(at + 1);
            continue;
        };
        let mut j = at + 1;
        while j < n && !lines.blank(j) && !lines.arrow(j) {
            j += 1;
        }
        let payload = lines.span(at + 1, j);
        check(track.cues.len() + 1, limits.max_cues, "cues")?;
        check(payload.len(), limits.max_cue, "cue text")?;
        check(id.map_or(0, str::len), limits.max_cue, "cue id")?;
        track.cues.push(Cue {
            id: id.map(String::from),
            start,
            end,
            settings: settings::parse(tail),
            text: text::parse(payload, depth)?,
        });
        i = j;
    }
    Ok(track)
}
