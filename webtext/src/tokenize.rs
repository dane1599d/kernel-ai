//! An HTML tokenizer for the WHATWG states that decide what is text: data,
//! tags and their attributes, comments and bogus comments, RCDATA (`title`,
//! `textarea`), RAWTEXT (`style`, `xmp`, `iframe`, `noembed`, `noframes`,
//! `noscript`), script data with its escaped and double-escaped states,
//! PLAINTEXT, CDATA inside `svg` and `math`, and character references
//! ([`crate::entity`]).
//!
//! It reads where a browser reads: an end tag inside a script that a browser
//! keeps as script is script here too, so text after it cannot pass for page
//! text. A tag cut off by the end of the input is dropped, as a browser drops
//! it. Every state moves forward through the input, so the work is linear.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::entity::{self, Decoded};
use crate::names;

/// A tag or attribute name: a known one borrowed, so most take no
/// allocation.
pub type Name = Cow<'static, str>;

/// A tag name longer than this names no element read here: it is kept as
/// the empty name, which matches no end tag.
pub const MAX_NAME: usize = 128;
/// An attribute whose name is longer than this is dropped.
pub const MAX_ATTR_NAME: usize = 64;
/// An attribute value is kept to this many bytes; the rest is read past and
/// the value marked `cut`.
pub const MAX_VALUE: usize = 2048;
/// A tag keeps this many attributes; any after are read past and the tag is
/// marked `attrs_cut`.
pub const MAX_ATTRS: usize = 64;
/// Text is handed on in pieces of at most this many bytes, so one long run
/// is never held whole.
pub const TEXT_CHUNK: usize = 1 << 16;

/// One attribute, its name ASCII-lowercased and its value decoded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attr {
    pub name: Name,
    pub value: String,
    /// The value was longer than [`MAX_VALUE`] and is only its start.
    pub cut: bool,
}

/// A start tag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tag {
    /// ASCII-lowercased; empty for a name past [`MAX_NAME`].
    pub name: Name,
    /// The first of each name, as a browser keeps it.
    pub attrs: Vec<Attr>,
    /// Some attributes were not kept: past [`MAX_ATTRS`], or with a name past
    /// [`MAX_ATTR_NAME`].
    pub attrs_cut: bool,
    pub self_closing: bool,
}

impl Tag {
    /// The value of attribute `name`, if the tag has it.
    pub fn attr(&self, name: &str) -> Option<&Attr> {
        self.attrs.iter().find(|a| a.name == name)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Token {
    Start(Tag),
    /// An end tag's name, ASCII-lowercased; empty past [`MAX_NAME`].
    End(Name),
    /// Decoded text, not yet filtered.
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Data,
    /// Text with references, up to `</name`.
    RcData(&'static str),
    /// Text without references, up to `</name`.
    RawText(&'static str),
    Script(Script),
    PlainText,
}

/// The script data states, with how many `-` were just read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Script {
    Data,
    Escaped(u8),
    DoubleEscaped(u8),
}

pub struct Tokenizer<'a> {
    src: &'a [u8],
    pos: usize,
    mode: Mode,
    /// Set by the reader while the tree builder would read the next tag as
    /// foreign content (inside `svg` or `math`, not at an integration
    /// point): there no tag switches the tokenizer out of data.
    pub foreign: bool,
    /// Set by the reader while the current element is an `svg` or `math`
    /// one, integration points too: there `<![CDATA[` starts text.
    pub cdata: bool,
    /// The mode the doctype before any tag or text sets, if there was one.
    pub doctype: Option<crate::doctype::Mode>,
    /// A tag or text other than whitespace has been returned: a doctype
    /// after it is ignored, as a browser ignores it.
    content: bool,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b'\t' | b'\n' | b'\x0C' | b'\r' | b' ')
}

/// Appends `s` to `out` while `out` stays within `cap` bytes, cutting at a
/// character boundary; whether anything was left out.
fn push_capped(out: &mut String, s: &str, cap: usize) -> bool {
    let room = cap.saturating_sub(out.len());
    if s.len() <= room {
        out.push_str(s);
        return false;
    }
    let mut end = room;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    out.push_str(&s[..end]);
    true
}

/// `s` as text; it was split at ASCII bytes only, so it is whole UTF-8.
fn text(s: &[u8]) -> &str {
    core::str::from_utf8(s).unwrap_or("\u{FFFD}")
}

impl<'a> Tokenizer<'a> {
    pub fn new(src: &'a str) -> Self {
        Tokenizer {
            src: src.as_bytes(),
            pos: 0,
            mode: Mode::Data,
            foreign: false,
            cdata: false,
            doctype: None,
            content: false,
        }
    }

    fn at(&self, i: usize) -> Option<u8> {
        self.src.get(i).copied()
    }

    /// Whether `</name` followed by whitespace, `/` or `>` starts at `i`
    /// (the name ASCII case-insensitive).
    fn end_tag_at(&self, i: usize, name: &str) -> bool {
        let n = name.len();
        self.at(i) == Some(b'<')
            && self.at(i + 1) == Some(b'/')
            && self
                .src
                .get(i + 2..i + 2 + n)
                .is_some_and(|s| s.eq_ignore_ascii_case(name.as_bytes()))
            && self
                .at(i + 2 + n)
                .is_some_and(|b| is_ws(b) || b == b'/' || b == b'>')
    }

    /// Whether `<script` followed by whitespace, `/` or `>` starts at `i`.
    fn script_start_at(&self, i: usize) -> bool {
        self.at(i) == Some(b'<')
            && self
                .src
                .get(i + 1..i + 7)
                .is_some_and(|s| s.eq_ignore_ascii_case(b"script"))
            && self
                .at(i + 7)
                .is_some_and(|b| is_ws(b) || b == b'/' || b == b'>')
    }

    /// Reads text in RCDATA, RAWTEXT, script data or PLAINTEXT up to the end
    /// tag that ends it (left unread), the chunk limit or the end.
    fn raw(&mut self, out: &mut String) {
        let mut from = self.pos;
        let mut i = self.pos;
        let flush =
            |out: &mut String, from: usize, i: usize, src: &[u8]| out.push_str(text(&src[from..i]));
        while i < self.src.len() && out.len() + (i - from) < TEXT_CHUNK {
            let b = self.src[i];
            match self.mode {
                Mode::PlainText => i = self.src.len().min(from + TEXT_CHUNK - out.len()),
                Mode::RcData(name) | Mode::RawText(name)
                    if b == b'<' && self.end_tag_at(i, name) =>
                {
                    flush(out, from, i, self.src);
                    self.pos = i;
                    self.mode = Mode::Data;
                    return;
                }
                Mode::RcData(_) if b == b'&' => {
                    flush(out, from, i, self.src);
                    match entity::decode(&self.src[i + 1..], false) {
                        Decoded::Char(c, used) => {
                            out.push(c);
                            i += used;
                        }
                        Decoded::Unknown | Decoded::Literal => {
                            out.push('&');
                            i += 1;
                        }
                    }
                    from = i;
                    continue;
                }
                Mode::Script(state) => {
                    if let Some(next) = self.script_step(state, i) {
                        self.mode = Mode::Script(next);
                    } else {
                        flush(out, from, i, self.src);
                        self.pos = i;
                        self.mode = Mode::Data;
                        return;
                    }
                    i += 1;
                    continue;
                }
                _ => {}
            }
            if !matches!(self.mode, Mode::PlainText) {
                i += 1;
            }
        }
        // Never stop inside a character: back up to its first byte.
        while i < self.src.len() && i > from && (self.src[i] & 0xC0) == 0x80 {
            i -= 1;
        }
        flush(out, from, i, self.src);
        self.pos = i;
    }

    /// The script data state after the byte at `i`, or `None` where `</script`
    /// ends the script there.
    fn script_step(&self, state: Script, i: usize) -> Option<Script> {
        let b = self.src[i];
        Some(match state {
            Script::Data if b == b'<' && self.end_tag_at(i, "script") => return None,
            Script::Data if self.src[i..].starts_with(b"<!--") => Script::Escaped(0),
            Script::Data => Script::Data,
            // `<!--` was read as `<`, then its `!--` one byte each.
            Script::Escaped(0) if b == b'!' => Script::Escaped(0),
            Script::Escaped(d) if b == b'-' => Script::Escaped(d.saturating_add(1)),
            Script::Escaped(d) if b == b'>' && d >= 2 => Script::Data,
            Script::Escaped(_) if b == b'<' && self.end_tag_at(i, "script") => return None,
            Script::Escaped(_) if self.script_start_at(i) => Script::DoubleEscaped(0),
            Script::Escaped(_) => Script::Escaped(0),
            Script::DoubleEscaped(d) if b == b'-' => Script::DoubleEscaped(d.saturating_add(1)),
            Script::DoubleEscaped(d) if b == b'>' && d >= 2 => Script::Data,
            Script::DoubleEscaped(_) if b == b'<' && self.end_tag_at(i, "script") => {
                Script::Escaped(0)
            }
            Script::DoubleEscaped(_) => Script::DoubleEscaped(0),
        })
    }

    /// The index just past the next `>` from `i`, or the end.
    fn past_gt(&self, i: usize) -> usize {
        self.src[i..]
            .iter()
            .position(|&b| b == b'>')
            .map_or(self.src.len(), |p| i + p + 1)
    }

    /// The index just past a comment whose `<!--` starts at `i`: at `-->` or
    /// `--!>`, or at once for `<!-->` and `<!--->`, or the end.
    fn past_comment(&self, i: usize) -> usize {
        let body = i + 4;
        let rest = &self.src[body..];
        if rest.starts_with(b">") {
            return body + 1;
        }
        if rest.starts_with(b"->") {
            return body + 2;
        }
        let mut j = 0;
        while j + 3 <= rest.len() {
            if rest[j..].starts_with(b"-->") {
                return body + j + 3;
            }
            if rest[j..].starts_with(b"--!>") {
                return body + j + 4;
            }
            j += 1;
        }
        self.src.len()
    }

    /// Reads a tag from `i` (at its name, past `<` or `</`) to just past its
    /// `>`; `None` when the input ends inside it, which drops it.
    fn tag(&self, mut i: usize) -> Option<(Tag, usize)> {
        let start = i;
        while self
            .at(i)
            .is_some_and(|b| !is_ws(b) && b != b'/' && b != b'>')
        {
            i += 1;
        }
        let raw = &self.src[start..i];
        let name = if raw.len() > MAX_NAME {
            Cow::Borrowed("")
        } else {
            intern(raw, names::known)
        };
        let mut tag = Tag {
            name,
            attrs: Vec::new(),
            attrs_cut: false,
            self_closing: false,
        };
        loop {
            while self.at(i).is_some_and(is_ws) {
                i += 1;
            }
            match self.at(i)? {
                b'>' => return Some((tag, i + 1)),
                b'/' => {
                    if self.at(i + 1) == Some(b'>') {
                        tag.self_closing = true;
                        return Some((tag, i + 2));
                    }
                    i += 1;
                    continue;
                }
                _ => {}
            }
            // An attribute name: a leading `=` is part of it.
            let name_start = i;
            i += 1;
            while self
                .at(i)
                .is_some_and(|b| !is_ws(b) && b != b'/' && b != b'>' && b != b'=')
            {
                i += 1;
            }
            let raw_name = &self.src[name_start..i];
            while self.at(i).is_some_and(is_ws) {
                i += 1;
            }
            // Whether it is kept is known before its value is read, so one
            // past the caps costs no allocation. A repeated name is ignored,
            // as a browser ignores it.
            let fits = raw_name.len() <= MAX_ATTR_NAME;
            let dup = fits
                && tag
                    .attrs
                    .iter()
                    .any(|a| a.name.as_bytes().eq_ignore_ascii_case(raw_name));
            let keep = fits && !dup && tag.attrs.len() < MAX_ATTRS;
            let mut value = String::new();
            let mut cut = false;
            if self.at(i) == Some(b'=') {
                i += 1;
                while self.at(i).is_some_and(is_ws) {
                    i += 1;
                }
                (i, cut) = self.value(i, keep.then_some(&mut value))?;
            }
            if keep {
                tag.attrs.push(Attr {
                    name: intern(raw_name, names::known_attr),
                    value,
                    cut,
                });
            } else if !dup {
                tag.attrs_cut = true;
            }
        }
    }

    /// Reads an attribute value from `i` into `out` (or past it, without
    /// `out`), quoted or not, with references decoded; the index after it and
    /// whether it was cut. `None` when the input ends inside a quoted value.
    fn value(&self, mut i: usize, out: Option<&mut String>) -> Option<(usize, bool)> {
        let mut sink = String::new();
        let (out, cap) = match out {
            Some(out) => (out, MAX_VALUE),
            None => (&mut sink, 0),
        };
        let quote = match self.at(i) {
            Some(q @ (b'"' | b'\'')) => {
                i += 1;
                Some(q)
            }
            Some(b'>') | None => return Some((i, false)),
            Some(_) => None,
        };
        let ends = |b: u8| match quote {
            Some(q) => b == q,
            None => is_ws(b) || b == b'>',
        };
        let mut cut = false;
        let mut from = i;
        loop {
            let Some(b) = self.at(i) else {
                if quote.is_some() {
                    return None;
                }
                cut |= push_capped(out, text(&self.src[from..i]), cap);
                return Some((i, cut));
            };
            if ends(b) {
                cut |= push_capped(out, text(&self.src[from..i]), cap);
                return Some((if quote.is_some() { i + 1 } else { i }, cut));
            }
            if b == b'&' {
                cut |= push_capped(out, text(&self.src[from..i]), cap);
                let mut buf = [0u8; 4];
                let (piece, used): (&str, usize) = match entity::decode(&self.src[i + 1..], true) {
                    Decoded::Char(c, used) => (c.encode_utf8(&mut buf), used),
                    // A name this does not know may be one a browser decodes:
                    // the value cannot be read as a browser reads it.
                    Decoded::Unknown => {
                        cut = true;
                        ("&", 1)
                    }
                    Decoded::Literal => ("&", 1),
                };
                cut |= push_capped(out, piece, cap);
                i += used;
                from = i;
                continue;
            }
            i += 1;
        }
    }

    /// The mode a start tag switches to, as a browser's tree builder sets it.
    fn mode_after(&self, tag: &Tag) -> Mode {
        if self.foreign {
            return Mode::Data;
        }
        match &*tag.name {
            "title" => Mode::RcData("title"),
            "textarea" => Mode::RcData("textarea"),
            "style" => Mode::RawText("style"),
            "xmp" => Mode::RawText("xmp"),
            "iframe" => Mode::RawText("iframe"),
            "noembed" => Mode::RawText("noembed"),
            "noframes" => Mode::RawText("noframes"),
            "noscript" => Mode::RawText("noscript"),
            "script" => Mode::Script(Script::Data),
            "plaintext" => Mode::PlainText,
            _ => Mode::Data,
        }
    }
}

/// A name: the known one it spells, ASCII case aside, borrowed; any other
/// lowercased into its own string.
fn intern(raw: &[u8], known: fn(&[u8]) -> Option<&'static str>) -> Name {
    match known(raw) {
        Some(name) => Cow::Borrowed(name),
        None => Cow::Owned(lower(raw)),
    }
}

/// ASCII-lowercased, with NUL read as U+FFFD.
fn lower(raw: &[u8]) -> String {
    let mut out = String::with_capacity(raw.len());
    for piece in text(raw).chars() {
        out.push(match piece {
            '\0' => '\u{FFFD}',
            c => c.to_ascii_lowercase(),
        });
    }
    out
}

impl Iterator for Tokenizer<'_> {
    type Item = Token;

    fn next(&mut self) -> Option<Token> {
        let token = self.token();
        self.content |= match &token {
            Some(Token::Text(t)) => !t.bytes().all(is_ws),
            Some(_) => true,
            None => false,
        };
        token
    }
}

impl Tokenizer<'_> {
    fn token(&mut self) -> Option<Token> {
        let mut out = String::new();
        if !matches!(self.mode, Mode::Data) {
            self.raw(&mut out);
            return if out.is_empty() && self.pos >= self.src.len() {
                None
            } else if out.is_empty() {
                self.token()
            } else {
                Some(Token::Text(out))
            };
        }
        let mut from = self.pos;
        let mut i = self.pos;
        let done = |out: String| (!out.is_empty()).then_some(Token::Text(out));
        loop {
            if out.len() + (i - from) >= TEXT_CHUNK {
                while i < self.src.len() && i > from && (self.src[i] & 0xC0) == 0x80 {
                    i -= 1;
                }
                out.push_str(text(&self.src[from..i]));
                self.pos = i;
                return Some(Token::Text(out));
            }
            let Some(b) = self.at(i) else {
                out.push_str(text(&self.src[from..i]));
                self.pos = i;
                return done(out);
            };
            match b {
                b'&' => {
                    out.push_str(text(&self.src[from..i]));
                    match entity::decode(&self.src[i + 1..], false) {
                        Decoded::Char(c, used) => {
                            out.push(c);
                            i += used;
                        }
                        Decoded::Unknown | Decoded::Literal => {
                            out.push('&');
                            i += 1;
                        }
                    }
                    from = i;
                }
                b'<' => {
                    let next = self.at(i + 1);
                    let skip_to = match next {
                        Some(n) if n.is_ascii_alphabetic() => {
                            if !out.is_empty() || i > from {
                                out.push_str(text(&self.src[from..i]));
                                self.pos = i;
                                return done(out);
                            }
                            let Some((tag, after)) = self.tag(i + 1) else {
                                self.pos = self.src.len();
                                return None;
                            };
                            self.pos = after;
                            self.mode = self.mode_after(&tag);
                            return Some(Token::Start(tag));
                        }
                        Some(b'/') => match self.at(i + 2) {
                            Some(n) if n.is_ascii_alphabetic() => {
                                if !out.is_empty() || i > from {
                                    out.push_str(text(&self.src[from..i]));
                                    self.pos = i;
                                    return done(out);
                                }
                                let Some((tag, after)) = self.tag(i + 2) else {
                                    self.pos = self.src.len();
                                    return None;
                                };
                                self.pos = after;
                                return Some(Token::End(tag.name));
                            }
                            Some(b'>') => Some(i + 3),
                            Some(_) => Some(self.past_gt(i + 2)),
                            None => None,
                        },
                        Some(b'!') if self.src[i..].starts_with(b"<!--") => {
                            Some(self.past_comment(i))
                        }
                        Some(b'!') if self.cdata && self.src[i..].starts_with(b"<![CDATA[") => {
                            out.push_str(text(&self.src[from..i]));
                            let body = i + 9;
                            let end = self.src[body..].windows(3).position(|w| w == b"]]>");
                            let stop = end.map_or(self.src.len(), |e| body + e);
                            push_capped(&mut out, text(&self.src[body..stop]), TEXT_CHUNK);
                            from = end.map_or(stop, |_| stop + 3);
                            i = from;
                            continue;
                        }
                        Some(b'!' | b'?') => {
                            let end = self.past_gt(i + 2);
                            let doctype = self
                                .src
                                .get(i + 2..i + 9)
                                .is_some_and(|d| d.eq_ignore_ascii_case(b"doctype"));
                            if doctype && !self.content && self.doctype.is_none() {
                                // Text before it ends the doctype's turn: once
                                // found, it is not looked for again.
                                let mut before =
                                    out.bytes().chain(self.src[from..i].iter().copied());
                                if before.all(is_ws) {
                                    self.doctype =
                                        Some(crate::doctype::mode(&self.src[i + 9..end]));
                                } else {
                                    self.content = true;
                                }
                            }
                            Some(end)
                        }
                        _ => None,
                    };
                    match skip_to {
                        // A comment or bogus comment: read past, text joined across it.
                        Some(to) => {
                            out.push_str(text(&self.src[from..i]));
                            i = to;
                            from = i;
                        }
                        // A `<` that starts nothing is text.
                        None => i += 1,
                    }
                }
                _ => i += 1,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// rc264 MEDIUM 6: text before a doctype ends the search for one, so
    /// later doctypes are not scanned against it again.
    #[test]
    fn text_before_a_doctype_ends_its_turn() {
        let mut t = Tokenizer::new("  x<!doctype html><!doctype html>");
        while t.next().is_some() {}
        assert_eq!(t.doctype, None);
        assert!(t.content);
        let mut t = Tokenizer::new(" <!-- c --> <!DOCTYPE html><p>");
        t.next();
        assert_eq!(t.doctype, Some(crate::doctype::Mode::NoQuirks));
    }

    fn tokens(s: &str) -> Vec<Token> {
        Tokenizer::new(s).collect()
    }

    fn t(s: &str) -> Token {
        Token::Text(String::from(s))
    }

    fn end(s: &str) -> Token {
        Token::End(Cow::Owned(String::from(s)))
    }

    fn names(s: &str) -> Vec<String> {
        tokens(s)
            .into_iter()
            .map(|t| match t {
                Token::Start(tag) => alloc::format!("<{}>", tag.name),
                Token::End(name) => alloc::format!("</{name}>"),
                Token::Text(text) => text,
            })
            .collect()
    }

    #[test]
    fn tags_text_and_comments_split_as_a_browser_splits_them() {
        assert_eq!(names("a<B>b</b >c"), ["a", "<b>", "b", "</b>", "c"]);
        assert_eq!(names("a<!-- <b> -->b"), ["ab"]);
        assert_eq!(names("a<!-->b"), ["ab"]);
        assert_eq!(names("a<!--->b"), ["ab"]);
        assert_eq!(names("a<!-- x --!>b"), ["ab"]);
        assert_eq!(names("a<!DOCTYPE html>b<?xml x?>c</>d"), ["abcd"]);
        assert_eq!(names("a</3x>b"), ["ab"]);
        assert_eq!(names("a < b <3"), ["a < b <3"]);
        // A tag the input ends inside is dropped, with all after it.
        assert_eq!(names("a<b class='x"), ["a"]);
        assert_eq!(names("a<!-- open"), ["a"]);
    }

    #[test]
    fn attributes_keep_the_first_of_each_name_decoded() {
        let toks = tokens(r#"<A HREF="/x?a=1&amp;b=2&copy=3" href=no Hidden data-x=&lt;y>"#);
        let Token::Start(tag) = &toks[0] else {
            panic!("{toks:?}")
        };
        assert_eq!(tag.name, "a");
        assert_eq!(tag.attr("href").unwrap().value, "/x?a=1&b=2&copy=3");
        assert_eq!(tag.attr("hidden").unwrap().value, "");
        assert_eq!(tag.attr("data-x").unwrap().value, "<y");
        assert_eq!(tag.attrs.len(), 3);
        let Token::Start(tag) = &tokens("<br/>")[0] else {
            panic!()
        };
        assert!(tag.self_closing);
        let Token::Start(tag) = &tokens("<p a=b/>")[0] else {
            panic!()
        };
        assert_eq!(tag.attr("a").unwrap().value, "b/");
    }

    #[test]
    fn raw_text_ends_only_at_its_own_end_tag() {
        assert_eq!(
            names("<style>p{}</p></STYLE>x"),
            ["<style>", "p{}</p>", "</style>", "x"]
        );
        assert_eq!(
            names("<title>a &amp; <b></title>"),
            ["<title>", "a & <b>", "</title>"]
        );
        assert_eq!(
            names("<noscript><p>x</noscriptx></noscript>y"),
            ["<noscript>", "<p>x</noscriptx>", "</noscript>", "y"]
        );
        assert_eq!(
            names("<plaintext></plaintext><b>"),
            ["<plaintext>", "</plaintext><b>"]
        );
    }

    /// Inside `<!--` a `<script>` opens a double-escaped run in which
    /// `</script>` does not end the script; a browser reads it so.
    #[test]
    fn script_data_reads_its_escapes() {
        let s = "<script><!--<script></script>still script</script>after";
        assert_eq!(
            names(s),
            [
                "<script>",
                "<!--<script></script>still script",
                "</script>",
                "after"
            ]
        );
        let s = "<script><!--</script>out";
        assert_eq!(names(s), ["<script>", "<!--", "</script>", "out"]);
        let s = "<script><!--<script>--></script>out";
        assert_eq!(
            names(s),
            ["<script>", "<!--<script>-->", "</script>", "out"]
        );
        let s = "<script><!--><script></script>out";
        assert_eq!(names(s), ["<script>", "<!--><script>", "</script>", "out"]);
        assert_eq!(names("<script>a</scriptx>b"), ["<script>", "a</scriptx>b"]);
    }

    #[test]
    fn cdata_is_text_only_in_foreign_content() {
        assert_eq!(names("a<![CDATA[x>y]]>b"), ["ay]]>b"]);
        let mut tok = Tokenizer::new("<![CDATA[x>y]]>b");
        tok.cdata = true;
        assert_eq!(tok.collect::<Vec<_>>(), vec![t("x>yb")]);
    }

    #[test]
    fn long_names_and_values_are_bounded() {
        let long = "x".repeat(MAX_NAME + 1);
        let toks = tokens(&alloc::format!("<{long}>a</{long}>"));
        assert_eq!(
            toks[0],
            Token::Start(Tag {
                name: Cow::Borrowed(""),
                attrs: vec![],
                attrs_cut: false,
                self_closing: false
            })
        );
        assert_eq!(toks[2], end(""));
        let value = "é".repeat(MAX_VALUE);
        let Token::Start(tag) = &tokens(&alloc::format!("<a title='{value}' href=x>"))[0] else {
            panic!()
        };
        let title = tag.attr("title").unwrap();
        assert!(title.cut && title.value.len() <= MAX_VALUE);
        assert_eq!(tag.attr("href").unwrap().value, "x");
    }
}
