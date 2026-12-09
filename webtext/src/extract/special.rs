//! Tags with rules of their own: the root (`html`, `body`, `frameset`), the
//! title, `base`, `link`, `meta`, declarative shadow hosts, selects and
//! their options, exclusive accordions; and the
//! links' hosts, settled at the end against the document's first `<base>`.

use super::look::Look;
use super::{Ns, Reader, counted};
use crate::Link;
use crate::color::Paint;
use crate::links::{self, Scheme};
use crate::names::TABLE_SCOPE;
use crate::tokenize::Tag;
use alloc::string::String;

/// Whether a `select` draws one line: no `multiple`, and no `size` over 1.
pub(super) fn single_select(tag: &Tag) -> bool {
    tag.attr("multiple").is_none() && tag.attr("size").is_none_or(|s| list_size(&s.value) <= 1)
}

/// A `size` as a browser reads it: leading digits after whitespace and a
/// `+`; anything else, or too large, is 1.
fn list_size(value: &str) -> u32 {
    let value = value.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let value = value.strip_prefix('+').unwrap_or(value);
    let mut digits = value.bytes().take_while(u8::is_ascii_digit);
    digits
        .try_fold(0u32, |n, d| {
            n.checked_mul(10)?.checked_add(u32::from(d - b'0'))
        })
        .filter(|_| value.starts_with(|c: char| c.is_ascii_digit()))
        .unwrap_or(1)
}

impl Reader<'_> {
    /// A start tag handled here in full: whether it is.
    pub(super) fn special_start(&mut self, tag: &Tag) -> bool {
        match &*tag.name {
            "html" | "body" => self.root_tag(tag),
            "head" => {}
            // A frameset is drawn instead of the body.
            "frameset" => self.doc_hidden = true,
            // A `title` is never drawn on the page; the first in the
            // document, hidden or not, is the page's.
            "title" => {
                let in_template = self.in_template();
                self.in_title = true;
                self.capture_title = !self.title_started && !in_template;
                self.title_started |= !in_template;
            }
            "base" => self.base_tag(tag),
            // A tag past the attribute cap may hold what decides it: a cut
            // `link` or `meta` may be a sheet or a refresh.
            "link" | "meta" if tag.attrs_cut => {
                self.page.unverified = true;
                return false;
            }
            "svg" | "math" if tag.self_closing => {}
            "link" => {
                let rel = tag.attr("rel").map_or("", |a| a.value.as_str());
                if rel
                    .split_whitespace()
                    .any(|r| r.eq_ignore_ascii_case("stylesheet"))
                {
                    self.page.unverified = true;
                }
                return false;
            }
            "meta" => {
                self.meta(tag);
                return false;
            }
            "template" => {
                let mode = tag
                    .attr("shadowrootmode")
                    .map(|a| a.value.to_ascii_lowercase());
                // A cut template may be a shadow root: taken as one.
                if tag.attrs_cut || matches!(mode.as_deref(), Some("open" | "closed")) {
                    self.shadow_host();
                }
                return false;
            }
            _ => return false,
        }
        true
    }

    /// `html` and `body` are never pushed: a browser merges a later one into
    /// the first, so one that hides, or draws its text unreadably, hides the
    /// whole page. One that changes how text is drawn after text was read
    /// leaves that text's look unknown: the page is unverified.
    pub(super) fn root_tag(&mut self, tag: &Tag) {
        let own = self.own(tag);
        let before = self.root;
        self.root = self.root.inside(tag, &own, None);
        // rem sizes follow the root's font size, which this does not track.
        self.page.unverified |= own.style.unverified || own.style.font.is_some();
        let links_before = (self.link_fg, self.vlink_fg);
        // The first body's `link` and `vlink` stand, each set once; a body
        // in a template is no document's.
        if &*tag.name == "body" && !self.in_template() {
            let colour =
                |name: &str| match tag.attr(name).and_then(|a| crate::color::legacy(&a.value)) {
                    Some(Paint::Rgb(r, g, b)) => Some((r, g, b)),
                    _ => None,
                };
            self.link_fg = self.link_fg.or_else(|| colour("link"));
            self.vlink_fg = self.vlink_fg.or_else(|| colour("vlink"));
        }
        // A second `html` or `body` is merged into the first; where it
        // would change the look, which wins is not read here.
        let again = match &*tag.name {
            "html" => core::mem::replace(&mut self.seen_html, true),
            _ => core::mem::replace(&mut self.seen_body, true),
        };
        // A look set after text was read, or while elements are open, is
        // not the look that text or those elements were judged by.
        let changed = before.fg != self.root.fg
            || before.bg != self.root.bg
            || before.opacity != self.root.opacity
            || before.font_px != self.root.font_px
            || before.scale != self.root.scale
            || links_before != (self.link_fg, self.vlink_fg);
        if changed && (again || self.seen_text || !self.stack.is_empty()) {
            self.page.unverified = true;
        }
        if own.hidden || self.root.unreadable() {
            self.doc_hidden = true;
        }
    }

    /// The first `<base href>` outside a template sets every relative link's
    /// host, those before it too.
    fn base_tag(&mut self, tag: &Tag) {
        if self.base.is_some() || self.in_template() {
            return;
        }
        if let Some(href) = tag.attr("href") {
            self.base = Some((href.value.clone(), href.cut));
        } else if tag.attrs_cut {
            // Its href may be past the cap: a base this cannot read, which
            // refuses every relative link.
            self.base = Some((String::new(), true));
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
    /// already is taken back, link text included, and it hides from here
    /// (fail-closed: the shadow tree, a template, hides too). On the body,
    /// the page hides.
    fn shadow_host(&mut self) {
        let Some(host) = self.stack.last() else {
            self.doc_hidden = true;
            return;
        };
        if host.hidden {
            return;
        }
        let (id, blocks_at, links_at, draft_at) =
            (host.id, host.blocks_at, host.links_at, host.draft_at);
        for block in self.page.blocks.drain(blocks_at..) {
            self.page.dropped.hidden_chars += counted(&block.text);
        }
        self.links.truncate(links_at);
        self.page.dropped.hidden_chars += counted(&self.block);
        self.block.clear();
        self.space = false;
        if self.link.as_ref().is_some_and(|d| d.id >= id) {
            self.link = None;
        } else if let Some(draft) = &mut self.link {
            // A link begun before the host keeps only its text from then.
            draft.text.truncate(draft_at);
        }
        self.page.dropped.hidden += 1;
        if let Some(host) = self.stack.last_mut() {
            host.hidden = true;
            host.own = true;
        }
    }

    /// Whether a `details` is closed: no `open`, or `open` in an exclusive
    /// accordion (`name`) where one is already open, which a browser closes.
    pub(super) fn closed_details(&mut self, tag: &Tag) -> bool {
        if tag.attr("open").is_none() {
            return true;
        }
        let Some(group) = tag.attr("name").map(|n| n.value.clone()) else {
            return false;
        };
        if group.is_empty() {
            return false;
        }
        self.charge(
            self.accordions
                .iter()
                .map(|n| n.len() as u64 + 1)
                .sum::<u64>()
                + 1,
        );
        if self.accordions.contains(&group) {
            return true;
        }
        self.accordions.push(group);
        false
    }

    /// Whether an `option`'s text is one a `select` does not draw: one with
    /// a `label` (the label is drawn instead), or any in a one-line select,
    /// which draws only the option chosen when it closes (fail-closed:
    /// none is kept). Counts it, wherever in the select it stands.
    pub(super) fn unseen_option(&mut self, tag: &Tag) -> bool {
        self.charge(self.stack.len() as u64);
        let labelled = tag.attr("label").is_some_and(|l| !l.value.is_empty());
        let select = self
            .stack
            .iter()
            .rposition(|o| o.ns == Ns::Html && o.name == "select");
        let Some(count) = select.and_then(|i| self.stack[i].single_select.as_mut()) else {
            return labelled;
        };
        *count += 1;
        true
    }

    /// Whether text here is not drawn though nothing around it hides: inside
    /// a `select` but in no `option`. (Text a table fosters out needs no
    /// check: a parent that draws it unreadably is hidden itself.)
    pub(super) fn unseen_text(&self) -> bool {
        self.charge(self.stack.len() as u64);
        for open in self.stack.iter().rev().filter(|o| o.ns == Ns::Html) {
            match &*open.name {
                "option" => break,
                "select" => return true,
                _ => {}
            }
        }
        false
    }

    /// The look and hiding a new element named `name` opens under. One a
    /// table fosters out (opened with a table part on top, and not one
    /// of the table's own) is drawn in the table's parent, so its look is
    /// taken from below the table; the table's own look is returned too,
    /// and the element hides if it is unreadable under either.
    pub(super) fn parent_of(&self, name: &str, html: bool) -> (Look, bool, Option<Look>) {
        const PARTS: &[&str] = &["table", "tbody", "tfoot", "thead", "tr"];
        const OWN: &[&str] = &[
            "caption", "col", "colgroup", "form", "input", "script", "style", "table", "tbody",
            "td", "template", "tfoot", "th", "thead", "tr",
        ];
        let top = self.stack.last();
        let look = top.map_or(self.root, |o| o.look);
        let hidden = self.hidden();
        let fostered = html
            && !OWN.contains(&name)
            && top.is_some_and(|o| o.ns == Ns::Html && PARTS.contains(&&*o.name));
        if !fostered {
            return (look, hidden, None);
        }
        self.charge(self.stack.len() as u64);
        let table = self
            .stack
            .iter()
            .rposition(|o| o.ns == Ns::Html && o.name == "table");
        match table {
            Some(0) => (self.root, hidden, Some(look)),
            Some(t) => {
                let parent = &self.stack[t - 1];
                (parent.look, hidden || parent.hidden, Some(look))
            }
            None => (look, hidden, None),
        }
    }

    /// Table shapes a browser builds otherwise than this keeps them open,
    /// flagged: a form in a table (popped at once), a child of a colgroup
    /// other than col, a row or cell closing a caption, a table started on
    /// a table part or closing an open `p`, and a caption drawn over the
    /// table's parent's backdrop where the table set its own.
    pub(super) fn table_shapes(&mut self, name: &str) {
        const PARTS: &[&str] = &["table", "tbody", "tfoot", "thead", "tr"];
        let top = self.stack.last().filter(|o| o.ns == Ns::Html);
        let on_part = top.is_some_and(|o| PARTS.contains(&&*o.name));
        let in_colgroup = top.is_some_and(|o| o.name == "colgroup");
        let flagged = match name {
            "form" => on_part,
            "table" => on_part || self.in_button_scope("p").is_some(),
            "tr" | "td" | "th" => self.in_scope(&["caption"], TABLE_SCOPE).is_some(),
            "caption" => {
                let table = self
                    .stack
                    .iter()
                    .rposition(|o| o.ns == Ns::Html && o.name == "table");
                table.is_some_and(|t| {
                    let below = if t == 0 {
                        self.root.bg
                    } else {
                        self.stack[t - 1].look.bg
                    };
                    self.stack[t].look.bg != below
                })
            }
            _ => false,
        };
        if flagged || (in_colgroup && name != "col") {
            self.page.unverified = true;
        }
    }

    /// Settles each link's host against the first `<base>`: a relative link
    /// is on the base's host, or the page's if the base is itself relative;
    /// under a base that is refused, a relative link is refused too.
    pub(super) fn settle_links(&mut self) {
        let base = match &self.base {
            Some((href, cut)) => links::base(href, *cut).map_err(|_| ()),
            None => Ok((Scheme::Https, None)),
        };
        let scheme = base.as_ref().map_or(Scheme::Https, |(s, _)| *s);
        for pending in core::mem::take(&mut self.links) {
            let read = |scheme| links::read(&pending.href, pending.href_cut, scheme);
            let read = match base {
                Ok(_) => read(scheme),
                // Under a base this cannot read, its scheme is unknown: a
                // link counts only if both schemes give it the same host.
                Err(()) => match (read(Scheme::Https), read(Scheme::Http)) {
                    (Ok(a), Ok(b)) if a.1.is_some() && a.1 == b.1 => Ok(a),
                    _ => Err(()),
                }
                .map_err(|_| links::Refused::Host),
            };
            let Ok((href, host)) = read else {
                self.page.dropped.links_refused += 1;
                continue;
            };
            let host = match (host, &base) {
                (Some(host), _) => Some(host),
                (None, Ok((_, base_host))) => base_host.clone(),
                (None, Err(())) => {
                    self.page.dropped.links_refused += 1;
                    continue;
                }
            };
            let bytes = host.as_ref().map_or(0, String::len);
            if self.out + bytes > self.limits.max_output {
                self.page.cut = true;
                break;
            }
            self.out += bytes;
            self.page.links.push(Link {
                text: pending.text,
                href,
                host,
                cut: pending.text_cut,
            });
        }
    }
}
