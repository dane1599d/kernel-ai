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
    body(main, limits, &styles)
}

/// A style's own bold and italic, when it says.
#[derive(Clone, Copy, Default)]
struct Marks {
    bold: Option<bool>,
    italic: Option<bool>,
}

#[derive(Default)]
struct Styles {
    /// Name to its parent and its marks.
    marks: BTreeMap<String, (Option<String>, Marks)>,
    /// (list style, level from 1) to whether that level is numbered.
    ordered: BTreeMap<(String, u32), bool>,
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
                        style = tag.attr(Ns::Style, "name").map(String::from);
                        if let Some(name) = &style {
                            let parent = tag.attr(Ns::Style, "parent-style-name");
                            let entry = (parent.map(String::from), Marks::default());
                            self.marks.insert(name.clone(), entry);
                        }
                    }
                    (Ns::Style, "text-properties") => {
                        if let Some((_, marks)) = style.as_ref().and_then(|n| self.marks.get_mut(n))
                        {
                            marks.bold = tag.attr(Ns::Fo, "font-weight").map(weight);
                            marks.italic = tag
                                .attr(Ns::Fo, "font-style")
                                .map(|v| matches!(v, "italic" | "oblique"));
                        }
                    }
                    (Ns::Text, "list-style") => {
                        list = tag.attr(Ns::Style, "name").map(String::from)
                    }
                    (
                        Ns::Text,
                        kind @ ("list-level-style-number"
                        | "list-level-style-bullet"
                        | "list-level-style-image"),
                    ) => {
                        let level = tag.attr(Ns::Text, "level").and_then(|l| l.parse().ok());
                        if let (Some(name), Some(level)) = (&list, level) {
                            let ordered = kind == "list-level-style-number";
                            self.ordered.entry((name.clone(), level)).or_insert(ordered);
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

    /// A style's marks with its parents' behind them (a few steps up).
    fn marks_of(&self, name: &str) -> Marks {
        let mut chain: Vec<Marks> = Vec::new();
        let mut at = Some(name);
        while let Some(n) = at.filter(|_| chain.len() < 8) {
            match self.marks.get(n) {
                Some((parent, marks)) => {
                    chain.push(*marks);
                    at = parent.as_deref();
                }
                None => break,
            }
        }
        chain
            .iter()
            .rev()
            .fold(Marks::default(), |acc, m| acc.over(*m))
    }

    fn is_ordered(&self, list: Option<&str>, level: u32) -> bool {
        list.is_some_and(|l| {
            self.ordered
                .get(&(String::from(l), level))
                .copied()
                .unwrap_or(false)
        })
    }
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

/// Where a paragraph is in lists: a table cell starts afresh.
enum Scope {
    Cell,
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
                    | (Ns::Draw, "text-box")
                    | (Ns::Table, "covered-table-cell") => skip = 1,
                    (Ns::Text, "list") => {
                        let named = tag.attr(Ns::Text, "style-name").map(String::from);
                        let inherited = match scopes.last() {
                            Some(Scope::List(parent)) => parent.clone(),
                            _ => None,
                        };
                        scopes.push(Scope::List(named.or(inherited)));
                    }
                    (Ns::Text, "p" | "h") => {
                        b.begin_para()?;
                        flow = Flow { after_space: true };
                        spans.clear();
                        base = element_marks(&tag, styles);
                        let heading = (tag.local == "h").then(|| {
                            let level = tag.attr(Ns::Text, "outline-level");
                            level
                                .and_then(|l| l.parse::<u8>().ok())
                                .unwrap_or(1)
                                .clamp(1, 10)
                        });
                        let depth = scopes
                            .iter()
                            .rev()
                            .take_while(|s| matches!(s, Scope::List(_)))
                            .count();
                        let item = match (depth, scopes.last()) {
                            (d, Some(Scope::List(style))) if d > 0 => Some(Item {
                                level: (d - 1).min(255) as u8,
                                ordered: styles.is_ordered(style.as_deref(), d as u32),
                            }),
                            _ => None,
                        };
                        b.mark(heading, item);
                    }
                    (Ns::Text, "span" | "a") if b.in_para() => {
                        spans.push(element_marks(&tag, styles))
                    }
                    (Ns::Text, "s") if b.in_para() => {
                        let count = tag
                            .attr(Ns::Text, "c")
                            .and_then(|c| c.parse::<usize>().ok());
                        let (bold, italic) = marks(&spans, base);
                        // Capped: the text ceiling bounds the rest.
                        let spaces = " ".repeat(count.unwrap_or(1).min(4096));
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
                        scopes.push(Scope::Cell);
                    }
                    (Ns::Table, "table-row") => b.begin_row()?,
                    (Ns::Table, "table-cell") => {
                        b.begin_cell()?;
                        scopes.push(Scope::Cell);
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
                    (Ns::Text, "list") => {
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
