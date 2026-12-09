//! `svg` and `math` content, as the tree builder reads it: a start tag
//! inside is a foreign element unless it is a breakout tag, which closes the
//! foreign elements back to HTML first; at an integration point HTML is read
//! again; and no tag inside switches the tokenizer to raw text, so `</svg>`
//! inside an svg `<style>` still ends the svg, as a browser reads it.

use super::{Ns, Reader};
use crate::Error;
use crate::names::{BREAKOUT, has};
use crate::tokenize::Tag;

/// Whether `tag` breaks out of foreign content: one of [`BREAKOUT`], or a
/// `font` with `color`, `face` or `size`.
pub(super) fn breakout(tag: &Tag) -> bool {
    has(BREAKOUT, &tag.name)
        || (tag.name == "font"
            && ["color", "face", "size"]
                .iter()
                .any(|a| tag.attr(a).is_some()))
}

impl Reader<'_> {
    /// Whether a start tag named `name` is read as foreign content: the
    /// current element is an `svg` or `math` one and no integration point
    /// for it.
    pub(super) fn foreign_for(&self, name: &str) -> bool {
        let Some(top) = self.stack.last() else {
            return false;
        };
        let math_text = top.math_text && !matches!(name, "mglyph" | "malignmark");
        top.ns != Ns::Html && !top.integration && !math_text
    }

    /// Whether the next tag may not switch the tokenizer's mode.
    pub(super) fn foreign_mode(&self) -> bool {
        self.stack
            .last()
            .is_some_and(|o| o.ns != Ns::Html && !o.integration && !o.math_text)
    }

    /// Whether `<![CDATA[` starts text: the current element is foreign.
    pub(super) fn cdata(&self) -> bool {
        self.stack.last().is_some_and(|o| o.ns != Ns::Html)
    }

    /// Closes foreign elements back to an HTML one or an integration point.
    pub(super) fn pop_foreign(&mut self) {
        while self
            .stack
            .last()
            .is_some_and(|o| o.ns != Ns::Html && !o.integration && !o.math_text)
        {
            self.pop();
        }
    }

    /// A foreign element, in its parent's namespace: inside `svg`, an `svg`
    /// one, and inside `math` a `math` one, an `svg` tag too, but for an
    /// `svg` directly in an `annotation-xml`, which opens SVG. A
    /// self-closing one opens nothing.
    pub(super) fn push_foreign(&mut self, tag: Tag) -> Result<(), Error> {
        let parent = self.stack.last().map_or(Ns::Html, |o| o.ns);
        let in_annotation = self
            .stack
            .last()
            .is_some_and(|o| o.ns == Ns::Math && o.name == "annotation-xml");
        let ns = match &*tag.name {
            "svg" if in_annotation => Ns::Svg,
            _ => parent,
        };
        if tag.self_closing {
            return Ok(());
        }
        let name = &*tag.name;
        let html_encoding = tag.attr("encoding").is_some_and(|e| {
            let e = e.value.trim();
            e.eq_ignore_ascii_case("text/html") || e.eq_ignore_ascii_case("application/xhtml+xml")
        });
        let integration = match ns {
            Ns::Svg => matches!(name, "foreignobject" | "desc" | "title"),
            Ns::Math => name == "annotation-xml" && html_encoding,
            Ns::Html => false,
        };
        let math_text = ns == Ns::Math && matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext");
        let own = self.own(&tag);
        self.push(&tag, &own, ns, integration, math_text, false)?;
        Ok(())
    }

    /// An end tag while the current element is foreign: `</br>` and `</p>`
    /// close back to HTML first; any other closes the nearest foreign
    /// element of its name, or, once the walk down reaches an HTML element,
    /// is read as HTML.
    pub(super) fn end_foreign(&mut self, name: &str) -> Result<(), Error> {
        // A breakout, or an end tag not for the current element: parse
        // errors.
        if matches!(name, "br" | "p") {
            self.page.unverified = true;
            self.pop_foreign();
            self.end_html(name);
            return Ok(());
        }
        self.page.unverified |= self.stack.last().is_some_and(|o| o.name != name);
        for i in (0..self.stack.len()).rev() {
            self.charge(1);
            if self.stack[i].ns == Ns::Html {
                self.end_html(name);
                return Ok(());
            }
            if self.stack[i].name == name {
                self.pop_to(i);
                return Ok(());
            }
        }
        Ok(())
    }
}
