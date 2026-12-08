//! The reader: tokens to blocks and links, with hidden text dropped.
//!
//! It keeps a stack of open elements as a browser's tree builder does, and
//! closes one only where a browser would: an end tag finds its element
//! within the same scope a browser looks in, and never past a "special"
//! element for an end tag a browser would ignore there. Formatting elements
//! closed by a misnested end tag are reopened before the next text, as the
//! browser's list of active formatting elements reopens them, with their
//! attributes, so `<p><b hidden>x</p>y` keeps `y` hidden. Where a browser
//! would move nodes (the adoption agency, foster parenting, `svg` breakout)
//! the reader keeps the element open instead: it may drop text a browser
//! shows, but never shows text a browser hides.
//!
//! Each element carries whether it is hidden, its own or from an element
//! around it, set when it opens.

use alloc::string::String;
use alloc::vec::Vec;

use crate::names::{
    BLOCK, CLOSES_P, FORMATTING, MARKERS, PRE, SCOPE, SPECIAL, TABLE_SCOPE, UNSEEN, VOID, heading,
};
use crate::tokenize::{Name, Tag, Token, Tokenizer};
use crate::{Block, Error, Kind, Limits, Link, Page, links, style};

/// The most bytes of a link's text kept.
pub const MAX_LINK_TEXT: usize = 200;
/// The most bytes of the title kept.
pub const MAX_TITLE: usize = 200;

/// Reads `html` to the [`Page`] a person sees, within `limits`.
pub fn read(html: &str, limits: &Limits) -> Result<Page, Error> {
    if html.len() > limits.max_input {
        return Err(Error::TooLarge {
            bytes: html.len(),
            max: limits.max_input,
        });
    }
    let mut reader = Reader::new(limits);
    let mut tokens = Tokenizer::new(html);
    while let Some(token) = tokens.next() {
        if reader.page.cut {
            // Past the output cap, still look for a hiding `body` or `html`,
            // which hides what was already read.
            if let Token::Start(tag) = &token
                && matches!(&*tag.name, "html" | "body")
                && hidden_by_attrs(tag)
            {
                reader.doc_hidden = true;
            }
            continue;
        }
        match token {
            Token::Start(tag) => reader.start(tag)?,
            Token::End(name) => reader.end(&name),
            Token::Text(text) => reader.text(&text)?,
        }
        tokens.foreign = reader.foreign();
    }
    Ok(reader.finish())
}

/// An open element.
struct Open {
    name: Name,
    id: u64,
    /// Hidden itself or inside a hidden element.
    hidden: bool,
    /// An `svg` or `math` element or inside one.
    foreign: bool,
    /// Its text keeps line breaks.
    pre: bool,
    /// A `details` without `open`: hidden but for its `summary`.
    closed_details: bool,
}

/// An entry on the list of active formatting elements.
enum Entry {
    Marker,
    Formatting {
        tag: Tag,
        /// The open element made from it, while that is on the stack.
        id: Option<u64>,
    },
}

/// A link being read: its `a` and the text so far.
struct Draft {
    id: u64,
    href: String,
    cut: bool,
    text: String,
}

struct Reader<'l> {
    limits: &'l Limits,
    page: Page,
    stack: Vec<Open>,
    active: Vec<Entry>,
    next_id: u64,
    /// The text of the block being read.
    block: String,
    /// Whitespace was read since the last character kept.
    space: bool,
    link: Option<Draft>,
    /// Inside a `title`.
    in_title: bool,
    /// The first `title` has ended; a later one is not the page's.
    seen_title: bool,
    /// Bytes returned so far, besides the open block.
    out: usize,
    /// A `body` or `html` start tag hid the whole page.
    doc_hidden: bool,
}

/// Whether a tag's own attributes hide it: `hidden`, `aria-hidden="true"`,
/// a hiding inline style (or one too long to read whole), or attributes
/// not all kept.
fn hidden_by_attrs(tag: &Tag) -> bool {
    tag.attrs_cut
        || tag.attr("hidden").is_some()
        || tag
            .attr("aria-hidden")
            .is_some_and(|a| a.value.trim().eq_ignore_ascii_case("true"))
        || tag
            .attr("style")
            .is_some_and(|a| a.cut || style::hides(&a.value))
}

fn is_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

/// Whether `c` is left out of shown text: a character that draws nothing, or
/// a control other than whitespace.
fn invisible(c: char) -> bool {
    textsafe::draws_nothing(c) || (c.is_control() && !is_ws(c))
}

impl<'l> Reader<'l> {
    fn new(limits: &'l Limits) -> Self {
        Reader {
            limits,
            page: Page::default(),
            stack: Vec::new(),
            active: Vec::new(),
            next_id: 0,
            block: String::new(),
            space: false,
            link: None,
            in_title: false,
            seen_title: false,
            out: 0,
            doc_hidden: false,
        }
    }

    fn hidden(&self) -> bool {
        self.stack.last().is_some_and(|o| o.hidden)
    }

    fn foreign(&self) -> bool {
        self.stack.last().is_some_and(|o| o.foreign)
    }

    fn top_is(&self, names: &[&str]) -> bool {
        self.stack.last().is_some_and(|o| names.contains(&&*o.name))
    }

    // ---- Start tags ----

    fn start(&mut self, tag: Tag) -> Result<(), Error> {
        let name = &*tag.name;
        match name {
            // Never pushed: a browser merges a later `html` or `body` into the
            // first, so one that hides hides the whole page.
            "html" | "body" => {
                if hidden_by_attrs(&tag) {
                    self.doc_hidden = true;
                }
                return Ok(());
            }
            "head" => return Ok(()),
            // A `title` is never drawn on the page; the first is the page's.
            "title" if !self.hidden() => {
                self.in_title = true;
                return Ok(());
            }
            _ => {}
        }
        if CLOSES_P.contains(&name) {
            self.close_p();
        }
        if heading(name).is_some()
            && self
                .stack
                .last()
                .is_some_and(|o| heading(&o.name).is_some())
        {
            self.pop();
        }
        match name {
            "li" => self.close_list_item(&["li"]),
            "dd" | "dt" => self.close_list_item(&["dd", "dt"]),
            "td" | "th" => self.close_in_table_scope(&["td", "th"]),
            "tr" => {
                self.close_in_table_scope(&["td", "th"]);
                self.close_in_table_scope(&["tr"]);
            }
            "tbody" | "thead" | "tfoot" => {
                self.close_in_table_scope(&["td", "th"]);
                self.close_in_table_scope(&["tr"]);
                self.close_in_table_scope(&["tbody", "thead", "tfoot"]);
            }
            "option" if self.top_is(&["option"]) => self.pop(),
            "optgroup" => {
                if self.top_is(&["option"]) {
                    self.pop();
                }
                if self.top_is(&["optgroup"]) {
                    self.pop();
                }
            }
            "a" => self.close_open_a(),
            _ => {}
        }
        if !SPECIAL.contains(&name) {
            self.reconstruct()?;
        }
        if BLOCK.contains(&name) {
            self.flush();
        }
        if VOID.contains(&name) || (self.foreign() && tag.self_closing) {
            if name == "input"
                && !self.hidden()
                && tag
                    .attr("type")
                    .is_some_and(|t| t.value.trim().eq_ignore_ascii_case("hidden"))
            {
                self.page.dropped.hidden += 1;
            }
            return Ok(());
        }
        if FORMATTING.contains(&name) {
            self.noahs_ark(&tag);
            let id = self.push(&tag)?;
            self.active.push(Entry::Formatting { tag, id: Some(id) });
        } else {
            self.push(&tag)?;
            if MARKERS.contains(&&*tag.name) {
                self.active.push(Entry::Marker);
            }
        }
        Ok(())
    }

    /// Opens `tag`'s element; its id.
    fn push(&mut self, tag: &Tag) -> Result<u64, Error> {
        if self.stack.len() >= self.limits.max_depth {
            return Err(Error::TooDeep {
                max: self.limits.max_depth,
            });
        }
        let name = &*tag.name;
        let parent = self.stack.last();
        let mut parent_hidden = parent.is_some_and(|o| o.hidden);
        // The `summary` of a closed `details` shows.
        if name == "summary" && parent.is_some_and(|o| o.closed_details) {
            let len = self.stack.len();
            parent_hidden = len >= 2 && self.stack[len - 2].hidden;
        }
        let closed_details = name == "details" && tag.attr("open").is_none();
        let own = hidden_by_attrs(tag)
            || UNSEEN.contains(&name)
            || closed_details
            || (name == "dialog" && tag.attr("open").is_none());
        if own && !parent_hidden {
            self.page.dropped.hidden += 1;
        }
        let hidden = own || parent_hidden;
        let id = self.next_id;
        self.next_id += 1;
        if name == "a"
            && !hidden
            && let Some(href) = tag.attr("href")
        {
            self.end_link();
            let draft = Draft {
                id,
                href: href.value.clone(),
                cut: href.cut,
                text: String::new(),
            };
            self.link = Some(draft);
        }
        let parent = self.stack.last();
        self.stack.push(Open {
            name: tag.name.clone(),
            id,
            hidden,
            foreign: parent.is_some_and(|o| o.foreign) || matches!(name, "svg" | "math"),
            pre: parent.is_some_and(|o| o.pre) || PRE.contains(&name),
            closed_details,
        });
        Ok(id)
    }

    /// Keeps at most three entries alike (name and attributes) since the
    /// last marker, as a browser does, taking out the earliest.
    fn noahs_ark(&mut self, tag: &Tag) {
        let since = self.last_marker();
        let alike = |e: &Entry| matches!(e, Entry::Formatting { tag: t, .. } if t == tag);
        if self.active[since..].iter().filter(|e| alike(e)).count() >= 3
            && let Some(first) = self.active[since..].iter().position(alike)
        {
            self.active.remove(since + first);
        }
    }

    /// The index just past the last marker on the active list.
    fn last_marker(&self) -> usize {
        self.active
            .iter()
            .rposition(|e| matches!(e, Entry::Marker))
            .map_or(0, |i| i + 1)
    }

    /// Reopens the formatting elements a misnested end tag closed, with their
    /// attributes, from the earliest not open since the last marker.
    fn reconstruct(&mut self) -> Result<(), Error> {
        let open = |e: &Entry| matches!(e, Entry::Marker | Entry::Formatting { id: Some(_), .. });
        let Some(last) = self.active.last() else {
            return Ok(());
        };
        if open(last) {
            return Ok(());
        }
        let mut from = self.active.len() - 1;
        while from > 0 && !open(&self.active[from - 1]) {
            from -= 1;
        }
        for i in from..self.active.len() {
            let Entry::Formatting { tag, .. } = &self.active[i] else {
                continue;
            };
            let tag = tag.clone();
            let id = self.push(&tag)?;
            self.active[i] = Entry::Formatting { tag, id: Some(id) };
        }
        Ok(())
    }

    /// A new `a` while one is on the active list: the browser runs the
    /// adoption agency for `a`, then takes the old one off the list and the
    /// stack wherever it is.
    fn close_open_a(&mut self) {
        let since = self.last_marker();
        let found = self.active[since..]
            .iter()
            .rposition(|e| matches!(e, Entry::Formatting { tag, .. } if tag.name == "a"));
        let Some(at) = found.map(|i| since + i) else {
            return;
        };
        let Entry::Formatting { id, .. } = &self.active[at] else {
            return;
        };
        let id = *id;
        self.end_formatting("a");
        let still = self.active.iter().position(
            |e| matches!(e, Entry::Formatting { id: i, tag } if *i == id && tag.name == "a"),
        );
        if let Some(at) = still {
            self.active.remove(at);
        }
        if let Some(at) = id.and_then(|id| self.stack.iter().position(|o| o.id == id)) {
            self.remove_at(at);
        }
    }

    // ---- Scopes and closing ----

    /// The index of the nearest open element named in `names`, looking no
    /// further than the scope's ends.
    fn in_scope(&self, names: &[&str], ends: &[&str]) -> Option<usize> {
        for (i, open) in self.stack.iter().enumerate().rev() {
            if names.contains(&&*open.name) {
                return Some(i);
            }
            if ends.contains(&&*open.name) || (open.foreign && open.name == "title") {
                return None;
            }
        }
        None
    }

    fn in_button_scope(&self, name: &str) -> Option<usize> {
        let at = self.in_scope(&[name], SCOPE)?;
        let button = self.stack[at..].iter().any(|o| o.name == "button");
        (!button).then_some(at)
    }

    fn close_p(&mut self) {
        if let Some(at) = self.in_button_scope("p") {
            self.pop_to(at);
        }
    }

    /// `li`, `dd` and `dt` close an open one, looking past only `address`,
    /// `div` and `p` among the special elements.
    fn close_list_item(&mut self, names: &[&str]) {
        for i in (0..self.stack.len()).rev() {
            let name = &*self.stack[i].name;
            if names.contains(&name) {
                self.pop_to(i);
                return;
            }
            if self.special(i) && !matches!(name, "address" | "div" | "p") {
                return;
            }
        }
    }

    fn close_in_table_scope(&mut self, names: &[&str]) {
        if let Some(at) = self.in_scope(names, TABLE_SCOPE) {
            self.pop_to(at);
        }
    }

    fn special(&self, i: usize) -> bool {
        let open = &self.stack[i];
        SPECIAL.contains(&&*open.name) || (open.foreign && open.name == "title")
    }

    /// Pops elements until the one at `at` is popped.
    fn pop_to(&mut self, at: usize) {
        while self.stack.len() > at {
            self.pop();
        }
    }

    fn pop(&mut self) {
        if let Some(at) = self.stack.len().checked_sub(1) {
            self.remove_at(at);
        }
    }

    /// Takes the element at `at` off the stack: the block it held ends, its
    /// link ends, a marker it set is cleared, and its formatting entry is no
    /// longer open.
    fn remove_at(&mut self, at: usize) {
        if BLOCK.contains(&&*self.stack[at].name) {
            self.flush();
        }
        let open = self.stack.remove(at);
        if self.link.as_ref().is_some_and(|d| d.id == open.id) {
            self.end_link();
        }
        if MARKERS.contains(&&*open.name) {
            while let Some(entry) = self.active.pop() {
                if matches!(entry, Entry::Marker) {
                    break;
                }
            }
        }
        for entry in &mut self.active {
            if let Entry::Formatting { id, .. } = entry
                && *id == Some(open.id)
            {
                *id = None;
            }
        }
    }

    // ---- End tags ----

    fn end(&mut self, name: &str) {
        match name {
            "" | "html" | "body" | "head" => {}
            "title" if self.in_title => {
                self.in_title = false;
                self.seen_title = true;
            }
            "br" => self.flush(),
            "p" => match self.in_button_scope("p") {
                Some(at) => self.pop_to(at),
                None => self.flush(),
            },
            "li" => {
                let ends: Vec<&str> = SCOPE.iter().copied().chain(["ol", "ul"]).collect();
                if let Some(at) = self.in_scope(&["li"], &ends) {
                    self.pop_to(at);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if let Some(at) = self.in_scope(&["h1", "h2", "h3", "h4", "h5", "h6"], SCOPE) {
                    self.pop_to(at);
                }
            }
            "td" | "th" | "tr" | "tbody" | "thead" | "tfoot" | "table" | "caption" => {
                if let Some(at) = self.in_scope(&[name], TABLE_SCOPE) {
                    self.pop_to(at);
                }
            }
            // `</form>` takes the form off the stack and leaves what is open
            // inside it open.
            "form" => {
                if let Some(at) = self.in_scope(&["form"], SCOPE) {
                    self.remove_at(at);
                }
            }
            _ if FORMATTING.contains(&name) => self.end_formatting(name),
            _ if SPECIAL.contains(&name) => {
                if let Some(at) = self.in_scope(&[name], SCOPE) {
                    self.pop_to(at);
                }
            }
            _ => self.end_other(name),
        }
    }

    /// An end tag for a formatting element: closes it only when no special
    /// element is open above it (the adoption agency's case with no
    /// furthest block); otherwise it is left open.
    fn end_formatting(&mut self, name: &str) {
        let since = self.last_marker();
        let found = self.active[since..]
            .iter()
            .rposition(|e| matches!(e, Entry::Formatting { tag, .. } if tag.name == name));
        let Some(at) = found.map(|i| since + i) else {
            return self.end_other(name);
        };
        let Entry::Formatting { id: Some(id), .. } = self.active[at] else {
            // On the list but no longer open: only the entry goes.
            self.active.remove(at);
            return;
        };
        for i in (0..self.stack.len()).rev() {
            if self.stack[i].id == id {
                self.pop_to(i);
                self.active.remove(at);
                return;
            }
            if self.special(i) || SCOPE.contains(&&*self.stack[i].name) {
                return;
            }
        }
    }

    /// Any other end tag: closes the nearest open element of that name,
    /// unless a special element is open above it.
    fn end_other(&mut self, name: &str) {
        for i in (0..self.stack.len()).rev() {
            if self.stack[i].name == name {
                self.pop_to(i);
                return;
            }
            if self.special(i) {
                return;
            }
        }
    }

    // ---- Text ----

    fn text(&mut self, text: &str) -> Result<(), Error> {
        if self.in_title {
            let title = &mut self.page.title;
            for c in text.chars() {
                if invisible(c) {
                    self.page.dropped.invisible += 1;
                } else if !self.seen_title && title.len() + c.len_utf8() <= MAX_TITLE {
                    title.push(if is_ws(c) { ' ' } else { c });
                }
            }
            return Ok(());
        }
        self.reconstruct()?;
        if self.hidden() {
            self.page.dropped.hidden_chars += text.chars().filter(|c| !c.is_whitespace()).count();
            return Ok(());
        }
        let pre = self.stack.last().is_some_and(|o| o.pre);
        for c in text.chars() {
            if invisible(c) {
                self.page.dropped.invisible += 1;
                continue;
            }
            if c.is_whitespace() {
                if pre && c == '\n' {
                    self.block.push('\n');
                    self.space = false;
                } else {
                    self.space = true;
                }
                continue;
            }
            if self.out + self.block.len() + c.len_utf8() > self.limits.max_output {
                self.page.cut = true;
                return Ok(());
            }
            let gap = self.space && !self.block.is_empty() && !self.block.ends_with('\n');
            if gap {
                self.block.push(' ');
            }
            self.block.push(c);
            if let Some(draft) = &mut self.link
                && draft.text.len() + 1 + c.len_utf8() <= MAX_LINK_TEXT
            {
                if self.space && !draft.text.is_empty() {
                    draft.text.push(' ');
                }
                draft.text.push(c);
            }
            self.space = false;
        }
        Ok(())
    }

    /// The kind of block the open elements make.
    fn kind(&self) -> Kind {
        for open in self.stack.iter().rev() {
            if let Some(level) = heading(&open.name) {
                return Kind::Heading(level);
            }
            match &*open.name {
                "li" | "dt" | "dd" => return Kind::Item,
                "td" | "th" => return Kind::Cell,
                _ => {}
            }
        }
        Kind::Paragraph
    }

    /// Ends the block being read.
    fn flush(&mut self) {
        self.space = false;
        let text = self.block.trim_matches(|c: char| c == ' ' || c == '\n');
        if !text.is_empty() {
            let block = Block {
                kind: self.kind(),
                text: String::from(text),
            };
            // Charged as `Page::text` renders it: its mark and line break too.
            self.out += block.kind.mark_len() + block.text.len() + 1;
            self.page.blocks.push(block);
        }
        self.block.clear();
    }

    /// Ends the link being read, keeping it if its `href` reads and there is
    /// room.
    fn end_link(&mut self) {
        let Some(draft) = self.link.take() else {
            return;
        };
        if self.page.links.len() >= self.limits.max_links {
            self.page.dropped.links += 1;
            return;
        }
        let Ok((href, host)) = links::read(&draft.href, draft.cut) else {
            self.page.dropped.links += 1;
            return;
        };
        let text = String::from(draft.text.trim());
        let bytes = text.len() + href.len() + host.as_ref().map_or(0, String::len);
        if self.out + self.block.len() + bytes > self.limits.max_output {
            self.page.cut = true;
            return;
        }
        self.out += bytes;
        self.page.links.push(Link { text, href, host });
    }

    fn finish(mut self) -> Page {
        self.flush();
        self.end_link();
        if self.doc_hidden {
            let dropped = &mut self.page.dropped;
            dropped.hidden += 1;
            for block in self.page.blocks.drain(..) {
                dropped.hidden_chars += block.text.chars().filter(|c| !c.is_whitespace()).count();
            }
            self.page.links.clear();
        }
        self.page
    }
}
