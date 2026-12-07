//! `.docx`: `word/document.xml` through the builder, with the numbering and
//! style parts read first for what a paragraph's number and style mean.

use crate::build::Builder;
use crate::xml::{Event, Ns, Reader, Tag};
use crate::{Doc, Error, Item, Limits, Parts};
use alloc::collections::BTreeMap;
use alloc::string::String;

const DOCUMENT: &str = "word/document.xml";

pub(crate) fn read<P: Parts + ?Sized>(parts: &P, limits: &Limits) -> Result<Doc, Error> {
    let main = parts.part(DOCUMENT).ok_or(Error::Missing(DOCUMENT))?;
    let numbering = match parts.part("word/numbering.xml") {
        Some(bytes) => Numbering::read(bytes, limits)?,
        None => Numbering::default(),
    };
    let styles = match parts.part("word/styles.xml") {
        Some(bytes) => Styles::read(bytes, limits)?,
        None => Styles::default(),
    };
    body(main, limits, &numbering, &styles)
}

/// A `w:val` that is on: absent means on, `0`, `false` and `off` mean off.
fn on(tag: &Tag) -> bool {
    !matches!(tag.attr(Ns::Word, "val"), Some("0" | "false" | "off"))
}

fn num(tag: &Tag, local: &str) -> Option<u32> {
    tag.attr(Ns::Word, local)?.parse().ok()
}

/// A level or count in digits, saturating: too large is the largest.
fn wide(tag: &Tag, local: &str) -> Option<u32> {
    let value = tag.attr(Ns::Word, local)?;
    let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
    digits.then(|| value.parse().unwrap_or(u32::MAX))
}

/// The longest style id kept; a longer one names nothing.
const MAX_ID: usize = 256;

/// `word/numbering.xml`: which lists are numbered and which bulleted.
#[derive(Default)]
struct Numbering {
    /// `w:numId` to its `w:abstractNumId`.
    nums: BTreeMap<u32, u32>,
    /// (abstract id, level) to whether that level is numbered.
    ordered: BTreeMap<(u32, u32), bool>,
}

impl Numbering {
    fn read(bytes: &[u8], limits: &Limits) -> Result<Numbering, Error> {
        let mut xml = Reader::new(bytes, *limits)?;
        let mut out = Numbering::default();
        let (mut abstract_id, mut level, mut num_id) = (None, None, None);
        while let Some(event) = xml.event()? {
            match event {
                Event::Start(tag) if tag.ns == Ns::Word => match tag.local {
                    "abstractNum" => abstract_id = num(&tag, "abstractNumId"),
                    "lvl" => level = wide(&tag, "ilvl"),
                    "num" => num_id = num(&tag, "numId"),
                    "numFmt" => {
                        if let (Some(a), Some(l)) = (abstract_id, level) {
                            let ordered =
                                !matches!(tag.attr(Ns::Word, "val"), Some("bullet" | "none"));
                            out.ordered.entry((a, l)).or_insert(ordered);
                        }
                    }
                    "abstractNumId" if num_id.is_some() => {
                        if let (Some(n), Some(a)) = (num_id, num(&tag, "val")) {
                            out.nums.insert(n, a);
                        }
                    }
                    _ => {}
                },
                Event::End(Ns::Word, "abstractNum") => abstract_id = None,
                Event::End(Ns::Word, "lvl") => level = None,
                Event::End(Ns::Word, "num") => num_id = None,
                _ => {}
            }
        }
        Ok(out)
    }

    fn is_ordered(&self, num_id: u32, level: u32) -> bool {
        let abstract_id = self.nums.get(&num_id);
        abstract_id.is_some_and(|a| self.ordered.get(&(*a, level)).copied().unwrap_or(false))
    }
}

/// `word/styles.xml`: the heading level of the styles that have one.
#[derive(Default)]
struct Styles {
    heading: BTreeMap<String, u8>,
    /// A style's own list: its `w:numId` and `w:ilvl`.
    numbered: BTreeMap<String, (u32, u32)>,
}

/// "heading 3", in any case: 3.
fn heading_name(name: &str) -> Option<u8> {
    let word = name
        .get(..7)
        .filter(|w| w.eq_ignore_ascii_case("heading"))?;
    match name[word.len()..].trim_start().parse::<u8>() {
        Ok(n @ 1..=9) => Some(n),
        _ => None,
    }
}

impl Styles {
    fn read(bytes: &[u8], limits: &Limits) -> Result<Styles, Error> {
        let mut xml = Reader::new(bytes, *limits)?;
        let mut out = Styles::default();
        let mut id: Option<String> = None;
        let mut level: Option<u8> = None;
        let (mut num_id, mut ilvl) = (None, 0);
        // Inside a tracked change to a paragraph's properties: the old ones.
        let mut skip = 0usize;
        while let Some(event) = xml.event()? {
            match event {
                Event::Start(_) if skip > 0 => skip += 1,
                Event::End(..) if skip > 0 => skip -= 1,
                Event::Start(tag) if (tag.ns, tag.local) == (Ns::Word, "pPrChange") => skip = 1,
                Event::Start(tag) if tag.ns == Ns::Word => match tag.local {
                    "style" => {
                        let named = tag.attr(Ns::Word, "styleId");
                        id = named.filter(|n| n.len() <= MAX_ID).map(String::from);
                        (level, num_id, ilvl) = (None, None, 0);
                    }
                    "name" if id.is_some() => {
                        level = tag.attr(Ns::Word, "val").and_then(heading_name).or(level);
                    }
                    "outlineLvl" if id.is_some() && level.is_none() => {
                        level = wide(&tag, "val").filter(|n| *n < 9).map(|n| n as u8 + 1);
                    }
                    "numId" if id.is_some() => num_id = num(&tag, "val"),
                    "ilvl" if id.is_some() => ilvl = wide(&tag, "val").unwrap_or(0),
                    _ => {}
                },
                Event::End(Ns::Word, "style") => {
                    if let Some(id) = id.take() {
                        if let Some(level) = level.take() {
                            out.heading.insert(id.clone(), level);
                        }
                        if let Some(n) = num_id.take().filter(|n| *n != 0) {
                            out.numbered.insert(id, (n, ilvl));
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// A style id's heading level: the part's, else Word's own ids
    /// (`Heading1`) for a document that has no styles part.
    fn level(&self, id: &str) -> Option<u8> {
        self.heading.get(id).copied().or_else(|| heading_name(id))
    }

    /// The list a style puts its paragraphs in, if any.
    fn list(&self, id: &str) -> Option<(u32, u32)> {
        self.numbered.get(id).copied()
    }
}

/// What the open paragraph's `w:pPr` has said so far.
#[derive(Default)]
struct Props {
    style: Option<String>,
    outline: Option<u8>,
    num_id: Option<u32>,
    level: Option<u32>,
}

fn body(
    bytes: &[u8],
    limits: &Limits,
    numbering: &Numbering,
    styles: &Styles,
) -> Result<Doc, Error> {
    let mut xml = Reader::new(bytes, *limits)?;
    let mut b = Builder::new(limits);
    let mut skip = 0usize;
    let mut first = true;
    let (mut in_ppr, mut in_run, mut in_rpr, mut in_t) = (false, false, false, false);
    let (mut bold, mut italic) = (false, false);
    let mut props = Props::default();
    while let Some(event) = xml.event()? {
        match event {
            Event::Start(tag) => {
                if first {
                    first = false;
                    if (tag.ns, tag.local) != (Ns::Word, "document") {
                        return Err(Error::Malformed("the root element is not w:document"));
                    }
                }
                if skip > 0 {
                    skip += 1;
                    continue;
                }
                match (tag.ns, tag.local) {
                    (Ns::Word, "txbxContent" | "del" | "moveFrom" | "pPrChange" | "rPrChange")
                    | (Ns::Mc, "Fallback") => skip = 1,
                    (Ns::Word, "p") => {
                        b.begin_para()?;
                        props = Props::default();
                    }
                    (Ns::Word, "pPr") if b.in_para() => in_ppr = true,
                    (Ns::Word, "pStyle") if in_ppr => {
                        let style = tag.attr(Ns::Word, "val");
                        props.style = style.filter(|s| s.len() <= MAX_ID).map(String::from)
                    }
                    (Ns::Word, "outlineLvl") if in_ppr => {
                        props.outline = wide(&tag, "val").filter(|n| *n < 9).map(|n| n as u8 + 1)
                    }
                    (Ns::Word, "numId") if in_ppr => props.num_id = num(&tag, "val"),
                    (Ns::Word, "ilvl") if in_ppr => props.level = wide(&tag, "val"),
                    (Ns::Word, "r") if b.in_para() => {
                        in_run = true;
                        (bold, italic) = (false, false);
                    }
                    (Ns::Word, "rPr") if in_run => in_rpr = true,
                    (Ns::Word, "b") if in_rpr => bold = on(&tag),
                    (Ns::Word, "i") if in_rpr => italic = on(&tag),
                    (Ns::Word, "t") if in_run => in_t = true,
                    (Ns::Word, "tab") if in_run && !in_rpr => b.text("\t", bold, italic)?,
                    (Ns::Word, "br" | "cr") if in_run => {
                        if matches!(tag.attr(Ns::Word, "type"), None | Some("textWrapping")) {
                            b.text("\n", bold, italic)?;
                        }
                    }
                    (Ns::Word, "tbl") => b.begin_table()?,
                    (Ns::Word, "tr") => b.begin_row()?,
                    (Ns::Word, "tc") => b.begin_cell()?,
                    _ => {}
                }
            }
            Event::End(ns, local) => {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                match (ns, local) {
                    (Ns::Word, "pPr") => in_ppr = false,
                    (Ns::Word, "p") => {
                        // What the paragraph is, decided once, from what its
                        // properties said.
                        let heading = props
                            .outline
                            .or_else(|| props.style.as_deref().and_then(|s| styles.level(s)));
                        // The paragraph's own list, else its style's.
                        let (num_id, own_level) = match props.num_id {
                            Some(n) => (Some(n), 0),
                            None => match props.style.as_deref().and_then(|s| styles.list(s)) {
                                Some((n, level)) => (Some(n), level),
                                None => (None, 0),
                            },
                        };
                        let level = props.level.unwrap_or(own_level);
                        let item = num_id.filter(|n| *n != 0).map(|n| Item {
                            level: level.min(8) as u8,
                            ordered: numbering.is_ordered(n, level),
                        });
                        b.mark(heading, item);
                        b.end_para()?;
                    }
                    (Ns::Word, "r") => in_run = false,
                    (Ns::Word, "rPr") => in_rpr = false,
                    (Ns::Word, "t") => in_t = false,
                    (Ns::Word, "tbl") => b.end_table()?,
                    (Ns::Word, "tr") => b.end_row()?,
                    (Ns::Word, "tc") => b.end_cell()?,
                    _ => {}
                }
            }
            Event::Text(text) => {
                if skip == 0 && in_t {
                    b.text(&text, bold, italic)?;
                }
            }
        }
    }
    if first {
        return Err(Error::Truncated);
    }
    b.finish()
}
