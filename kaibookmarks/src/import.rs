//! The Netscape bookmark file, read by a tolerant tokenizer: tags anywhere,
//! any case, quoted or bare attributes, missing end tags and a missing
//! DOCTYPE are all taken. Only DL, DT, H3, A and H1 mean anything.

use crate::text::{self, Refused, Title, Url};
use crate::{Error, Folder, Item, Limits, Link, Report};
use alloc::vec::Vec;

/// The deepest [`Limits::max_depth`] can go: a tree deeper than this would
/// make the derived `Drop`, `Clone` and `PartialEq` of [`Folder`], which
/// recurse, a risk to the stack.
pub const MAX_DEPTH: usize = 256;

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
    if let Some(body) = after.strip_prefix(b"!--") {
        let end = comment_end(body).map_or(input.len(), |n| pos + 4 + n);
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
    if !body.first().is_some_and(u8::is_ascii_alphabetic) {
        if end {
            // `</` and no letter: HTML reads a bogus comment, up to `>`.
            let gt = body.iter().position(|b| *b == b'>');
            return (Token::Text(b""), gt.map_or(input.len(), |i| pos + 3 + i));
        }
        // A `<` that starts no tag (a tag name starts with a letter) is text.
        return (Token::Text(b"<"), pos + 1);
    }
    // As HTML reads a tag name: up to white space, `/` or `>`, so `<dl-x>`
    // is no DL.
    let len = body
        .iter()
        .take_while(|b| !b.is_ascii_whitespace() && !matches!(b, b'/' | b'>'))
        .count();
    let name = &body[..len];
    let attrs_from = &body[len..];
    let close = tag_end(attrs_from).unwrap_or(attrs_from.len());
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

/// Where a comment ends, as the bytes after `<!--` that it takes: at `-->`
/// or `--!>`, or at once for `<!-->` and `<!--->`, as HTML ends them. `None`
/// if it runs to the end.
fn comment_end(body: &[u8]) -> Option<usize> {
    if body.starts_with(b">") {
        return Some(1);
    }
    if body.starts_with(b"->") {
        return Some(2);
    }
    let mut i = 0;
    while let Some(at) = body[i..].windows(2).position(|w| w == b"--") {
        let after = &body[i + at + 2..];
        if after.starts_with(b">") {
            return Some(i + at + 3);
        }
        if after.starts_with(b"!>") {
            return Some(i + at + 4);
        }
        i += at + 1;
    }
    None
}

/// Where a tag's attributes end: the first `>` outside a quoted value,
/// read with HTML's attribute states. A quote opens a value only as the first
/// byte, after white space, of a value; a value starts only at an `=` that
/// follows an attribute name (white space between allowed). An `=` that comes
/// where a name would start (after the tag name, white space after a value,
/// `/` or a closing quote) starts a name instead, as `="` does in
/// `<A HREF="x" =">`. `None` if the tag runs to the end.
fn tag_end(attrs: &[u8]) -> Option<usize> {
    enum At {
        /// Where an attribute name may start.
        BeforeName,
        Name,
        /// White space after a name: an `=` here still gives it a value.
        AfterName,
        /// After a name's `=`, before its value.
        BeforeValue,
        Bare,
    }
    let mut at = At::BeforeName;
    let mut i = 0;
    while let Some(&b) = attrs.get(i) {
        let space = b.is_ascii_whitespace();
        at = match at {
            _ if b == b'>' => return Some(i),
            At::BeforeValue if space => At::BeforeValue,
            At::BeforeValue if matches!(b, b'"' | b'\'') => {
                let close = attrs[i + 1..].iter().position(|c| *c == b)?;
                i += close + 2;
                at = At::BeforeName;
                continue;
            }
            At::BeforeValue => At::Bare,
            At::Bare if space => At::BeforeName,
            At::Bare => At::Bare,
            At::BeforeName if space || b == b'/' => At::BeforeName,
            At::BeforeName => At::Name,
            At::Name | At::AfterName if b == b'=' => At::BeforeValue,
            At::Name | At::AfterName if b == b'/' => At::BeforeName,
            At::Name | At::AfterName if space => At::AfterName,
            At::Name | At::AfterName => At::Name,
        };
        i += 1;
    }
    None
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
    /// For each open folder (the root first), the `DL`s opened inside it that
    /// opened no folder: the root's own, one past the depth cap, one with no
    /// `H3` before it. Their `</DL>`s close nothing; a `</DL>` with none left
    /// closes the folder, so a folder opened inside one still closes at its
    /// own end. A count, so unmatched `<DL>`s cost nothing.
    lists: Vec<usize>,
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

    /// A `DL` that opens no folder.
    fn phantom(&mut self) {
        if let Some(n) = self.lists.last_mut() {
            *n = n.saturating_add(1);
        }
    }

    fn open_list(&mut self) {
        self.finish();
        let Some(folder) = self.pending.take() else {
            self.phantom();
            return;
        };
        let deep = self.stack.len() > self.limits.max_depth.min(MAX_DEPTH);
        if deep || self.items() >= self.limits.max_items {
            self.report.too_deep += usize::from(deep);
            self.add(Item::Folder(folder));
            self.phantom();
            return;
        }
        self.report.folders += 1;
        self.stack.push(folder);
        self.lists.push(0);
    }

    fn close_list(&mut self) {
        self.flush();
        let depth = self.lists.len();
        match self.lists.last_mut() {
            Some(n) if *n > 0 => *n -= 1,
            Some(_) if depth > 1 => {
                self.lists.pop();
                self.pop();
            }
            _ => {}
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
            self.report.cut_off += 1;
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
        lists: alloc::vec![0],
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
