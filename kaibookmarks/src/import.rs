//! The Netscape bookmark file, read by a tolerant tokenizer: tags anywhere,
//! any case, quoted or bare attributes, missing end tags and a missing
//! DOCTYPE are all taken. Only DL, DT, H3, A and H1 mean anything.

use crate::text::{self, Refused, Title, Url};
use crate::{Error, Folder, Item, Limits, Link, Report};
use alloc::vec::Vec;

/// A tag, as slices of the input.
struct Tag<'a> {
    name: &'a [u8],
    end: bool,
    attrs: &'a [u8],
    /// Whether its `>` came. A tag cut off by the end of the file (often
    /// inside a quote) means nothing.
    closed: bool,
}

/// What [`next`] found from a position.
enum Token<'a> {
    Text(&'a [u8]),
    Tag(Tag<'a>),
}

/// The token at `pos`, and where the next one starts.
fn next(input: &[u8], pos: usize) -> (Token<'_>, usize) {
    let rest = &input[pos..];
    let Some(lt) = rest.iter().position(|b| *b == b'<') else {
        return (Token::Text(rest), input.len());
    };
    if lt > 0 {
        return (Token::Text(&rest[..lt]), pos + lt);
    }
    let after = &rest[1..];
    if after.starts_with(b"!--") {
        let end = find(&after[3..], b"-->").map_or(input.len(), |i| pos + 1 + 3 + i + 3);
        return (Token::Text(b""), end);
    }
    if after.starts_with(b"!") || after.starts_with(b"?") {
        let end = after
            .iter()
            .position(|b| *b == b'>')
            .map_or(input.len(), |i| pos + 2 + i);
        return (Token::Text(b""), end);
    }
    let (end, body) = match after.strip_prefix(b"/") {
        Some(b) => (true, b),
        None => (false, after),
    };
    let len = body
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    if !body.first().is_some_and(u8::is_ascii_alphabetic) {
        // A `<` that starts no tag (a tag name starts with a letter) is text.
        return (Token::Text(b"<"), pos + 1);
    }
    let name = &body[..len];
    let attrs_from = &body[len..];
    // The tag ends at the first `>` outside quotes, or at the end of input.
    let mut quote = None;
    let mut close = attrs_from.len();
    for (i, b) in attrs_from.iter().enumerate() {
        match (quote, *b) {
            (None, b'"' | b'\'') => quote = Some(*b),
            (Some(q), c) if c == q => quote = None,
            (None, b'>') => {
                close = i;
                break;
            }
            _ => {}
        }
    }
    let attrs = &attrs_from[..close];
    let consumed = attrs_from.len().min(close + 1);
    let next = pos + (rest.len() - attrs_from.len()) + consumed;
    let closed = close < attrs_from.len();
    (
        Token::Tag(Tag {
            name,
            end,
            attrs,
            closed,
        }),
        next,
    )
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// The raw value of attribute `want` in `attrs`, if it is there.
fn attr<'a>(attrs: &'a [u8], want: &str) -> Option<&'a [u8]> {
    let mut s = attrs;
    loop {
        let skip = s
            .iter()
            .take_while(|b| b.is_ascii_whitespace() || **b == b'/')
            .count();
        s = &s[skip..];
        if s.is_empty() {
            return None;
        }
        let len = s
            .iter()
            .take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'/'))
            .count()
            .max(1);
        let name = &s[..len];
        s = &s[len..];
        let ws = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
        let value = if s[ws..].starts_with(b"=") {
            s = &s[ws + 1..];
            let ws = s.iter().take_while(|b| b.is_ascii_whitespace()).count();
            s = &s[ws..];
            match s.first() {
                Some(&q @ (b'"' | b'\'')) => {
                    let body = &s[1..];
                    let end = body.iter().position(|b| *b == q).unwrap_or(body.len());
                    s = &body[(end + 1).min(body.len())..];
                    &body[..end]
                }
                _ => {
                    let end = s
                        .iter()
                        .position(u8::is_ascii_whitespace)
                        .unwrap_or(s.len());
                    let v = &s[..end];
                    s = &s[end..];
                    v
                }
            }
        } else {
            &[][..]
        };
        if name.eq_ignore_ascii_case(want.as_bytes()) {
            return Some(value);
        }
    }
}

/// A date attribute: decimal seconds. Anything else, or past u64, is none.
fn date(attrs: &[u8], name: &str) -> Option<u64> {
    let v = attr(attrs, name)?.trim_ascii();
    if v.is_empty() || v.len() > 20 || !v.iter().all(u8::is_ascii_digit) {
        return None;
    }
    v.iter().try_fold(0u64, |n, d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })
}

/// The element whose text is being read.
enum Capture {
    Root(Title),
    Folder(Folder, Title),
    Link(Result<Link, Refused>, Title),
}

struct Builder {
    limits: Limits,
    report: Report,
    /// The open folders, the root first. Never deeper than max_depth + 1.
    stack: Vec<Folder>,
    /// Whether the root's own `DL` has been seen.
    root_open: bool,
    /// `DL`s opened that open no folder (past the depth cap, or with no `H3`
    /// before them), so their `</DL>`s close nothing.
    phantom: usize,
    /// An `H3` whose `DL` has not come yet.
    pending: Option<Folder>,
    capture: Option<Capture>,
}

impl Builder {
    fn items(&self) -> usize {
        self.report.links + self.report.folders
    }

    fn top(&mut self) -> &mut Folder {
        self.stack.last_mut().expect("the root is never popped")
    }

    fn add(&mut self, item: Item) {
        if self.items() >= self.limits.max_items {
            self.report.over_cap += 1;
            return;
        }
        match &item {
            Item::Folder(_) => self.report.folders += 1,
            Item::Link(_) => self.report.links += 1,
        }
        self.top().children.push(item);
    }

    /// An `H3` with no `DL` after it is an empty folder.
    fn flush(&mut self) {
        self.finish();
        if let Some(f) = self.pending.take() {
            self.add(Item::Folder(f));
        }
    }

    /// Ends the element whose text was being read: its end tag came, or a
    /// tag that can't be inside it.
    fn finish(&mut self) {
        match self.capture.take() {
            None => {}
            Some(Capture::Root(t)) => self.stack[0].title = t.finish(),
            Some(Capture::Folder(mut f, t)) => {
                if let Some(earlier) = self.pending.take() {
                    self.add(Item::Folder(earlier));
                }
                f.title = t.finish();
                self.pending = Some(f);
            }
            Some(Capture::Link(link, t)) => match link {
                Ok(mut link) => {
                    link.title = t.finish();
                    self.add(Item::Link(link));
                }
                Err(why) => {
                    let r = &mut self.report;
                    *match why {
                        Refused::Javascript => &mut r.javascript,
                        Refused::Data => &mut r.data,
                        Refused::File => &mut r.file,
                        Refused::Scheme => &mut r.scheme,
                        Refused::Invalid => &mut r.invalid,
                    } += 1;
                }
            },
        }
    }

    fn open_list(&mut self) {
        self.finish();
        let Some(folder) = self.pending.take() else {
            if !self.root_open && self.stack.len() == 1 {
                self.root_open = true;
            } else {
                self.phantom += 1;
            }
            return;
        };
        let deep = self.stack.len() > self.limits.max_depth;
        if deep || self.items() >= self.limits.max_items {
            self.report.too_deep += usize::from(deep);
            self.add(Item::Folder(folder));
            self.phantom += 1;
            return;
        }
        self.report.folders += 1;
        self.stack.push(folder);
    }

    fn close_list(&mut self) {
        self.flush();
        if self.phantom > 0 {
            self.phantom -= 1;
        } else if self.stack.len() > 1 {
            self.pop();
        }
    }

    /// Closes the innermost open folder into its parent. It was counted when
    /// it opened.
    fn pop(&mut self) {
        let done = self.stack.pop().expect("more than the root");
        self.top().children.push(Item::Folder(done));
    }

    fn tag(&mut self, tag: &Tag<'_>) {
        if !tag.closed {
            return;
        }
        let is = |n: &str| tag.name.eq_ignore_ascii_case(n.as_bytes());
        let max_title = self.limits.max_title;
        match (tag.end, tag.name.len()) {
            (false, _) if is("dt") => self.flush(),
            (false, _) if is("dl") => self.open_list(),
            (true, _) if is("dl") => self.close_list(),
            (false, _) if is("h3") => {
                self.flush();
                let folder = Folder {
                    add_date: date(tag.attrs, "add_date"),
                    last_modified: date(tag.attrs, "last_modified"),
                    toolbar: attr(tag.attrs, "personal_toolbar_folder")
                        .is_some_and(|v| v.eq_ignore_ascii_case(b"true")),
                    ..Folder::default()
                };
                self.capture = Some(Capture::Folder(folder, Title::new(max_title)));
            }
            (false, _) if is("a") => {
                self.flush();
                let link = match attr(tag.attrs, "href") {
                    None => Err(Refused::Invalid),
                    Some(raw) => {
                        let mut url = Url::new(self.limits.max_url);
                        text::decode(raw, &mut |c| url.push(c));
                        url.finish().map(|url| Link {
                            url,
                            add_date: date(tag.attrs, "add_date"),
                            ..Link::default()
                        })
                    }
                };
                self.capture = Some(Capture::Link(link, Title::new(max_title)));
            }
            (false, _) if is("h1") => {
                self.flush();
                self.capture = Some(Capture::Root(Title::new(max_title)));
            }
            (true, _) if is("h3") || is("a") || is("h1") => self.finish(),
            _ => {}
        }
    }

    fn text(&mut self, bytes: &[u8]) {
        let title = match &mut self.capture {
            Some(Capture::Root(t) | Capture::Folder(_, t) | Capture::Link(_, t)) => t,
            None => return,
        };
        text::decode(bytes, &mut |c| title.push(c));
    }
}

/// Reads a Netscape bookmark file into the root folder, with what was
/// dropped. Only a file past [`Limits::max_input`] is refused; anything else
/// gives what could be read.
pub fn import(html: &[u8], limits: Limits) -> Result<(Folder, Report), Error> {
    if html.len() > limits.max_input {
        return Err(Error::TooLarge);
    }
    let mut b = Builder {
        limits,
        report: Report::default(),
        stack: alloc::vec![Folder::default()],
        root_open: false,
        phantom: 0,
        pending: None,
        capture: None,
    };
    let mut pos = 0;
    while pos < html.len() {
        let (token, at) = next(html, pos);
        match token {
            Token::Text(t) => b.text(t),
            Token::Tag(tag) => b.tag(&tag),
        }
        pos = at;
    }
    b.flush();
    // An unclosed DL closes at the end of the file.
    while b.stack.len() > 1 {
        b.pop();
    }
    let root = b.stack.pop().expect("the root");
    Ok((root, b.report))
}
