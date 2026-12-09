//! Tags with rules of their own: the root (`html`, `body`, `frameset`), the
//! title, `base`, `link`, `meta`, declarative shadow hosts, selects and
//! their options, exclusive accordions; and the
//! links' hosts, settled at the end against the document's first `<base>`.

use super::{Ns, Reader, counted};
use crate::Link;
use crate::links::{self, Scheme};
use crate::tokenize::Tag;
use alloc::string::String;

/// Whether a `select` draws one line: no `multiple`, and no `size` over 1.
pub(super) fn single_select(tag: &Tag) -> bool {
    tag.attr("multiple").is_none()
        && tag
            .attr("size")
            .is_none_or(|s| s.value.trim().parse::<u32>().is_ok_and(|n| n <= 1))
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
                if matches!(mode.as_deref(), Some("open" | "closed")) {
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
        self.root = self.root.inside(tag, &own);
        self.page.unverified |= own.style.unverified;
        let read_already = !self.page.blocks.is_empty() || !self.block.is_empty();
        let changed = before.fg != self.root.fg
            || before.bg != self.root.bg
            || before.opacity != self.root.opacity
            || before.font_px != self.root.font_px;
        if read_already && changed {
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
        self.charge(self.accordions.len() as u64);
        if self.accordions.contains(&group) {
            return true;
        }
        self.accordions.push(group);
        false
    }

    /// Whether an `option` is one a `select` does not draw: one with a
    /// `label` (the label is drawn instead of its text), or in a one-line
    /// select any but its first, unless `selected`. Counts it, wherever in
    /// the select it stands.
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
        labelled || (*count > 1 && tag.attr("selected").is_none())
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
            let Ok((href, host)) = links::read(&pending.href, pending.href_cut, scheme) else {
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
