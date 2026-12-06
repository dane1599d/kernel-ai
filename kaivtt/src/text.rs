//! Cue text: the spec's tokenizer and tree builder in one pass. Text and
//! character references, start tags `c i b u ruby rt v lang`, end tags, and
//! timestamps; any other tag is dropped, an end tag that is not for the open
//! element is dropped, and what is still open at the end is closed. The tree
//! is built on an explicit stack, so depth costs no recursion.

use crate::Error;
use crate::time::timestamp;
use alloc::string::String;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `<c.name>`.
    Class,
    Italic,
    Bold,
    Underline,
    Ruby,
    /// `<rt>`, only inside `<ruby>`.
    RubyText,
    /// `<v Name>`: the speaker is the annotation.
    Voice,
    /// `<lang en>`: the language tag is the annotation.
    Lang,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Text(String),
    /// `<00:01:02.345>`: karaoke timing, in milliseconds.
    Timestamp(u64),
    Element {
        kind: Kind,
        classes: Vec<String>,
        annotation: Option<String>,
        children: Vec<Node>,
    },
}

impl Node {
    /// The text under this node, tags dropped.
    pub fn text(&self) -> String {
        let mut out = String::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut String) {
        match self {
            Node::Text(t) => out.push_str(t),
            Node::Timestamp(_) => {}
            Node::Element { children, .. } => children.iter().for_each(|c| c.collect(out)),
        }
    }
}

struct Frame {
    kind: Option<Kind>,
    classes: Vec<String>,
    annotation: Option<String>,
    children: Vec<Node>,
}

impl Frame {
    fn new(kind: Option<Kind>) -> Frame {
        Frame {
            kind,
            classes: Vec::new(),
            annotation: None,
            children: Vec::new(),
        }
    }
}

struct Builder {
    stack: Vec<Frame>,
    max_depth: usize,
}

impl Builder {
    fn top(&mut self) -> &mut Frame {
        let last = self.stack.len() - 1;
        &mut self.stack[last]
    }

    fn text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        match self.top().children.last_mut() {
            Some(Node::Text(t)) => t.push_str(s),
            _ => self.top().children.push(Node::Text(String::from(s))),
        }
    }

    fn pop(&mut self) {
        if self.stack.len() > 1 {
            let f = self.stack.pop().unwrap_or_else(|| Frame::new(None));
            if let Some(kind) = f.kind {
                let node = Node::Element {
                    kind,
                    classes: f.classes,
                    annotation: f.annotation,
                    children: f.children,
                };
                self.top().children.push(node);
            }
        }
    }

    fn tag(&mut self, body: &str) -> Result<(), Error> {
        if let Some(end) = body.strip_prefix('/') {
            self.end(name_of(end).0);
            return Ok(());
        }
        if body.starts_with(|c: char| c.is_ascii_digit()) {
            match timestamp(body) {
                Some((ms, n)) if n == body.len() => self.top().children.push(Node::Timestamp(ms)),
                _ => {}
            }
            return Ok(());
        }
        let (name, mut rest) = name_of(body);
        let kind = match name {
            "c" => Kind::Class,
            "i" => Kind::Italic,
            "b" => Kind::Bold,
            "u" => Kind::Underline,
            "ruby" => Kind::Ruby,
            "rt" if self.top().kind == Some(Kind::Ruby) => Kind::RubyText,
            "v" => Kind::Voice,
            "lang" => Kind::Lang,
            _ => return Ok(()),
        };
        if self.stack.len() > self.max_depth {
            return Err(Error::TooDeep);
        }
        let mut frame = Frame::new(Some(kind));
        while let Some(r) = rest.strip_prefix('.') {
            let n = r
                .find(|c: char| c.is_ascii_whitespace() || c == '.')
                .unwrap_or(r.len());
            if n > 0 {
                frame.classes.push(String::from(&r[..n]));
            }
            rest = &r[n..];
        }
        if matches!(kind, Kind::Voice | Kind::Lang) {
            frame.annotation = collapse(rest);
        }
        self.stack.push(frame);
        Ok(())
    }

    fn end(&mut self, name: &str) {
        let top = self.top().kind;
        let matches = |k: Kind| top == Some(k);
        match name {
            "c" if matches(Kind::Class) => self.pop(),
            "i" if matches(Kind::Italic) => self.pop(),
            "b" if matches(Kind::Bold) => self.pop(),
            "u" if matches(Kind::Underline) => self.pop(),
            "v" if matches(Kind::Voice) => self.pop(),
            "lang" if matches(Kind::Lang) => self.pop(),
            "rt" if matches(Kind::RubyText) => self.pop(),
            "ruby" if matches(Kind::Ruby) => self.pop(),
            "ruby" if matches(Kind::RubyText) => {
                self.pop();
                self.pop();
            }
            _ => {}
        }
    }
}

/// The tag name, up to white space or a dot, and what follows it.
fn name_of(s: &str) -> (&str, &str) {
    let n = s
        .find(|c: char| c.is_ascii_whitespace() || c == '.')
        .unwrap_or(s.len());
    (&s[..n], &s[n..])
}

/// White space collapsed to single spaces and trimmed; `None` if nothing is left.
fn collapse(s: &str) -> Option<String> {
    let mut out = String::new();
    for word in s
        .split(|c: char| c.is_ascii_whitespace())
        .filter(|w| !w.is_empty())
    {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    (!out.is_empty()).then_some(out)
}

/// The character a reference at the start of `s` (after the `&`) stands for,
/// and the bytes it took, with the `;`. The six named ones, and `#N`, `#xH`.
fn reference(s: &str) -> Option<(char, usize)> {
    let window = &s.as_bytes()[..s.len().min(12)];
    let semi = window.iter().position(|b| *b == b';')?;
    let name = &s[..semi];
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "lrm" => '\u{200e}',
        "rlm" => '\u{200f}',
        "nbsp" => '\u{a0}',
        _ => {
            let num = name.strip_prefix('#')?;
            let (digits, radix) = match num.strip_prefix(['x', 'X']) {
                Some(h) => (h, 16),
                None => (num, 10),
            };
            if digits.is_empty() || digits.len() > 8 {
                return None;
            }
            let value = u32::from_str_radix(digits, radix).ok()?;
            // Zero, surrogates and past U+10FFFF are U+FFFD, as in HTML.
            char::from_u32(value)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}')
        }
    };
    Some((c, semi + 1))
}

/// Cue text to a tree, `max_depth` elements deep at most.
pub(crate) fn parse(text: &str, max_depth: usize) -> Result<Vec<Node>, Error> {
    let mut b = Builder {
        stack: alloc::vec![Frame::new(None)],
        max_depth,
    };
    let bytes = text.as_bytes();
    let (mut at, mut run) = (0, 0);
    while at < bytes.len() {
        match bytes[at] {
            b'<' => {
                b.text(&text[run..at]);
                let rest = &text[at + 1..];
                let end = rest.find('>').unwrap_or(rest.len());
                b.tag(&rest[..end])?;
                at += 1 + end + usize::from(end < rest.len());
                run = at;
            }
            b'&' => match reference(&text[at + 1..]) {
                Some((c, n)) => {
                    b.text(&text[run..at]);
                    let mut buf = [0u8; 4];
                    b.text(c.encode_utf8(&mut buf));
                    at += 1 + n;
                    run = at;
                }
                None => at += 1,
            },
            _ => at += 1,
        }
    }
    b.text(&text[run..]);
    while b.stack.len() > 1 {
        b.pop();
    }
    Ok(b.stack.pop().map(|f| f.children).unwrap_or_default())
}
