//! One sheet's XML: rows of cells, and merged ranges.

use crate::refs::{self, MAX_COL, MAX_ROW};
use crate::{Cell, Error, Limits, Sheet, Value, date};
use alloc::string::String;
use kaidoc::xml::{Event, Ns, Reader, Tag};

/// What a workbook has used of its ceilings so far.
#[derive(Default)]
pub(crate) struct Budget {
    cells: usize,
    merges: usize,
    text: usize,
}

impl Budget {
    pub(crate) fn text(&mut self, n: usize, limits: &Limits) -> Result<(), Error> {
        self.text = self.text.saturating_add(n);
        match self.text > limits.max_text {
            true => Err(Error::TooBig("text")),
            false => Ok(()),
        }
    }
}

/// What a sheet is read against.
pub(crate) struct Ctx<'a> {
    pub(crate) strings: &'a [String],
    /// Whether each cell format is a date.
    pub(crate) dates: &'a [bool],
    pub(crate) date1904: bool,
    pub(crate) limits: &'a Limits,
}

/// Where text in an element goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    None,
    V,
    F,
    T,
}

/// A cell being read.
struct Open {
    row: u32,
    col: u32,
    kind: String,
    style: Option<usize>,
    v: Option<String>,
    f: String,
    inline: Option<String>,
}

fn number(tag: &Tag, local: &str) -> Option<u32> {
    let v = tag.attr(Ns::None, local)?;
    (!v.is_empty() && v.len() <= 7 && v.bytes().all(|b| b.is_ascii_digit()))
        .then(|| v.parse().ok())?
}

pub(crate) fn read(
    name: &str,
    bytes: &[u8],
    ctx: &Ctx,
    budget: &mut Budget,
) -> Result<Sheet, Error> {
    let limits = ctx.limits;
    let mut xml = Reader::new(bytes, limits.xml())?;
    let mut sheet = Sheet {
        name: name.into(),
        ..Sheet::default()
    };
    let reference = |why| Error::Reference {
        sheet: name.into(),
        why,
    };
    let (mut in_data, mut in_row) = (false, false);
    let (mut last_row, mut last_col) = (0u32, 0u32);
    let mut open: Option<Open> = None;
    let (mut slot, mut in_is, mut phonetic) = (Slot::None, false, 0usize);
    while let Some(event) = xml.event()? {
        match event {
            Event::Start(tag) if tag.ns == Ns::Sheet => match tag.local {
                "sheetData" => in_data = true,
                "row" if in_data => {
                    let row = match tag.attr(Ns::None, "r") {
                        Some(_) => number(&tag, "r")
                            .filter(|r| (1..=MAX_ROW).contains(r))
                            .ok_or(reference("a row number is not 1 to 1048576"))?,
                        None => last_row + 1,
                    };
                    if row > MAX_ROW {
                        return Err(reference("a row is past 1048576"));
                    }
                    if row <= last_row {
                        return Err(Error::RowOrder {
                            sheet: name.into(),
                            row,
                        });
                    }
                    (last_row, last_col, in_row) = (row, 0, true);
                }
                "c" if open.is_some() => {
                    return Err(Error::Xml(kaidoc::Error::Malformed("a cell inside a cell")));
                }
                "c" if in_row => {
                    budget.cells += 1;
                    if budget.cells > limits.max_cells {
                        return Err(Error::TooBig("cells"));
                    }
                    let col = match tag.attr(Ns::None, "r") {
                        Some(at) => {
                            let (row, col) = refs::parse_ref(at)
                                .ok_or(reference("a cell is not A1 to XFD1048576"))?;
                            if row != last_row {
                                return Err(reference("a cell is not in its row"));
                            }
                            col
                        }
                        None => last_col + 1,
                    };
                    if col > MAX_COL {
                        return Err(reference("a cell is past XFD"));
                    }
                    if col <= last_col {
                        return Err(Error::CellOrder {
                            sheet: name.into(),
                            row: last_row,
                            col,
                        });
                    }
                    last_col = col;
                    open = Some(Open {
                        row: last_row,
                        col,
                        kind: tag.attr(Ns::None, "t").unwrap_or("n").into(),
                        style: tag.attr(Ns::None, "s").and_then(|s| s.parse().ok()),
                        v: None,
                        f: String::new(),
                        inline: None,
                    });
                }
                "v" if open.is_some() => {
                    slot = Slot::V;
                    open.as_mut().map(|c| c.v.get_or_insert_with(String::new));
                }
                "f" if open.is_some() => slot = Slot::F,
                "is" if open.is_some() => {
                    in_is = true;
                    open.as_mut()
                        .map(|c| c.inline.get_or_insert_with(String::new));
                }
                "rPh" if in_is => phonetic += 1,
                "t" if in_is && phonetic == 0 => slot = Slot::T,
                "mergeCell" => {
                    budget.merges += 1;
                    if budget.merges > limits.max_merges {
                        return Err(Error::TooBig("merged ranges"));
                    }
                    let range = tag
                        .attr(Ns::None, "ref")
                        .and_then(refs::parse_range)
                        .ok_or(reference("a merged range is not A1:B2 within the sheet"))?;
                    sheet.merged.push(range);
                }
                _ => {}
            },
            Event::End(Ns::Sheet, local) => match local {
                "sheetData" => (in_data, in_row) = (false, false),
                "row" => in_row = false,
                "v" | "f" | "t" => slot = Slot::None,
                "rPh" => phonetic = phonetic.saturating_sub(1),
                "is" => in_is = false,
                "c" => {
                    if let Some(cell) = open.take()
                        && let Some(cell) = finish(cell, ctx, name, budget)?
                    {
                        sheet.cells.push(cell);
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                let target = match (slot, open.as_mut()) {
                    (Slot::V, Some(c)) => c.v.as_mut(),
                    (Slot::F, Some(c)) => Some(&mut c.f),
                    (Slot::T, Some(c)) => c.inline.as_mut(),
                    _ => None,
                };
                if let Some(target) = target {
                    budget.text(text.len(), limits)?;
                    target.push_str(&text);
                }
            }
            _ => {}
        }
    }
    Ok(sheet)
}

/// A cell read: its value by its type, or nothing if it holds nothing.
fn finish(c: Open, ctx: &Ctx, name: &str, budget: &mut Budget) -> Result<Option<Cell>, Error> {
    let bad = |why| Error::Cell {
        sheet: name.into(),
        row: c.row,
        col: c.col,
        why,
    };
    let v = c.v.as_deref();
    let trimmed = v.map(str::trim).filter(|v| !v.is_empty());
    let value = match c.kind.as_str() {
        "n" => match trimmed {
            None => Value::Empty,
            Some(t) => {
                let n = parse_number(t).ok_or(bad("a number is not a number"))?;
                let is_date = c
                    .style
                    .and_then(|s| ctx.dates.get(s))
                    .copied()
                    .unwrap_or(false);
                match is_date
                    .then(|| date::serial_to_datetime(n, ctx.date1904))
                    .flatten()
                {
                    Some(d) => Value::Date(d),
                    None => Value::Number(n),
                }
            }
        },
        "s" => match trimmed {
            None => Value::Empty,
            Some(t) => {
                let index: u64 = t
                    .bytes()
                    .all(|b| b.is_ascii_digit())
                    .then(|| t.parse().ok())
                    .flatten()
                    .ok_or(bad("a shared string index is not a number"))?;
                let text = usize::try_from(index)
                    .ok()
                    .and_then(|i| ctx.strings.get(i))
                    .ok_or_else(|| Error::SharedIndex {
                        sheet: name.into(),
                        row: c.row,
                        col: c.col,
                        index,
                    })?;
                // Each cell holds its own copy, which counts.
                budget.text(text.len(), ctx.limits)?;
                Value::Text(text.clone())
            }
        },
        "str" | "d" => v.map_or(Value::Empty, |v| Value::Text(v.into())),
        "inlineStr" => c.inline.clone().map_or(Value::Empty, Value::Text),
        "b" => match trimmed {
            None => Value::Empty,
            Some("1" | "true") => Value::Bool(true),
            Some("0" | "false") => Value::Bool(false),
            Some(_) => return Err(bad("a boolean is not 0 or 1")),
        },
        "e" => match trimmed {
            None => Value::Empty,
            Some(t) if t.len() <= 32 && t.starts_with('#') => Value::Error(t.into()),
            Some(_) => return Err(bad("an error is not like #N/A")),
        },
        _ => return Err(bad("a cell's type is not known")),
    };
    let formula = (!c.f.is_empty()).then_some(c.f);
    Ok(
        (value != Value::Empty || formula.is_some()).then_some(Cell {
            row: c.row,
            col: c.col,
            value,
            formula,
        }),
    )
}

/// A decimal number as XML Schema writes one: digits, a point, an exponent;
/// never `inf` or `nan`, and finite.
fn parse_number(t: &str) -> Option<f64> {
    if !t
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'+' | b'e' | b'E'))
    {
        return None;
    }
    t.parse::<f64>().ok().filter(|n| n.is_finite())
}
