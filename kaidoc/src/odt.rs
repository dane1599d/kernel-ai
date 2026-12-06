//! `.odt`: `content.xml` through the builder. Whitespace in running text
//! collapses to one space as ODF says; `text:s`, `text:tab` and
//! `text:line-break` are the spaces, tabs and breaks that stay.

use crate::build::Builder;
use crate::xml::{Event, Ns, Reader, Tag};
use crate::{Doc, Error, Item, Limits, Parts};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

const CONTENT: &str = "content.xml";

pub(crate) fn read<P: Parts + ?Sized>(parts: &P, limits: &Limits) -> Result<Doc, Error> {
    if let Some(kind) = parts.part("mimetype") {
        if kind.len() > limits.max_part {
            return Err(Error::TooBig("part"));
        }
        let kind = core::str::from_utf8(kind)
            .map_err(|_| Error::BadUtf8)?
            .trim();
        if !matches!(
            kind,
            "application/vnd.oasis.opendocument.text"
                | "application/vnd.oasis.opendocument.text-template"
        ) {
            return Err(Error::Unsupported("not a text document"));
        }
    }
    let main = parts.part(CONTENT).ok_or(Error::Missing(CONTENT))?;
    let mut styles = Styles::default();
    if let Some(bytes) = parts.part("styles.xml") {
        styles.collect(bytes, limits)?;
    }
    styles.collect(main, limits)?;
    styles.resolve();
    body(main, limits, &styles)
}

/// A style's own bold and italic, when it says.
#[derive(Clone, Copy, Default)]
struct Marks {
    bold: Option<bool>,
    italic: Option<bool>,
}

impl Marks {
    /// `self` with whatever `top` says on top.
    fn over(self, top: Marks) -> Marks {
        Marks {
            bold: top.bold.or(self.bold),
            italic: top.italic.or(self.italic),
        }
    }
}

/// The longest style name kept. A longer one is read as no name, so no name
/// is copied or compared at a cost the file chooses.
const MAX_NAME: usize = 256;

fn name_of<'a>(tag: &'a Tag, ns: Ns, local: &str) -> Option<&'a str> {
    tag.attr(ns, local).filter(|n| n.len() <= MAX_NAME)
}

/// A number written in digits, saturating: too large is the largest, not
/// none. `None` for anything else.
fn count(value: &str) -> Option<u64> {
    let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| value.parse().unwrap_or(u64::MAX))
}

struct Style {
    parent: Option<String>,
    own: Marks,
    /// Its own with its parents' behind them, once [`Styles::resolve`] ran.
    marks: Marks,
}

/// The levels 1 to 10 of a list style: which it names, which are numbered.
#[derive(Clone, Copy, Default)]
struct Levels {
    seen: u16,
    numbered: u16,
}

#[derive(Default)]
struct Styles {
    styles: BTreeMap<String, Style>,
    lists: BTreeMap<String, Levels>,
}

/// `fo:font-weight`: bold from `bold` or 600 up.
fn weight(value: &str) -> bool {
    value == "bold" || value.parse::<u32>().is_ok_and(|w| w >= 600)
}

impl Styles {
    /// The styles in one part: text and paragraph styles' marks, and which
    /// levels of each list style are numbered.
    fn collect(&mut self, bytes: &[u8], limits: &Limits) -> Result<(), Error> {
        let mut xml = Reader::new(bytes, *limits)?;
        let mut style: Option<String> = None;
        let mut list: Option<String> = None;
        while let Some(event) = xml.event()? {
            match event {
                Event::Start(tag) => match (tag.ns, tag.local) {
                    (Ns::Style, "style") => {
                        style = name_of(&tag, Ns::Style, "name").map(String::from);
                        if let Some(name) = &style {
                            let parent = name_of(&tag, Ns::Style, "parent-style-name");
                            let entry = Style {
                                parent: parent.map(String::from),
                                own: Marks::default(),
                                marks: Marks::default(),
                            };
                            self.styles.insert(name.clone(), entry);
                        }
                    }
                    (Ns::Style, "text-properties") => {
                        if let Some(entry) = style.as_ref().and_then(|n| self.styles.get_mut(n)) {
                            entry.own.bold = tag.attr(Ns::Fo, "font-weight").map(weight);
                            entry.own.italic = tag
                                .attr(Ns::Fo, "font-style")
                                .map(|v| matches!(v, "italic" | "oblique"));
                        }
                    }
                    (Ns::Text, "list-style") => {
                        list = name_of(&tag, Ns::Style, "name").map(String::from)
                    }
                    (
                        Ns::Text,
                        kind @ ("list-level-style-number"
                        | "list-level-style-bullet"
                        | "list-level-style-image"),
                    ) => {
                        let level = tag.attr(Ns::Text, "level").and_then(count);
                        if let (Some(name), Some(level @ 1..=10)) = (&list, level) {
                            let bit = 1u16 << (level - 1);
                            if !self.lists.contains_key(name) {
                                self.lists.insert(name.clone(), Levels::default());
                            }
                            if let Some(levels) = self.lists.get_mut(name) {
                                // The first word on a level stands.
                                if levels.seen & bit == 0 {
                                    levels.seen |= bit;
                                    if kind == "list-level-style-number" {
                                        levels.numbered |= bit;
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                },
                Event::End(Ns::Style, "style") => style = None,
                Event::End(Ns::Text, "list-style") => list = None,
                _ => {}
            }
        }
        Ok(())
    }

    /// Every style's marks with its parents' behind them (a few steps up),
    /// once, so an element costs one lookup.
    fn resolve(&mut self) {
        let resolved: Vec<Marks> = self
            .styles
            .values()
            .map(|first| {
                let mut chain = alloc::vec![first.own];
                let mut at = first.parent.as_deref();
                while let Some(parent) = at.filter(|_| chain.len() < 8) {
                    match self.styles.get(parent) {
                        Some(next) => {
                            chain.push(next.own);
                            at = next.parent.as_deref();
                        }
                        None => break,
                    }
                }
                chain
                    .iter()
                    .rev()
                    .fold(Marks::default(), |acc, m| acc.over(*m))
            })
            .collect();
        for (style, marks) in self.styles.values_mut().zip(resolved) {
            style.marks = marks;
        }
    }

    fn marks_of(&self, name: &str) -> Marks {
        self.styles.get(name).map(|s| s.marks).unwrap_or_default()
    }

    fn is_ordered(&self, list: Option<&str>, level: usize) -> bool {
        let levels = list.and_then(|l| self.lists.get(l));
        match (levels, level) {
            (Some(levels), 1..=10) => levels.numbered & (1u16 << (level - 1)) != 0,
            _ => false,
        }
    }
}

/// Where a paragraph is in lists: a table cell starts afresh.
enum Scope {
    /// A table or a list header: paragraphs in it are not list items.
    Barrier,
    /// A list, with its style name (its parent list's when it has none).
    List(Option<String>),
}

/// ODF whitespace: a run of spaces, tabs and line ends is one space.
struct Flow {
    after_space: bool,
}

fn element_marks(tag: &Tag, styles: &Styles) -> Marks {
    let name = tag.attr(Ns::Text, "style-name");
    name.map(|n| styles.marks_of(n)).unwrap_or_default()
}

fn body(bytes: &[u8], limits: &Limits, styles: &Styles) -> Result<Doc, Error> {
    let mut xml = Reader::new(bytes, *limits)?;
    let mut b = Builder::new(limits);
    let mut skip = 0usize;
    let mut first = true;
    let mut scopes: Vec<Scope> = Vec::new();
    let mut spans: Vec<Marks> = Vec::new();
    let mut flow = Flow { after_space: true };
    let mut base = Marks::default();
    while let Some(event) = xml.event()? {
        let marks = |spans: &[Marks], base: Marks| {
            let m = spans.iter().fold(base, |acc, s| acc.over(*s));
            (m.bold.unwrap_or(false), m.italic.unwrap_or(false))
        };
        match event {
            Event::Start(tag) => {
                if first {
                    first = false;
                    if (tag.ns, tag.local) != (Ns::Office, "document-content") {
                        return Err(Error::Malformed(
                            "the root element is not office:document-content",
                        ));
                    }
                }
                if skip > 0 {
                    skip += 1;
                    continue;
                }
                match (tag.ns, tag.local) {
                    (
                        Ns::Office,
                        "spreadsheet" | "presentation" | "drawing" | "chart" | "image",
                    ) => {
                        return Err(Error::Unsupported("not a text document"));
                    }
                    (Ns::Text, "note" | "tracked-changes")
                    | (Ns::Office, "annotation")
                    | (Ns::Draw, _)
                    | (Ns::Table, "covered-table-cell") => skip = 1,
                    (Ns::Text, "list-header") => scopes.push(Scope::Barrier),
                    (Ns::Text, "list") => {
                        // Its own style, else its parent list's: copied once, here.
                        let style = match name_of(&tag, Ns::Text, "style-name") {
                            Some(named) => Some(String::from(named)),
                            None => match scopes.last() {
                                Some(Scope::List(parent)) => parent.clone(),
                                _ => None,
                            },
                        };
                        scopes.push(Scope::List(style));
                    }
                    (Ns::Text, "p" | "h") => {
                        b.begin_para()?;
                        flow = Flow { after_space: true };
                        spans.clear();
                        base = element_marks(&tag, styles);
                        let heading = (tag.local == "h").then(|| {
                            let level = tag.attr(Ns::Text, "outline-level");
                            level.and_then(count).unwrap_or(1).clamp(1, 10) as u8
                        });
                        let depth = scopes
                            .iter()
                            .rev()
                            .take_while(|s| matches!(s, Scope::List(_)))
                            .count();
                        let item = match (depth, scopes.last()) {
                            (d, Some(Scope::List(style))) if d > 0 => Some(Item {
                                level: (d - 1).min(255) as u8,
                                ordered: styles.is_ordered(style.as_deref(), d),
                            }),
                            _ => None,
                        };
                        b.mark(heading, item);
                    }
                    (Ns::Text, "span" | "a") if b.in_para() => {
                        spans.push(element_marks(&tag, styles))
                    }
                    (Ns::Text, "s") if b.in_para() => {
                        let spaces = tag.attr(Ns::Text, "c").and_then(count).unwrap_or(1);
                        let (bold, italic) = marks(&spans, base);
                        // Capped: the text ceiling bounds the rest.
                        let spaces = " ".repeat(spaces.min(4096) as usize);
                        b.text(&spaces, bold, italic)?;
                        flow.after_space = false;
                    }
                    (Ns::Text, "tab" | "line-break") if b.in_para() => {
                        let (bold, italic) = marks(&spans, base);
                        b.text(if tag.local == "tab" { "\t" } else { "\n" }, bold, italic)?;
                        flow.after_space = false;
                    }
                    (Ns::Table, "table") => {
                        b.begin_table()?;
                        scopes.push(Scope::Barrier);
                    }
                    (Ns::Table, "table-row") => b.begin_row()?,
                    (Ns::Table, "table-cell") => {
                        b.begin_cell()?;
                        scopes.push(Scope::Barrier);
                    }
                    _ => {}
                }
            }
            Event::End(ns, local) => {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                match (ns, local) {
                    (Ns::Text, "list" | "list-header") => {
                        scopes.pop();
                    }
                    (Ns::Text, "p" | "h") => b.end_para()?,
                    (Ns::Text, "span" | "a") => {
                        spans.pop();
                    }
                    (Ns::Table, "table") => {
                        scopes.pop();
                        b.end_table()?;
                    }
                    (Ns::Table, "table-row") => b.end_row()?,
                    (Ns::Table, "table-cell") => {
                        scopes.pop();
                        b.end_cell()?;
                    }
                    _ => {}
                }
            }
            Event::Text(text) => {
                if skip == 0 && b.in_para() {
                    let (bold, italic) = marks(&spans, base);
                    let mut run = String::with_capacity(text.len());
                    for c in text.chars() {
                        if matches!(c, ' ' | '\t' | '\r' | '\n') {
                            if !flow.after_space {
                                run.push(' ');
                            }
                            flow.after_space = true;
                        } else {
                            run.push(c);
                            flow.after_space = false;
                        }
                    }
                    b.text(&run, bold, italic)?;
                }
            }
        }
    }
    if first {
        return Err(Error::Truncated);
    }
    b.finish()
}
