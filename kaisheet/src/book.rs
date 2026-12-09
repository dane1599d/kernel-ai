//! The workbook part, its relationships, the shared strings and the styles,
//! then each sheet through [`crate::sheet`].

use crate::date::{self, Fmt};
use crate::sheet::{self, Budget, Ctx};
use crate::text::{Skip, xstring};
use crate::{Error, Limits, Parts, Sheet, Workbook};
use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaidoc::xml::{Event, Ns, Reader};

const WORKBOOK: &str = "xl/workbook.xml";
const RELS: &str = "xl/_rels/workbook.xml.rels";
const STRINGS: &str = "xl/sharedStrings.xml";
const STYLES: &str = "xl/styles.xml";
/// Excel's longest sheet name, in characters.
const MAX_NAME: usize = 31;

/// A sheet as the workbook lists it.
struct Listed {
    name: String,
    hidden: bool,
    rid: Option<String>,
}

pub(crate) fn read<P: Parts + ?Sized>(parts: &P, limits: &Limits) -> Result<Workbook, Error> {
    let bytes = parts.part(WORKBOOK).ok_or(Error::Missing(WORKBOOK))?;
    let (listed, date1904) = workbook(bytes, limits)?;
    let rels = match parts.part(RELS) {
        Some(bytes) => Some(relationships(bytes, &listed, limits)?),
        None => None,
    };
    // With relationships, the shared strings and the styles are the parts
    // they name, and none if they name none; without, the usual places.
    let (strings_at, styles_at) = match &rels {
        Some(r) => (r.strings.as_deref(), r.styles.as_deref()),
        None => (Some(STRINGS), Some(STYLES)),
    };
    let mut budget = Budget::default();
    let strings = match strings_at.and_then(|name| parts.part(name)) {
        Some(bytes) => shared_strings(bytes, limits, &mut budget)?,
        None => Vec::new(),
    };
    let formats = match styles_at.and_then(|name| parts.part(name)) {
        Some(bytes) => styles(bytes, limits)?,
        None => Vec::new(),
    };
    let ctx = Ctx {
        strings: &strings,
        formats: &formats,
        date1904,
        limits,
    };
    let mut sheets = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    for (i, sheet) in listed.iter().enumerate() {
        let part = match (&rels, &sheet.rid) {
            (Some(rels), Some(rid)) => match rels.sheets.get(rid.as_str()) {
                Some(Some(target)) => target.clone(),
                // A relationship that is not a worksheet (a chart sheet).
                Some(None) => continue,
                None => return Err(Error::Workbook("a sheet's relationship is not there")),
            },
            _ => format!("xl/worksheets/sheet{}.xml", i + 1),
        };
        if taken.contains(&part) {
            return Err(Error::Workbook("two sheets are one part"));
        }
        let bytes = parts
            .part(&part)
            .ok_or_else(|| Error::MissingSheet(sheet.name.clone()))?;
        taken.push(part);
        let read = sheet::read(&sheet.name, bytes, &ctx, &mut budget)?;
        sheets.push(Sheet {
            hidden: sheet.hidden,
            ..read
        });
    }
    Ok(Workbook { date1904, sheets })
}

fn workbook(bytes: &[u8], limits: &Limits) -> Result<(Vec<Listed>, bool), Error> {
    let mut xml = Reader::new(bytes, limits.xml())?;
    let (mut listed, mut date1904): (Vec<Listed>, bool) = (Vec::new(), false);
    let mut skip = Skip::default();
    while let Some(event) = xml.event()? {
        if skip.skips(&event) {
            continue;
        }
        let Event::Start(tag) = event else { continue };
        if tag.ns != Ns::Sheet {
            continue;
        }
        match tag.local {
            "workbookPr" => {
                date1904 = matches!(tag.attr(Ns::None, "date1904"), Some("1" | "true"));
            }
            "sheet" => {
                if listed.len() >= limits.max_sheets {
                    return Err(Error::TooBig("sheets"));
                }
                let name = tag
                    .attr(Ns::None, "name")
                    .filter(|n| !n.is_empty())
                    .ok_or(Error::Workbook("a sheet has no name"))?;
                if name.chars().count() > MAX_NAME {
                    return Err(Error::Workbook("a sheet name is over 31 characters"));
                }
                if listed.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
                    return Err(Error::Workbook("two sheets have one name"));
                }
                if tag.was_dropped(Ns::DocRels, "id") {
                    return Err(Error::Workbook("a sheet's relationship id is too long"));
                }
                let rid = tag.attr(Ns::DocRels, "id").map(String::from);
                if rid.is_some() && listed.iter().any(|s| s.rid == rid) {
                    return Err(Error::Workbook("two sheets have one relationship"));
                }
                listed.push(Listed {
                    name: name.into(),
                    hidden: matches!(tag.attr(Ns::None, "state"), Some("hidden" | "veryHidden")),
                    rid,
                });
            }
            _ => {}
        }
    }
    Ok((listed, date1904))
}

/// What the relationships say of the parts this crate reads.
#[derive(Default)]
struct Rels {
    /// Each listed sheet's relationship: its part, or `None` if it is not a
    /// worksheet.
    sheets: BTreeMap<String, Option<String>>,
    strings: Option<String>,
    styles: Option<String>,
}

/// `target` as a part name: relative to `xl/`, or from the package's root
/// when it starts with `/`; `.` and `..` resolved, and a path that climbs
/// above the root, or has an empty part or a backslash, refused.
fn resolve(target: &str) -> Result<String, Error> {
    let bad = || Error::Workbook("a relationship's target is not a path inside the file");
    if target.contains('\\') {
        return Err(bad());
    }
    let (mut parts, rest): (Vec<&str>, &str) = match target.strip_prefix('/') {
        Some(root) => (Vec::new(), root),
        None => (alloc::vec!["xl"], target),
    };
    for part in rest.split('/') {
        match part {
            "" => return Err(bad()),
            "." => {}
            ".." => {
                parts.pop().ok_or_else(bad)?;
            }
            name => parts.push(name),
        }
    }
    match parts.is_empty() {
        true => Err(bad()),
        false => Ok(parts.join("/")),
    }
}

/// `xl/_rels/workbook.xml.rels`: the parts of the listed sheets, and the
/// shared strings and the styles. Other relationships (themes, custom XML,
/// external links) are not looked at.
fn relationships(bytes: &[u8], listed: &[Listed], limits: &Limits) -> Result<Rels, Error> {
    let mut xml = Reader::new(bytes, limits.xml())?;
    let mut out = Rels::default();
    let mut skip = Skip::default();
    while let Some(event) = xml.event()? {
        if skip.skips(&event) {
            continue;
        }
        let Event::Start(tag) = event else { continue };
        if tag.ns != Ns::PkgRels || tag.local != "Relationship" {
            continue;
        }
        if ["Id", "Type"].iter().any(|a| tag.was_dropped(Ns::None, a)) {
            return Err(Error::Workbook("a relationship's Id or Type is too long"));
        }
        if tag.attr(Ns::None, "TargetMode") == Some("External") {
            continue;
        }
        let kind = tag.attr(Ns::None, "Type").unwrap_or("");
        let id = tag.attr(Ns::None, "Id");
        let is_sheet = id.is_some_and(|id| listed.iter().any(|s| s.rid.as_deref() == Some(id)));
        let wanted = |suffix: &str| kind.ends_with(suffix);
        if !is_sheet && !wanted("/sharedStrings") && !wanted("/styles") {
            continue;
        }
        if tag.was_dropped(Ns::None, "Target") {
            return Err(Error::Workbook("a relationship's Target is too long"));
        }
        let target = tag
            .attr(Ns::None, "Target")
            .ok_or(Error::Workbook("a relationship has no Target"))?;
        if is_sheet {
            let id = id.unwrap_or_default();
            let part = wanted("/worksheet").then(|| resolve(target)).transpose()?;
            if out.sheets.len() >= limits.max_sheets || out.sheets.insert(id.into(), part).is_some()
            {
                return Err(Error::Workbook("two relationships have one Id"));
            }
        } else {
            let (slot, what) = match wanted("/sharedStrings") {
                true => (&mut out.strings, "two shared string parts"),
                false => (&mut out.styles, "two style parts"),
            };
            if slot.replace(resolve(target)?).is_some() {
                return Err(Error::Workbook(what));
            }
        }
    }
    Ok(out)
}

/// `xl/sharedStrings.xml`: each `<si>`'s text, its runs joined; phonetic text
/// left out.
fn shared_strings(
    bytes: &[u8],
    limits: &Limits,
    budget: &mut Budget,
) -> Result<Vec<String>, Error> {
    let mut xml = Reader::new(bytes, limits.xml())?;
    let mut out: Vec<String> = Vec::new();
    let (mut in_si, mut in_t, mut phonetic) = (false, false, 0usize);
    let mut text = String::new();
    let mut skip = Skip::default();
    while let Some(event) = xml.event()? {
        if skip.skips(&event) {
            continue;
        }
        match event {
            Event::Start(tag) if tag.ns == Ns::Sheet => match tag.local {
                "si" => {
                    if out.len() >= limits.max_strings {
                        return Err(Error::TooBig("shared strings"));
                    }
                    in_si = true;
                    text.clear();
                }
                "rPh" if in_si => phonetic += 1,
                "t" if in_si && phonetic == 0 => in_t = true,
                _ => {}
            },
            Event::End(Ns::Sheet, "t") => in_t = false,
            Event::End(Ns::Sheet, "rPh") => phonetic = phonetic.saturating_sub(1),
            Event::End(Ns::Sheet, "si") if in_si => {
                in_si = false;
                out.push(xstring(&core::mem::take(&mut text)).into_owned());
            }
            Event::Text(t) if in_t => {
                budget.text(t.len(), limits)?;
                text.push_str(&t);
            }
            _ => {}
        }
    }
    Ok(out)
}

/// `xl/styles.xml`: for each cell format (`cellXfs`, in order) what its
/// number format does to a number. The custom formats are looked up in a map,
/// the first of an id winning, and are capped on their own: a file of
/// thousands of formats and a million cell formats is a million searches.
fn styles(bytes: &[u8], limits: &Limits) -> Result<Vec<Fmt>, Error> {
    let mut xml = Reader::new(bytes, limits.xml())?;
    let mut custom: BTreeMap<u32, Fmt> = BTreeMap::new();
    let mut out = Vec::new();
    let mut in_xfs = false;
    let mut skip = Skip::default();
    while let Some(event) = xml.event()? {
        if skip.skips(&event) {
            continue;
        }
        match event {
            Event::Start(tag) if tag.ns == Ns::Sheet => match tag.local {
                "numFmt" => {
                    if custom.len() >= limits.max_formats {
                        return Err(Error::TooBig("number formats"));
                    }
                    let id = tag.attr(Ns::None, "numFmtId").and_then(|v| v.parse().ok());
                    if let (Some(id), Some(code)) = (id, tag.attr(Ns::None, "formatCode")) {
                        custom.entry(id).or_insert_with(|| date::code_fmt(code));
                    }
                }
                "cellXfs" => in_xfs = true,
                "xf" if in_xfs => {
                    if out.len() >= limits.max_strings {
                        return Err(Error::TooBig("cell formats"));
                    }
                    let id: u32 = tag
                        .attr(Ns::None, "numFmtId")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(0);
                    out.push(match custom.get(&id) {
                        Some(&fmt) => fmt,
                        None => date::builtin_fmt(id),
                    });
                }
                _ => {}
            },
            Event::End(Ns::Sheet, "cellXfs") => in_xfs = false,
            _ => {}
        }
    }
    Ok(out)
}
