//! The workbook part, its relationships, the shared strings and the styles,
//! then each sheet through [`crate::sheet`].

use crate::sheet::{self, Budget, Ctx};
use crate::{Error, Limits, Parts, Sheet, Workbook, date};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use kaidoc::xml::{Event, Ns, Reader};

const WORKBOOK: &str = "xl/workbook.xml";
const RELS: &str = "xl/_rels/workbook.xml.rels";
const STRINGS: &str = "xl/sharedStrings.xml";
const STYLES: &str = "xl/styles.xml";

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
        Some(bytes) => Some(relationships(bytes, limits)?),
        None => None,
    };
    let mut budget = Budget::default();
    let strings = match parts.part(STRINGS) {
        Some(bytes) => shared_strings(bytes, limits, &mut budget)?,
        None => Vec::new(),
    };
    let dates = match parts.part(STYLES) {
        Some(bytes) => styles(bytes, limits)?,
        None => Vec::new(),
    };
    let ctx = Ctx {
        strings: &strings,
        dates: &dates,
        date1904,
        limits,
    };
    let mut sheets = Vec::new();
    for (i, sheet) in listed.iter().enumerate() {
        let part = match (&rels, &sheet.rid) {
            (Some(rels), Some(rid)) => match rels.iter().find(|r| r.id == *rid) {
                Some(rel) if rel.worksheet => rel.target.clone(),
                Some(_) => continue,
                None => return Err(Error::Workbook("a sheet's relationship is not there")),
            },
            _ => format!("xl/worksheets/sheet{}.xml", i + 1),
        };
        let bytes = parts
            .part(&part)
            .ok_or_else(|| Error::MissingSheet(sheet.name.clone()))?;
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
    while let Some(event) = xml.event()? {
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
                if listed.iter().any(|s| s.name.eq_ignore_ascii_case(name)) {
                    return Err(Error::Workbook("two sheets have one name"));
                }
                listed.push(Listed {
                    name: name.into(),
                    hidden: matches!(tag.attr(Ns::None, "state"), Some("hidden" | "veryHidden")),
                    rid: tag.attr(Ns::DocRels, "id").map(String::from),
                });
            }
            _ => {}
        }
    }
    Ok((listed, date1904))
}

struct Rel {
    id: String,
    target: String,
    worksheet: bool,
}

/// `xl/_rels/workbook.xml.rels`: each relationship's part name (relative to
/// `xl/`, or from the package's root when it starts with `/`).
fn relationships(bytes: &[u8], limits: &Limits) -> Result<Vec<Rel>, Error> {
    let mut xml = Reader::new(bytes, limits.xml())?;
    let mut out: Vec<Rel> = Vec::new();
    while let Some(event) = xml.event()? {
        let Event::Start(tag) = event else { continue };
        if tag.ns != Ns::PkgRels || tag.local != "Relationship" {
            continue;
        }
        if out.len() >= limits.max_sheets.saturating_mul(4).max(64) {
            return Err(Error::TooBig("relationships"));
        }
        let (Some(id), Some(target)) = (tag.attr(Ns::None, "Id"), tag.attr(Ns::None, "Target"))
        else {
            return Err(Error::Workbook("a relationship has no Id or Target"));
        };
        if tag.attr(Ns::None, "TargetMode") == Some("External") {
            continue;
        }
        let part = match target.strip_prefix('/') {
            Some(root) => String::from(root),
            None => format!("xl/{target}"),
        };
        if part.split('/').any(|p| matches!(p, "" | "." | "..")) || part.contains('\\') {
            return Err(Error::Workbook(
                "a relationship's target is not a plain path",
            ));
        }
        let worksheet = tag
            .attr(Ns::None, "Type")
            .is_some_and(|t| t.ends_with("/worksheet"));
        out.push(Rel {
            id: id.into(),
            target: part,
            worksheet,
        });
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
    while let Some(event) = xml.event()? {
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
                out.push(core::mem::take(&mut text));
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

/// `xl/styles.xml`: for each cell format (`cellXfs`, in order) whether its
/// number format is a date or a time.
fn styles(bytes: &[u8], limits: &Limits) -> Result<Vec<bool>, Error> {
    let mut xml = Reader::new(bytes, limits.xml())?;
    let mut custom: Vec<(u32, bool)> = Vec::new();
    let mut out = Vec::new();
    let mut in_xfs = false;
    while let Some(event) = xml.event()? {
        match event {
            Event::Start(tag) if tag.ns == Ns::Sheet => match tag.local {
                "numFmt" => {
                    if custom.len() >= limits.max_strings {
                        return Err(Error::TooBig("number formats"));
                    }
                    let id = tag.attr(Ns::None, "numFmtId").and_then(|v| v.parse().ok());
                    if let (Some(id), Some(code)) = (id, tag.attr(Ns::None, "formatCode")) {
                        custom.push((id, date::code_is_date(code)));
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
                    out.push(match custom.iter().find(|(c, _)| *c == id) {
                        Some((_, is_date)) => *is_date,
                        None => date::builtin_is_date(id),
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
