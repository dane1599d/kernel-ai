//! SubRip (`.srt`) read into the same [`Track`] and [`Cue`] the WebVTT reader
//! makes, so one player shows both.
//!
//! A file is blocks separated by blank lines (empty, or only spaces and tabs;
//! CRLF, CR and LF all end a line). A block is an optional index line, the
//! timing line, and the text lines up to the blank. An index that is not a
//! number is not kept (the cue has no id), and one that is a number is the
//! cue's `id`; a block with no index is fine. The timing line is
//! `H:MM:SS,mmm --> H:MM:SS,mmm` with `,` or `.` before the milliseconds
//! (one to three digits); the hours are one or two digits, so 0 to 99, minutes
//! and seconds one or two digits and at most 59; anything after the end time
//! on the line (the old `X1:` coordinates) is ignored. An end before the start
//! is kept, as the WebVTT reader keeps it: the cue is never active. A UTF-8
//! byte order mark is skipped.
//!
//! Text: `<b>`, `<i>` and `<u>` (any case) become [`Node::Element`]s of kind
//! `Bold`, `Italic` and `Underline` with no class, no annotation and the text
//! inside as children, nested as written, closed at the end of the cue if left
//! open; an end tag for what is not open is dropped. Every other tag
//! (`<font ...>`, `</font>`) is dropped and the text between kept; a tag's
//! name is read up to white space or `/`, so `<b class=x>` is bold, and `<br>`
//! or `<br/>` is a line feed. A `<` that does not start a tag stays text,
//! and a tag must end on its line with no `<` inside. Nothing else is interpreted
//! (no entities, no `{\an8}` positioning): the text is as written. Lines are
//! joined with LF.
//!
//! What is dropped and counted in `Track::skipped`: a block with no good timing
//! line, a cue with no text left (or only white space), one past
//! `Limits::max_cue` bytes of text and one whose timing line is past
//! `Limits::max_timing`. What is an error: bytes that are not UTF-8
//! ([`Error::BadUtf8`]), input past `max_input`, more than `max_cues` cues
//! or `max_nodes` nodes ([`Error::TooBig`]). A timing line met where the text
//! of a cue was going on (a missing blank line) starts the next cue, taking a
//! number line before it as that cue's index. Work is linear in the input.

use crate::{Cue, Error, Kind, Limits, Node, Settings, Track};
use alloc::string::String;
use alloc::vec::Vec;

/// The deepest nesting whatever `Limits` says.
const MAX_DEPTH: usize = 256;

impl Track {
    /// Reads SubRip text under `limits`.
    pub fn parse_srt(input: &[u8], limits: &Limits) -> Result<Track, Error> {
        if input.len() > limits.max_input {
            return Err(Error::TooBig("input"));
        }
        let input = input.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(input);
        let text = core::str::from_utf8(input).map_err(|_| Error::BadUtf8)?;
        Reader::new(limits).run(text)
    }
}

/// `Track::parse_srt` with the default ceilings.
pub fn parse_srt(input: &[u8]) -> Result<Track, Error> {
    Track::parse_srt(input, &Limits::default())
}

/// A line of `s` at `pos`, and where the next starts: CRLF, CR and LF end it,
/// and so does `CR CR LF` (a file converted twice).
fn line_at(s: &str, pos: usize) -> (&str, usize) {
    let rest = &s[pos..];
    match rest.find(['\n', '\r']) {
        None => (rest, s.len()),
        Some(i) => {
            let mut next = pos + i + 1;
            if rest.as_bytes()[i] == b'\r' {
                let tail = &rest.as_bytes()[i + 1..];
                if tail.starts_with(b"\r\n") {
                    next += 2;
                } else if tail.starts_with(b"\n") {
                    next += 1;
                }
            }
            (&rest[..i], next)
        }
    }
}

fn is_blank(l: &str) -> bool {
    l.bytes().all(|b| b == b' ' || b == b'\t')
}

/// One or two digits and their value.
fn small(s: &str) -> Option<(u64, &str)> {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=2).contains(&n) {
        return None;
    }
    Some((s[..n].parse().ok()?, &s[n..]))
}

/// `H:MM:SS,mmm` (or `.`) at the start of `s`: milliseconds, and the rest.
fn timestamp(s: &str) -> Option<(u64, &str)> {
    let (h, s) = small(s)?;
    let (m, s) = small(s.strip_prefix(':')?)?;
    let (sec, s) = small(s.strip_prefix(':')?)?;
    let s = s.strip_prefix([',', '.'])?;
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    if !(1..=3).contains(&n) || m > 59 || sec > 59 {
        return None;
    }
    // One to three digits, a fraction of a second: `5` is 500 ms.
    let ms = s[..n].parse::<u64>().ok()? * [100, 10, 1][n - 1];
    Some((((h * 60 + m) * 60 + sec) * 1000 + ms, &s[n..]))
}

/// `start --> end` with anything after the end ignored.
fn timing(line: &str) -> Option<(u64, u64)> {
    let blank = |c: char| matches!(c, ' ' | '\t');
    let s = line.trim_matches(blank);
    let (start, s) = timestamp(s)?;
    let s = s.trim_start_matches(blank).strip_prefix("-->")?;
    let (end, _) = timestamp(s.trim_start_matches(blank))?;
    Some((start, end))
}

fn is_index(l: &str) -> bool {
    let l = l.trim_matches([' ', '\t']);
    !l.is_empty() && l.len() <= 18 && l.bytes().all(|b| b.is_ascii_digit())
}

/// The cue being read.
struct Pending {
    id: Option<String>,
    start: u64,
    end: u64,
    text: String,
    /// The text went past `max_cue`: it is dropped, not stored.
    over: bool,
}

struct Reader<'l> {
    lim: &'l Limits,
    track: Track,
    nodes: usize,
    cur: Option<Pending>,
    /// An index line seen, waiting for its timing line.
    index: Option<String>,
    /// In a block that has no good timing, up to the blank line.
    junk: bool,
}

impl<'l> Reader<'l> {
    fn new(lim: &'l Limits) -> Self {
        Reader {
            lim,
            track: Track::default(),
            nodes: 0,
            cur: None,
            index: None,
            junk: false,
        }
    }

    fn run(mut self, text: &str) -> Result<Track, Error> {
        let mut pos = 0;
        while pos < text.len() {
            let (l, next) = line_at(text, pos);
            pos = next;
            self.line(l)?;
        }
        self.finish()?;
        if self.index.take().is_some() {
            self.track.skipped += 1;
        }
        Ok(self.track)
    }

    fn line(&mut self, l: &str) -> Result<(), Error> {
        if is_blank(l) {
            self.finish()?;
            if self.index.take().is_some() {
                // An index with nothing after it.
                self.track.skipped += 1;
            }
            self.junk = false;
            return Ok(());
        }
        if self.junk {
            return Ok(());
        }
        if let Some((start, end)) = timing(l) {
            // A timing line inside a cue's text is the next cue (a blank line
            // was missing); the line before it, a number, was its index.
            let mut id = self.index.take().filter(|i| is_index(i));
            if let Some(p) = self.cur.as_mut() {
                if let Some((head, last)) = p.text.rsplit_once('\n')
                    && is_index(last)
                {
                    id = Some(last.trim_matches([' ', '\t']).into());
                    p.text.truncate(head.len());
                }
                self.finish()?;
            }
            if l.len() > self.lim.max_timing {
                self.track.skipped += 1;
                self.junk = true;
                return Ok(());
            }
            self.cur = Some(Pending {
                id,
                start,
                end,
                text: String::new(),
                over: false,
            });
            return Ok(());
        }
        match self.cur.as_mut() {
            Some(p) => {
                if !p.over {
                    if p.text.len() + l.len() + 1 > self.lim.max_cue {
                        p.over = true;
                        p.text = String::new();
                    } else {
                        if !p.text.is_empty() {
                            p.text.push('\n');
                        }
                        // As the WebVTT reader does: NUL is U+FFFD.
                        p.text
                            .extend(l.chars().map(|c| if c == '\0' { '\u{fffd}' } else { c }));
                    }
                }
            }
            None => {
                if self.index.is_none() {
                    // The first line of a block that is not timing is its
                    // index, whatever it says; a wrong one is not kept.
                    self.index = Some(l.trim_matches([' ', '\t']).into());
                } else {
                    // A second line and still no timing: not a cue.
                    self.index = None;
                    self.track.skipped += 1;
                    self.junk = true;
                }
            }
        }
        Ok(())
    }

    /// Ends the cue being read, if there is one.
    fn finish(&mut self) -> Result<(), Error> {
        let Some(p) = self.cur.take() else {
            return Ok(());
        };
        if p.over {
            self.track.skipped += 1;
            return Ok(());
        }
        let text = markup(&p.text, self.lim, &mut self.nodes)?;
        if text.iter().all(|n| n.text().trim().is_empty()) {
            self.track.skipped += 1;
            return Ok(());
        }
        if self.track.cues.len() >= self.lim.max_cues {
            return Err(Error::TooBig("cues"));
        }
        self.track.cues.push(Cue {
            id: p.id,
            start: p.start,
            end: p.end,
            settings: Settings::default(),
            text,
        });
        Ok(())
    }
}

fn spend(nodes: &mut usize, lim: &Limits) -> Result<(), Error> {
    *nodes += 1;
    if *nodes > lim.max_nodes {
        Err(Error::TooBig("nodes"))
    } else {
        Ok(())
    }
}

fn kind_of(name: &str) -> Option<Kind> {
    match name.to_ascii_lowercase().as_str() {
        "b" => Some(Kind::Bold),
        "i" => Some(Kind::Italic),
        "u" => Some(Kind::Underline),
        _ => None,
    }
}

/// The cue text as nodes: `b`, `i` and `u` as elements, other tags dropped.
fn markup(text: &str, lim: &Limits, nodes: &mut usize) -> Result<Vec<Node>, Error> {
    let depth = lim.max_depth.min(MAX_DEPTH);
    let mut root: Vec<Node> = Vec::new();
    let mut open: Vec<(Kind, Vec<Node>)> = Vec::new();
    let mut rest = text.trim_end_matches([' ', '\t', '\n']);
    let mut run = String::new();
    macro_rules! flush {
        () => {
            if !run.is_empty() {
                spend(nodes, lim)?;
                let n = Node::Text(core::mem::take(&mut run));
                match open.last_mut() {
                    Some((_, c)) => c.push(n),
                    None => root.push(n),
                }
            }
        };
    }
    while !rest.is_empty() {
        let Some(i) = rest.find('<') else {
            run.push_str(rest);
            break;
        };
        run.push_str(&rest[..i]);
        rest = &rest[i..];
        // A tag: `<` then a letter or `/`, up to the first `>`, with no
        // other `<` and no line end before it (so an unmatched `<word` does
        // not swallow text up to a later `>`). One scan to the first of `<`,
        // `>` or a line feed, so each `<` costs only the span to the next
        // `<` and a cue is read in linear time.
        let tag = rest[1..]
            .starts_with(|c: char| c.is_ascii_alphabetic() || c == '/')
            .then(|| rest[1..].find(['<', '>', '\n']).map(|k| k + 1))
            .flatten()
            .filter(|&j| rest.as_bytes()[j] == b'>');
        let Some(j) = tag else {
            run.push('<');
            rest = &rest[1..];
            continue;
        };
        let inner = rest[1..j].trim_matches([' ', '\t']);
        rest = &rest[j + 1..];
        let (closing, name) = match inner.strip_prefix('/') {
            Some(n) => (true, n.trim_matches([' ', '\t'])),
            None => (false, inner),
        };
        // The name is up to white space or `/`: `<b class=x>`, `<br/>`.
        let name = name.split([' ', '\t', '/']).next().unwrap_or("");
        if !closing && name.eq_ignore_ascii_case("br") {
            run.push('\n');
            continue;
        }
        let Some(kind) = kind_of(name) else { continue };
        flush!();
        if closing {
            // Close back to the innermost of its kind; none open: dropped.
            if let Some(at) = open.iter().rposition(|(k, _)| *k == kind) {
                while open.len() > at {
                    let (k, children) = open.pop().unwrap_or((kind, Vec::new()));
                    let el = Node::Element {
                        kind: k,
                        classes: Vec::new(),
                        annotation: None,
                        children,
                    };
                    match open.last_mut() {
                        Some((_, c)) => c.push(el),
                        None => root.push(el),
                    }
                }
            }
        } else if open.len() < depth {
            spend(nodes, lim)?;
            open.push((kind, Vec::new()));
        }
    }
    flush!();
    while let Some((k, children)) = open.pop() {
        let el = Node::Element {
            kind: k,
            classes: Vec::new(),
            annotation: None,
            children,
        };
        match open.last_mut() {
            Some((_, c)) => c.push(el),
            None => root.push(el),
        }
    }
    Ok(root)
}
