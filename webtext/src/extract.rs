//! The reader: tokens to blocks and links, with hidden text dropped.
//!
//! It keeps a stack of open elements as a browser's tree builder does, and
//! closes one only where a browser would ([`tree`]): an end tag finds its
//! element within the same scope a browser looks in, and never past a
//! "special" element for an end tag a browser would ignore there.
//! Formatting elements closed by a misnested end tag are reopened before
//! the next text, as the browser's list of active formatting elements
//! reopens them, with their attributes, so `<p><b hidden>x</p>y` keeps `y`
//! hidden. `svg` and `math` content is read by the tree builder's foreign
//! content rules ([`foreign`]): breakout tags, integration points, and no
//! raw text inside. Where a browser would move nodes (the adoption agency)
//! the reader keeps the element open instead: it may drop text a browser
//! shows, but never shows text a browser hides. An element a browser fosters
//! out of a table is drawn in the table's parent: it takes that look, and
//! hides if unreadable under either.
//!
//! Each element carries whether it is hidden, its own or from an element
//! around it, and the opacity, font size and colours its text is drawn in
//! ([`look`]), set when it opens. Tags with rules of their own (the root,
//! `base`, `meta`, shadow hosts, selects, accordions) are in [`special`].
//! Past the output cap, the tree is still read, so a later tag that hides
//! the page still hides it, but nothing more is kept.

mod foreign;
mod look;
mod special;
mod table;
mod tree;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use crate::names::{
    BLOCK, FORMATTING, MARKERS, PRE, RECONSTRUCT_TOO, SCOPE, SPECIAL, UNSEEN, VOID, has, heading,
};
use crate::tokenize::{Name, Tag, Token, Tokenizer};
use crate::{Block, Error, Kind, Limits, Page};
use look::{Look, Own, PAGE_LOOK, own};
use table::Quirks;

/// The most bytes of a link's text kept.
pub const MAX_LINK_TEXT: usize = 200;
/// The most bytes of the title kept.
pub const MAX_TITLE: usize = 200;
/// Bytes kept back from the output cap for an open block's mark, its line
/// break and a space, so the rendered page stays within the cap.
const RESERVE: usize = 9;
/// Tree work a read may do: this, and 64 steps for each byte read.
const WORK_BASE: u64 = 1_000_000;
const WORK_PER_BYTE: u64 = 64;

/// Reads `html` to the [`Page`] a person sees, within `limits`.
pub fn read(html: &str, limits: &Limits) -> Result<Page, Error> {
    if html.len() > limits.max_input {
        return Err(Error::TooLarge {
            bytes: html.len(),
            max: limits.max_input,
        });
    }
    // A byte order mark is the encoding's, not the page's.
    let html = html.strip_prefix('\u{FEFF}').unwrap_or(html);
    let budget = WORK_BASE + WORK_PER_BYTE * html.len() as u64;
    let mut reader = Reader::new(limits, budget);
    let mut tokens = Tokenizer::new(html);
    while let Some(token) = tokens.next() {
        // A doctype counts only before the first tag or text, so by any
        // tag's turn it is settled.
        reader.quirks = Quirks::of(tokens.doctype);
        match token {
            Token::Start(tag) => reader.start(tag)?,
            Token::End(name) => reader.end(&name)?,
            Token::Text(text) => reader.text(&text)?,
        }
        reader.check_work()?;
        tokens.foreign = reader.foreign_mode();
        tokens.cdata = reader.cdata();
    }
    Ok(reader.finish())
}

/// An element's namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ns {
    Html,
    Svg,
    Math,
}

/// An open element.
struct Open {
    name: Name,
    id: u64,
    ns: Ns,
    /// An HTML integration point (`foreignObject`, `desc`, an `svg` `title`,
    /// an HTML `annotation-xml`): HTML is read inside it.
    integration: bool,
    /// A MathML text integration point (`mi`, `mo`, `mn`, `ms`, `mtext`).
    math_text: bool,
    /// Hidden itself or inside a hidden element.
    hidden: bool,
    /// Hidden by its own attributes or kind, not by being a closed details.
    own: bool,
    /// Its text keeps line breaks.
    pre: bool,
    /// A `details` without `open`: hidden but for its first `summary`.
    closed_details: bool,
    summary_seen: bool,
    /// It has an entry on the list of active formatting elements.
    formatting: bool,
    /// The blocks, links and link text read when it opened.
    blocks_at: usize,
    links_at: usize,
    draft_at: usize,
    look: Look,
    /// A one-line `select`: the options it has had.
    single_select: Option<u32>,
    /// Its style sets a `display` or `float` that lays it out otherwise
    /// (for a table: its caption drawn inside its box).
    relayout: bool,
}

/// An entry on the list of active formatting elements.
enum Entry {
    Marker,
    Formatting {
        /// Shared, and what it sets read once, so reopening it allocates and
        /// parses nothing.
        tag: Rc<Tag>,
        own: Own,
        /// The open element made from it, while that is on the stack.
        id: Option<u64>,
    },
}

/// A link being read: its `a` and the text so far.
struct Draft {
    id: u64,
    href: String,
    href_cut: bool,
    text: String,
    text_cut: bool,
}

/// A link read, its host settled at the end against the first `<base>`.
struct Pending {
    text: String,
    href: String,
    href_cut: bool,
    text_cut: bool,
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
    links: Vec<Pending>,
    /// Inside a `title`, and whether it is the document's.
    in_title: bool,
    capture_title: bool,
    title_started: bool,
    /// Bytes returned so far, besides the open block.
    out: usize,
    /// A `body`, `html` or `frameset` hid the whole page.
    doc_hidden: bool,
    /// How `html` and `body` draw text.
    root: Look,
    /// The first `<base href>` outside a template, as written.
    base: Option<(String, bool)>,
    /// The names of exclusive accordions with a `details` open.
    accordions: Vec<String>,
    /// The first body's `link` and `vlink` colours, if it set them.
    link_fg: Option<(u8, u8, u8)>,
    vlink_fg: Option<(u8, u8, u8)>,
    /// An `html` and a `body` start tag were read.
    seen_html: bool,
    seen_body: bool,
    /// Some text has been read, shown or not, outside raw text.
    seen_text: bool,
    /// The body has begun: text, or a tag that belongs in no head. A `body`
    /// or `html` start tag after it is a parse error.
    in_body: bool,
    /// A start tag has been read: an `html` one after it is a parse error.
    any_start: bool,
    /// The doctype's quirks mode.
    quirks: Quirks,
    /// Tree work done, and the most allowed.
    work: Cell<u64>,
    budget: u64,
}

fn is_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0C' | '\r' | ' ')
}

/// Whether `c` is left out of shown text: a character that draws nothing, or
/// a control other than whitespace.
fn invisible(c: char) -> bool {
    textsafe::draws_nothing(c) || (c.is_control() && !is_ws(c))
}

/// The characters of `text` that count as hidden: all but whitespace.
fn counted(text: &str) -> usize {
    text.chars().filter(|c| !c.is_whitespace()).count()
}

impl<'l> Reader<'l> {
    fn new(limits: &'l Limits, budget: u64) -> Self {
        Reader {
            limits,
            page: Page::default(),
            stack: Vec::new(),
            active: Vec::new(),
            next_id: 0,
            block: String::new(),
            space: false,
            link: None,
            links: Vec::new(),
            in_title: false,
            capture_title: false,
            title_started: false,
            out: 0,
            doc_hidden: false,
            root: PAGE_LOOK,
            base: None,
            accordions: Vec::new(),
            link_fg: None,
            vlink_fg: None,
            seen_html: false,
            seen_body: false,
            seen_text: false,
            in_body: false,
            any_start: false,
            quirks: Quirks::Yes,
            work: Cell::new(0),
            budget,
        }
    }

    fn charge(&self, steps: u64) {
        self.work.set(self.work.get().saturating_add(steps));
    }

    fn check_work(&self) -> Result<(), Error> {
        match self.work.get() > self.budget {
            true => Err(Error::TooComplex),
            false => Ok(()),
        }
    }

    fn check_depth(&self, held: usize) -> Result<(), Error> {
        let max = self.limits.max_depth;
        match held >= max {
            true => Err(Error::TooDeep { max }),
            false => Ok(()),
        }
    }

    fn hidden(&self) -> bool {
        self.stack.last().is_some_and(|o| o.hidden)
    }

    fn top_is(&self, names: &[&str]) -> bool {
        self.stack
            .last()
            .is_some_and(|o| o.ns == Ns::Html && names.contains(&&*o.name))
    }

    fn in_template(&self) -> bool {
        self.charge(self.stack.len() as u64);
        self.stack
            .iter()
            .any(|o| o.ns == Ns::Html && o.name == "template")
    }

    /// What `tag` sets, read once and charged by its bytes.
    fn own(&self, tag: &Tag) -> Own {
        let own = own(tag);
        self.charge(own.bytes);
        own
    }

    // ---- Start and end tags ----

    fn start(&mut self, tag: Tag) -> Result<(), Error> {
        self.charge(1);
        if self.foreign_for(&tag.name) {
            // Past the attribute cap, what decides a breakout (a font's
            // colour, an annotation's encoding) may be lost: unverified.
            self.page.unverified |= tag.attrs_cut;
            if !foreign::breakout(&tag) {
                return self.push_foreign(tag);
            }
            // A breakout: a parse error.
            self.page.unverified = true;
            self.pop_foreign();
        }
        let first = !core::mem::replace(&mut self.any_start, true);
        self.start_html(tag, first)
    }

    fn end(&mut self, name: &str) -> Result<(), Error> {
        self.charge(1);
        // A title's text is raw: its `</title>` ends it wherever it stands,
        // an integration point inside `svg` or `math` too.
        if self.in_title && name == "title" {
            self.in_title = false;
            self.capture_title = false;
            return Ok(());
        }
        if self.stack.last().is_some_and(|o| o.ns != Ns::Html) {
            return self.end_foreign(name);
        }
        self.end_html(name);
        Ok(())
    }

    fn start_html(&mut self, tag: Tag, first: bool) -> Result<(), Error> {
        let name = tag.name.clone();
        let name = &*name;
        self.start_errors(name, first);
        if self.special_start(&tag) {
            return Ok(());
        }
        // A table part outside a table: ignored, a parse error.
        if self.stray_part(name) {
            self.page.unverified = true;
            return Ok(());
        }
        self.implied_closes(name);
        if !has(SPECIAL, name) || has(RECONSTRUCT_TOO, name) {
            self.reconstruct()?;
        }
        if has(BLOCK, name) {
            self.flush();
        }
        // A column's background is drawn behind its cells: not read.
        if matches!(name, "col" | "colgroup")
            && (tag.attrs_cut
                || tag.attr("bgcolor").is_some()
                || tag.attr("background").is_some()
                || tag.attr("style").is_some_and(|a| {
                    let style = a.value.to_ascii_lowercase();
                    a.cut || style.contains("background") || style.contains('\\')
                }))
        {
            self.page.unverified = true;
        }
        if has(VOID, name) {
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
        let ns = match name {
            "svg" => Ns::Svg,
            "math" => Ns::Math,
            _ => Ns::Html,
        };
        let own = self.own(&tag);
        if has(FORMATTING, name) {
            self.noahs_ark(&tag);
            // Those a misnested end tag closed stay listed with their
            // attributes: past the stack's cap they would hold megabytes.
            self.check_depth(self.active.len())?;
            let id = self.push(&tag, &own, ns, false, false, true)?;
            self.active.push(Entry::Formatting {
                tag: Rc::new(tag),
                own,
                id: Some(id),
            });
        } else {
            self.push(&tag, &own, ns, false, false, false)?;
            if has(MARKERS, name) {
                self.active.push(Entry::Marker);
            }
        }
        Ok(())
    }

    /// The parse errors a start tag named `name` makes where it stands,
    /// flagged ([`crate::Page::unverified`]); `first` if no start tag came
    /// before it. Those that the table rules make are in [`table`], the
    /// root's in [`special`].
    fn start_errors(&mut self, name: &str, first: bool) {
        const HEAD: &[&str] = &[
            "base", "basefont", "bgsound", "body", "head", "html", "link", "meta", "noframes",
            "noscript", "script", "style", "template", "title",
        ];
        let error = match name {
            "html" => !first,
            "head" => self.in_body,
            "image" | "frame" => true,
            "button" | "nobr" => self.in_scope(&[name], SCOPE).is_some(),
            "form" => {
                self.charge(self.stack.len() as u64);
                self.stack
                    .iter()
                    .any(|o| o.ns == Ns::Html && o.name == "form")
                    && !self.in_template()
            }
            _ => false,
        };
        // In a select, a start tag other than these is a parse error.
        let in_select = !matches!(name, "option" | "optgroup" | "hr" | "script" | "template")
            && self.in_select();
        // Template content is no page's: it starts no body and makes no
        // error of the page's.
        if !self.in_template() {
            self.page.unverified |= error || in_select;
            self.in_body |= !HEAD.contains(&name);
        }
    }

    /// Opens `tag`'s element, which sets `own`; its id.
    fn push(
        &mut self,
        tag: &Tag,
        own: &Own,
        ns: Ns,
        integration: bool,
        math_text: bool,
        formatting: bool,
    ) -> Result<u64, Error> {
        self.check_depth(self.stack.len())?;
        self.charge(1);
        let name = &*tag.name;
        let html = ns == Ns::Html;
        let len = self.stack.len();
        let (mut parent_look, mut parent_hidden, table_look) = self.parent_of(name, html);
        // Fostered out of a table: a parse error.
        self.page.unverified |= table_look.is_some();
        // In quirks mode a table takes the body's colour and a medium font.
        if html && name == "table" && self.quirks == Quirks::Yes {
            parent_look = self.quirks_table(parent_look);
        }
        // A caption is drawn in the table's wrapper, over what is below the
        // table; one laid out otherwise (its `display` or `float`, or the
        // table's) is drawn in the table's box: flagged where that box's
        // background is not what is below.
        if html && name == "caption" && self.top_is(&["table"]) {
            let caption = self.caption_look(parent_look);
            let relayout = own.style.relayout || self.stack.last().is_some_and(|t| t.relayout);
            match relayout {
                true => self.page.unverified |= caption.bg != parent_look.bg,
                false => parent_look = caption,
            }
        }
        // The first `summary` of a closed `details` shows, unless the
        // details hides by its own attributes or is inside hidden content.
        if html && name == "summary" && len > 0 && self.stack[len - 1].closed_details {
            let grandparent_hidden = len >= 2 && self.stack[len - 2].hidden;
            let details = &mut self.stack[len - 1];
            if !details.summary_seen {
                details.summary_seen = true;
                parent_hidden = details.own || grandparent_hidden;
            }
        }
        let link = self.link_fg;
        let look = parent_look.inside(tag, own, link);
        // A link is drawn in `vlink` once visited: unreadable in either hides.
        let visited_unreadable = self
            .vlink_fg
            .is_some_and(|v| parent_look.inside(tag, own, Some(v)).unreadable());
        let bdo_rtl = name == "bdo"
            && tag
                .attr("dir")
                .is_some_and(|d| d.value.trim().eq_ignore_ascii_case("rtl"));
        self.page.unverified |= own.style.unverified || bdo_rtl;
        let option_hidden = html && name == "option" && self.unseen_option(tag);
        let closed_details = html && name == "details" && self.closed_details(tag);
        let own_hidden = own.hidden
            || has(UNSEEN, name)
            || (html && name == "dialog" && tag.attr("open").is_none())
            || option_hidden
            || look.unreadable()
            || table_look.is_some_and(|t| t.inside(tag, own, link).unreadable())
            || (html && name == "a" && tag.attr("href").is_some() && visited_unreadable);
        let hidden = own_hidden || closed_details || parent_hidden;
        if (own_hidden || closed_details) && !parent_hidden {
            self.page.dropped.hidden += 1;
        }
        let id = self.next_id;
        self.next_id += 1;
        if html
            && name == "a"
            && !hidden
            && let Some(href) = tag.attr("href")
        {
            self.end_link();
            // Copied once a link opens, reopened ones too: charged by bytes.
            self.charge(href.value.len() as u64);
            self.link = Some(Draft {
                id,
                href: href.value.clone(),
                href_cut: href.cut,
                text: String::new(),
                text_cut: false,
            });
        }
        let single = html && name == "select" && special::single_select(tag);
        let pre = self.stack.last().is_some_and(|o| o.pre) || (html && has(PRE, name));
        self.stack.push(Open {
            name: tag.name.clone(),
            id,
            ns,
            integration,
            math_text,
            hidden,
            own: own_hidden,
            pre,
            closed_details,
            summary_seen: false,
            formatting,
            blocks_at: self.page.blocks.len(),
            links_at: self.links.len(),
            draft_at: self.link.as_ref().map_or(0, |d| d.text.len()),
            look,
            single_select: single.then_some(0),
            relayout: own.style.relayout,
        });
        Ok(id)
    }

    // ---- Text ----

    fn text(&mut self, text: &str) -> Result<(), Error> {
        if self.in_title {
            self.title_text(text);
            return Ok(());
        }
        // A browser reopens formatting elements for text in the body, never
        // in foreign content or in raw text (a sheet, a script, a textarea).
        const RAW: &[&str] = &[
            "iframe", "noembed", "noframes", "noscript", "script", "style", "textarea", "xmp",
        ];
        let words = !text.chars().all(is_ws);
        if words && !self.top_is(RAW) && !self.in_template() {
            self.seen_text = true;
            self.in_body = true;
        }
        // Text a table fosters out: a parse error.
        self.page.unverified |= self.fostered_text(text);
        if !self.foreign_mode() && !self.top_is(RAW) {
            self.reconstruct()?;
        }
        // A style sheet, in HTML or `svg`, may hide what follows: this does
        // not read sheets, so it says so.
        if self.stack.last().is_some_and(|o| o.name == "style") && !text.trim().is_empty() {
            self.page.unverified = true;
        }
        if self.page.cut {
            return Ok(());
        }
        if self.hidden() || self.unseen_text() {
            self.page.dropped.hidden_chars += counted(text);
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
            if self.out + self.block.len() + c.len_utf8() + RESERVE > self.limits.max_output {
                self.page.cut = true;
                return Ok(());
            }
            let gap = self.space && !self.block.is_empty() && !self.block.ends_with('\n');
            if gap {
                self.block.push(' ');
            }
            self.block.push(c);
            if let Some(draft) = &mut self.link {
                let spaced = self.space && !draft.text.is_empty();
                if draft.text.len() + usize::from(spaced) + c.len_utf8() > MAX_LINK_TEXT {
                    draft.text_cut = true;
                } else {
                    if spaced {
                        draft.text.push(' ');
                    }
                    draft.text.push(c);
                }
            }
            self.space = false;
        }
        Ok(())
    }

    fn title_text(&mut self, text: &str) {
        for c in text.chars() {
            if invisible(c) {
                self.page.dropped.invisible += 1;
            } else if self.capture_title {
                let c = if is_ws(c) { ' ' } else { c };
                if self.page.title.len() + c.len_utf8() <= MAX_TITLE {
                    self.page.title.push(c);
                } else {
                    self.page.title_cut = true;
                }
            }
        }
    }

    /// The kind of block the open elements make.
    fn kind(&self) -> Kind {
        for open in self.stack.iter().rev().filter(|o| o.ns == Ns::Html) {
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

    /// Ends the link being read: kept, its host settled at the end, if there
    /// is room.
    fn end_link(&mut self) {
        let Some(draft) = self.link.take() else {
            return;
        };
        if self.page.cut {
            return;
        }
        if self.links.len() >= self.limits.max_links {
            self.page.dropped.links_over += 1;
            return;
        }
        let text = String::from(draft.text.trim());
        let bytes = text.len() + draft.href.len();
        if self.out + self.block.len() + RESERVE + bytes > self.limits.max_output {
            self.page.cut = true;
            return;
        }
        self.out += bytes;
        self.links.push(Pending {
            text,
            href: draft.href,
            href_cut: draft.href_cut,
            text_cut: draft.text_cut,
        });
    }

    fn finish(mut self) -> Page {
        self.flush();
        self.end_link();
        self.settle_links();
        if self.doc_hidden {
            let dropped = &mut self.page.dropped;
            dropped.hidden += 1;
            for block in self.page.blocks.drain(..) {
                dropped.hidden_chars += counted(&block.text);
            }
            self.page.links.clear();
        }
        self.page
    }
}
