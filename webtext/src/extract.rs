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
//! raw text inside. Where a browser would move nodes (the adoption agency,
//! foster parenting) the reader keeps the element open instead: it may drop
//! text a browser shows, but never shows text a browser hides.
//!
//! Each element carries whether it is hidden, its own or from an element
//! around it, and the opacity, font size and colours its text is drawn in,
//! set when it opens.

mod foreign;
mod tree;

use alloc::rc::Rc;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;

use crate::color::{self, Paint};
use crate::names::{
    BLOCK, CLOSES_P, FORMATTING, MARKERS, PRE, RECONSTRUCT_TOO, SPECIAL, UNSEEN, VOID, heading,
};
use crate::style::{self, Font, MIN_FONT_PX, MIN_OPACITY, Style};
use crate::tokenize::{Name, Tag, Token, Tokenizer};
use crate::{Block, Error, Kind, Limits, Link, Page, links};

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
    let budget = WORK_BASE + WORK_PER_BYTE * html.len() as u64;
    let mut reader = Reader::new(limits, budget);
    let mut tokens = Tokenizer::new(html);
    while let Some(token) = tokens.next() {
        if reader.page.cut {
            // Past the output cap, still look for a hiding `body` or `html`,
            // which hides what was already read.
            if let Token::Start(tag) = &token
                && matches!(&*tag.name, "html" | "body")
            {
                reader.root_tag(tag);
            }
            continue;
        }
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

/// How an element's text is drawn: colours, opacity and font size,
/// compounded from the elements around it.
#[derive(Clone, Copy, Debug)]
struct Look {
    fg: (u8, u8, u8),
    bg: (u8, u8, u8),
    opacity: f32,
    font_px: f32,
}

/// Black 16px text on white, as a browser draws a page with no styles.
const PAGE_LOOK: Look = Look {
    fg: (0, 0, 0),
    bg: (255, 255, 255),
    opacity: 1.0,
    font_px: 16.0,
};

impl Look {
    /// Text drawn so cannot be read.
    fn unreadable(&self) -> bool {
        self.opacity <= MIN_OPACITY || self.font_px < MIN_FONT_PX || color::near(self.fg, self.bg)
    }

    /// The look inside an element with `tag`'s attributes and `style`.
    fn inside(mut self, tag: &Tag, style: &Style) -> Look {
        if let Some(opacity) = style.opacity {
            self.opacity *= opacity.clamp(0.0, 1.0);
        }
        match style.font {
            Some(Font::Px(px)) => self.font_px = px,
            Some(Font::Scale(share)) => self.font_px *= share,
            None => {}
        }
        let attr_paint = |name: &str| tag.attr(name).and_then(|a| color::parse(&a.value));
        let legacy_fg = match &*tag.name {
            "font" => attr_paint("color"),
            "body" => attr_paint("text"),
            _ => None,
        };
        if let Some(Paint::Rgb(r, g, b)) = style.color.or(legacy_fg) {
            self.fg = (r, g, b);
        }
        if let Some(Paint::Rgb(r, g, b)) = style.background.or_else(|| attr_paint("bgcolor")) {
            self.bg = (r, g, b);
        }
        self
    }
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
    /// The blocks and links read when it opened.
    blocks_at: usize,
    links_at: usize,
    look: Look,
    /// A one-line `select`: the options it has had.
    single_select: Option<u32>,
}

/// An entry on the list of active formatting elements.
enum Entry {
    Marker,
    Formatting {
        /// Shared, so reopening it allocates nothing.
        tag: Rc<Tag>,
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
    /// The host of the first `<base href>`, if it names one.
    base_host: Option<String>,
    base_seen: bool,
    /// Tree work done, and the most allowed.
    work: Cell<u64>,
    budget: u64,
}

/// An element's inline style, or one that hides when it is too long to
/// read whole.
fn tag_style(tag: &Tag) -> Style {
    match tag.attr("style") {
        Some(a) if a.cut => Style::UNREADABLE,
        Some(a) => style::read(&a.value),
        None => Style::default(),
    }
}

/// Whether a tag's own attributes hide it: `hidden`, `aria-hidden="true"`,
/// `popover` (shown only when opened), a hiding inline style (or one too
/// long to read whole), or attributes not all kept.
fn hidden_by_attrs(tag: &Tag) -> bool {
    tag.attrs_cut
        || tag.attr("hidden").is_some()
        || tag.attr("popover").is_some()
        || tag
            .attr("aria-hidden")
            .is_some_and(|a| a.value.trim().eq_ignore_ascii_case("true"))
        || tag_style(tag).hides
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
            in_title: false,
            capture_title: false,
            title_started: false,
            out: 0,
            doc_hidden: false,
            root: PAGE_LOOK,
            base_host: None,
            base_seen: false,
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

    fn hidden(&self) -> bool {
        self.stack.last().is_some_and(|o| o.hidden)
    }

    fn top_is(&self, names: &[&str]) -> bool {
        self.stack
            .last()
            .is_some_and(|o| o.ns == Ns::Html && names.contains(&&*o.name))
    }

    fn in_template(&self) -> bool {
        self.stack
            .iter()
            .any(|o| o.ns == Ns::Html && o.name == "template")
    }

    // ---- Start and end tags ----

    fn start(&mut self, tag: Tag) -> Result<(), Error> {
        self.charge(1);
        if self.foreign_for(&tag.name) {
            if !foreign::breakout(&tag) {
                return self.push_foreign(tag);
            }
            self.pop_foreign();
        }
        self.start_html(tag)
    }

    fn end(&mut self, name: &str) -> Result<(), Error> {
        self.charge(1);
        if self.stack.last().is_some_and(|o| o.ns != Ns::Html) {
            return self.end_foreign(name);
        }
        self.end_html(name);
        Ok(())
    }

    /// `html` and `body` are never pushed: a browser merges a later one into
    /// the first, so one that hides, or draws its text unreadably, hides the
    /// whole page.
    fn root_tag(&mut self, tag: &Tag) {
        let style = tag_style(tag);
        self.root = self.root.inside(tag, &style);
        self.page.unverified |= style.unverified;
        if hidden_by_attrs(tag) || self.root.unreadable() {
            self.doc_hidden = true;
        }
    }

    fn start_html(&mut self, tag: Tag) -> Result<(), Error> {
        let name = tag.name.clone();
        let name = &*name;
        match name {
            "html" | "body" => {
                self.root_tag(&tag);
                return Ok(());
            }
            "head" => return Ok(()),
            // A frameset is drawn instead of the body.
            "frameset" => {
                self.doc_hidden = true;
                return Ok(());
            }
            // A `title` is never drawn on the page; the first in the
            // document, hidden or not, is the page's.
            "title" => {
                let in_template = self.in_template();
                self.in_title = true;
                self.capture_title = !self.title_started && !in_template;
                self.title_started |= !in_template;
                return Ok(());
            }
            "base" => {
                self.base(&tag);
                return Ok(());
            }
            "link" => {
                let rel = tag.attr("rel").map_or("", |a| a.value.as_str());
                if rel
                    .split_whitespace()
                    .any(|r| r.eq_ignore_ascii_case("stylesheet"))
                {
                    self.page.unverified = true;
                }
            }
            "meta" => self.meta(&tag),
            "svg" | "math" if tag.self_closing => return Ok(()),
            "template" => {
                let mode = tag
                    .attr("shadowrootmode")
                    .map(|a| a.value.to_ascii_lowercase());
                if matches!(mode.as_deref(), Some("open" | "closed")) {
                    self.shadow_host();
                }
            }
            _ => {}
        }
        self.implied_closes(name);
        if !SPECIAL.contains(&name) || RECONSTRUCT_TOO.contains(&name) {
            self.reconstruct()?;
        }
        if BLOCK.contains(&name) {
            self.flush();
        }
        if VOID.contains(&name) {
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
        if FORMATTING.contains(&name) {
            self.noahs_ark(&tag);
            let id = self.push(&tag, ns, false, false, true)?;
            self.active.push(Entry::Formatting {
                tag: Rc::new(tag),
                id: Some(id),
            });
        } else {
            self.push(&tag, ns, false, false, false)?;
            if MARKERS.contains(&name) {
                self.active.push(Entry::Marker);
            }
        }
        Ok(())
    }

    /// What a start tag named `name` closes first: an open `p`, a heading,
    /// a list item, table parts, an option, or an earlier `a`.
    fn implied_closes(&mut self, name: &str) {
        if CLOSES_P.contains(&name) {
            self.close_p();
        }
        if heading(name).is_some()
            && self
                .stack
                .last()
                .is_some_and(|o| o.ns == Ns::Html && heading(&o.name).is_some())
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
    }

    /// The first `<base href>`: relative links are on its host.
    fn base(&mut self, tag: &Tag) {
        let Some(href) = tag.attr("href").filter(|_| !self.base_seen) else {
            return;
        };
        self.base_seen = true;
        if let Ok((_, Some(host))) = links::read(&href.value, href.cut) {
            self.base_host = Some(host);
        }
    }

    /// A refresh to elsewhere within a second: what is read may not be what
    /// is shown.
    fn meta(&mut self, tag: &Tag) {
        let refresh = tag
            .attr("http-equiv")
            .is_some_and(|a| a.value.trim().eq_ignore_ascii_case("refresh"));
        let content = tag.attr("content").map_or("", |a| a.value.trim());
        let delay: String = content.chars().take_while(char::is_ascii_digit).collect();
        if refresh && delay.parse::<u64>().is_ok_and(|s| s <= 1) {
            self.page.unverified = true;
        }
    }

    /// A declarative shadow root on the element now open: the shadow tree is
    /// drawn instead of the element's own content, so what it has shown
    /// already is taken back and it hides from here (fail-closed: the
    /// shadow tree, a template, hides too). On the body, the page hides.
    fn shadow_host(&mut self) {
        let Some(host) = self.stack.last() else {
            self.doc_hidden = true;
            return;
        };
        if host.hidden {
            return;
        }
        let (id, blocks_at, links_at) = (host.id, host.blocks_at, host.links_at);
        for block in self.page.blocks.drain(blocks_at..) {
            self.page.dropped.hidden_chars += counted(&block.text);
        }
        self.page.links.truncate(links_at);
        self.page.dropped.hidden_chars += counted(&self.block);
        self.block.clear();
        self.space = false;
        if self.link.as_ref().is_some_and(|d| d.id >= id) {
            self.link = None;
        }
        self.page.dropped.hidden += 1;
        if let Some(host) = self.stack.last_mut() {
            host.hidden = true;
            host.own = true;
        }
    }

    /// Opens `tag`'s element; its id.
    fn push(
        &mut self,
        tag: &Tag,
        ns: Ns,
        integration: bool,
        math_text: bool,
        formatting: bool,
    ) -> Result<u64, Error> {
        if self.stack.len() >= self.limits.max_depth {
            return Err(Error::TooDeep {
                max: self.limits.max_depth,
            });
        }
        self.charge(1);
        let name = &*tag.name;
        let html = ns == Ns::Html;
        let len = self.stack.len();
        let parent_look = self.stack.last().map_or(self.root, |o| o.look);
        let mut parent_hidden = self.hidden();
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
        let style = tag_style(tag);
        let look = parent_look.inside(tag, &style);
        let bdo_rtl = name == "bdo"
            && tag
                .attr("dir")
                .is_some_and(|d| d.value.trim().eq_ignore_ascii_case("rtl"));
        self.page.unverified |= style.unverified || bdo_rtl;
        let option_hidden = html && name == "option" && self.later_option(tag);
        let closed_details = html && name == "details" && tag.attr("open").is_none();
        let own = hidden_by_attrs(tag)
            || UNSEEN.contains(&name)
            || (html && name == "dialog" && tag.attr("open").is_none())
            || option_hidden
            || look.unreadable();
        let hidden = own || closed_details || parent_hidden;
        if (own || closed_details) && !parent_hidden {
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
            self.link = Some(Draft {
                id,
                href: href.value.clone(),
                href_cut: href.cut,
                text: String::new(),
                text_cut: false,
            });
        }
        let single = html
            && name == "select"
            && tag.attr("multiple").is_none()
            && tag
                .attr("size")
                .is_none_or(|s| s.value.trim().parse::<u32>().is_ok_and(|n| n <= 1));
        let pre = self.stack.last().is_some_and(|o| o.pre) || (html && PRE.contains(&name));
        self.stack.push(Open {
            name: tag.name.clone(),
            id,
            ns,
            integration,
            math_text,
            hidden,
            own,
            pre,
            closed_details,
            summary_seen: false,
            formatting,
            blocks_at: self.page.blocks.len(),
            links_at: self.page.links.len(),
            look,
            single_select: single.then_some(0),
        });
        Ok(id)
    }

    /// Whether an `option` is one a one-line `select` does not draw: any but
    /// its first, unless `selected`. Counts it.
    fn later_option(&mut self, tag: &Tag) -> bool {
        let select = self
            .stack
            .iter()
            .rposition(|o| !(o.ns == Ns::Html && o.name == "optgroup"))
            .filter(|&i| self.stack[i].ns == Ns::Html && self.stack[i].name == "select");
        let Some(count) = select.and_then(|i| self.stack[i].single_select.as_mut()) else {
            return false;
        };
        *count += 1;
        *count > 1 && tag.attr("selected").is_none()
    }

    // ---- Text ----

    fn text(&mut self, text: &str) -> Result<(), Error> {
        if self.in_title {
            self.title_text(text);
            return Ok(());
        }
        if !self.foreign_mode() {
            self.reconstruct()?;
        }
        if self.top_is(&["style"]) && style_rules_hide(text) {
            self.page.unverified = true;
        }
        // Text straight in a `select` is not drawn; only its options are.
        if self.hidden() || self.top_is(&["select", "optgroup"]) {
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

    /// Ends the link being read, keeping it if its `href` reads and there is
    /// room.
    fn end_link(&mut self) {
        let Some(draft) = self.link.take() else {
            return;
        };
        if self.page.links.len() >= self.limits.max_links {
            self.page.dropped.links_over += 1;
            return;
        }
        let Ok((href, host)) = links::read(&draft.href, draft.href_cut) else {
            self.page.dropped.links_refused += 1;
            return;
        };
        let host = host.or_else(|| self.base_host.clone());
        let text = String::from(draft.text.trim());
        let bytes = text.len() + href.len() + host.as_ref().map_or(0, String::len);
        if self.out + self.block.len() + RESERVE + bytes > self.limits.max_output {
            self.page.cut = true;
            return;
        }
        self.out += bytes;
        self.page.links.push(Link {
            text,
            href,
            host,
            cut: draft.text_cut,
        });
    }

    fn finish(mut self) -> Page {
        self.flush();
        self.end_link();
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

/// Whether a `<style>` sheet's text holds a rule whose declarations hide.
fn style_rules_hide(sheet: &str) -> bool {
    sheet
        .split('{')
        .skip(1)
        .any(|rule| style::hides(rule.split('}').next().unwrap_or("")))
}
