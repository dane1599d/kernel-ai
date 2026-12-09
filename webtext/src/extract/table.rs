//! Tables, as the tree builder reads them: the closes a start tag implies
//! (an open `p`, a heading, a list item, cells, rows, a caption, an option),
//! stray table parts outside a table (ignored), elements and text a table
//! fosters out to its parent, table shapes built otherwise than they are
//! kept here (flagged), and the quirks-mode table, which takes the body's
//! colour and a medium font. A start tag the standard calls a parse error
//! here sets [`crate::Page::unverified`].

use super::look::{Look, PAGE_LOOK};
use super::{Ns, Reader};
use crate::doctype::Mode;
use crate::names::{CLOSES_P, IMPLIED, SCOPE, TABLE_PARTS, TABLE_SCOPE, has, heading};

/// Whether the document is in quirks mode, where a table takes the body's
/// colour and a medium font, and does not close an open `p`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Quirks {
    /// No quirks, or limited quirks: tables inherit as anything else.
    No,
    /// No doctype before the first tag or text, or one the standard maps
    /// to quirks mode.
    Yes,
}

impl Quirks {
    /// The mode a tokenizer's leading doctype sets.
    pub(super) fn of(doctype: Option<Mode>) -> Quirks {
        match doctype {
            None | Some(Mode::Quirks) => Quirks::Yes,
            Some(Mode::NoQuirks | Mode::LimitedQuirks) => Quirks::No,
        }
    }
}

/// Table parts on which a start tag that is not one of the table's own is
/// fostered out.
const PARTS: &[&str] = &["table", "tbody", "tfoot", "thead", "tr"];

impl Reader<'_> {
    /// Whether a table part's start tag stands where a browser ignores it:
    /// no `table` in table scope, and no template.
    pub(super) fn stray_part(&self, name: &str) -> bool {
        has(TABLE_PARTS, name) && self.in_scope(&["table", "template"], TABLE_SCOPE).is_none()
    }

    /// Whether the elements open above the nearest `select` are only
    /// options and option groups: a start tag there is read by the select's
    /// rules.
    pub(super) fn in_select(&self) -> bool {
        for open in self.stack.iter().rev() {
            self.charge(1);
            match (open.ns, &*open.name) {
                (Ns::Html, "option" | "optgroup") => {}
                (Ns::Html, "select") => return true,
                _ => return false,
            }
        }
        false
    }

    /// Closes elements back to the nearest of `context` in table scope,
    /// as a browser clears the stack back to a table, body or row context:
    /// a fostered element left open is closed so.
    fn table_context(&mut self, context: &[&str]) {
        if let Some(at) = self.in_scope(context, TABLE_SCOPE) {
            self.pop_to(at + 1);
        }
    }

    /// Closes an open caption, as a table part's start tag inside one does:
    /// the formatting list is cleared to its marker.
    fn close_caption(&mut self) {
        if let Some(at) = self.in_scope(&["caption"], TABLE_SCOPE) {
            self.close_at(at, &[]);
        }
    }

    /// Pops the implied elements on top of the stack ([`IMPLIED`]) but those
    /// in `except`, as "generate implied end tags" does.
    pub(super) fn generate_implied(&mut self, except: &[&str]) {
        while self.stack.last().is_some_and(|o| {
            o.ns == Ns::Html && has(IMPLIED, &o.name) && !except.contains(&&*o.name)
        }) {
            self.pop();
        }
    }

    /// What a start tag named `name` closes first: an open `p`, a heading,
    /// a list item, a caption, cells, rows, ruby parts, an option, or an
    /// earlier `a`. The parse errors among them are flagged, but none
    /// inside a template, whose content is no page's.
    pub(super) fn implied_closes(&mut self, name: &str) {
        let template = self.in_template();
        let flagged = self.page.unverified;
        self.implied(name);
        if template {
            self.page.unverified = flagged;
        }
    }

    fn implied(&mut self, name: &str) {
        self.table_shapes(name);
        // A table closes an open `p`, but in quirks mode.
        if has(CLOSES_P, name) || (name == "table" && self.quirks == Quirks::No) {
            self.close_p();
        }
        if heading(name).is_some()
            && self
                .stack
                .last()
                .is_some_and(|o| o.ns == Ns::Html && heading(&o.name).is_some())
        {
            self.page.unverified = true;
            self.pop();
        }
        match name {
            "li" => self.close_list_item(&["li"]),
            "dd" | "dt" => self.close_list_item(&["dd", "dt"]),
            "td" | "th" => {
                self.close_caption();
                self.close_in_table_scope(&["td", "th"]);
                self.table_context(&["tr", "tbody", "thead", "tfoot", "table"]);
                // A cell outside a row: a browser makes the row, a parse
                // error (in a template, see above).
                self.page.unverified |= !self.top_is(&["tr"]);
            }
            "tr" => {
                self.close_caption();
                self.close_in_table_scope(&["td", "th"]);
                self.close_in_table_scope(&["tr"]);
                self.table_context(&["tbody", "thead", "tfoot", "table"]);
            }
            // In a column group, a column is its own.
            "col" if self.top_is(&["colgroup"]) => {}
            "tbody" | "thead" | "tfoot" | "caption" | "colgroup" | "col" => {
                self.close_caption();
                self.close_in_table_scope(&["td", "th"]);
                self.close_in_table_scope(&["tr"]);
                self.close_in_table_scope(&["tbody", "thead", "tfoot"]);
                self.table_context(&["table"]);
            }
            "option" if self.top_is(&["option"]) => self.pop(),
            "optgroup" => {
                if self.top_is(&["option"]) {
                    self.pop();
                }
                // Outside a select, a browser pops only an option.
                if self.top_is(&["optgroup"])
                    && self.in_scope(&["select"], crate::names::SCOPE).is_some()
                {
                    self.pop();
                }
            }
            // Ruby parts close the implied elements in a ruby, `rp` and `rt`
            // but an `rtc`; then the current one must be the ruby (or rtc).
            "rb" | "rtc" | "rp" | "rt" => {
                let keep: &[&str] = if matches!(name, "rp" | "rt") {
                    &["rtc"]
                } else {
                    &[]
                };
                if self.in_scope(&["ruby"], SCOPE).is_some() {
                    self.generate_implied(keep);
                }
                let parent: &[&str] = if keep.is_empty() {
                    &["ruby"]
                } else {
                    &["ruby", "rtc"]
                };
                self.page.unverified |= !self.top_is(parent);
            }
            "a" => self.close_open_a(),
            _ => {}
        }
    }

    /// The look and hiding a new element named `name` opens under. One a
    /// table fosters out (opened with a table part on top, and not one
    /// of the table's own) is drawn in the table's parent, so its look is
    /// taken from below the table; the table's own look is returned too,
    /// and the element hides if it is unreadable under either.
    pub(super) fn parent_of(&self, name: &str, html: bool) -> (Look, bool, Option<Look>) {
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

    /// Whether text here is fostered out of a table, a parse error: it
    /// stands on a table part, or in a column group.
    pub(super) fn fostered_text(&self, text: &str) -> bool {
        !text.chars().all(super::is_ws)
            && self.stack.last().is_some_and(|o| {
                o.ns == Ns::Html && (PARTS.contains(&&*o.name) || o.name == "colgroup")
            })
    }

    /// The look a `table` opens under in quirks mode, where a browser gives
    /// it the body's colour and a medium font, from `parent`, the look it
    /// would inherit otherwise.
    pub(super) fn quirks_table(&self, parent: Look) -> Look {
        Look {
            fg: self.root.fg,
            font_px: PAGE_LOOK.font_px,
            ..parent
        }
    }

    /// Table shapes a browser builds otherwise than this keeps them open,
    /// flagged: a form in a table (popped at once), a child of a colgroup
    /// other than col, a row or cell closing a caption, a table started on
    /// a table part or closing an open `p`, and a caption drawn over the
    /// table's parent's backdrop where the table set its own.
    pub(super) fn table_shapes(&mut self, name: &str) {
        let top = self.stack.last().filter(|o| o.ns == Ns::Html);
        let on_part = top.is_some_and(|o| PARTS.contains(&&*o.name));
        let in_colgroup = top.is_some_and(|o| o.name == "colgroup");
        // In a column group, what the table reads as its own closes it.
        const COLGROUP_OK: &[&str] = &[
            "caption", "col", "colgroup", "script", "style", "tbody", "td", "template", "tfoot",
            "th", "thead", "tr",
        ];
        let flagged = match name {
            "form" => on_part,
            "table" => on_part,
            "caption" => {
                self.charge(self.stack.len() as u64);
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
        if flagged || (in_colgroup && !COLGROUP_OK.contains(&name)) {
            self.page.unverified = true;
        }
    }
}
