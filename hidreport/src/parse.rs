//! The item walk (HID 1.11, 6.2.2.2 to 6.2.2.8): each short item's prefix
//! gives its size, type and tag; a long item (0xFE) is skipped whole once it
//! is seen to fit. Global items stay until changed, Push and Pop keep a
//! stack of them, and local items last to the next main item.

use crate::{
    Descriptor, Error, Field, Kind, MAX_COLLECTIONS, MAX_FIELDS, MAX_REPORT_BYTES, MAX_STACK,
    MAX_USAGES,
};

/// The globals Push saves.
#[derive(Clone, Copy, Default)]
struct Globals {
    usage_page: u16,
    logical_min: i32,
    /// Raw, with its item's data size: whether it is signed depends on the
    /// minimum (a maximum of 0xFF with a minimum of 0 is 255).
    logical_max: (u32, usize),
    report_size: u32,
    report_count: u32,
    report_id: u8,
}

/// The locals one main item takes.
#[derive(Clone, Copy, Default)]
struct Locals {
    first: usize,
    listed: usize,
    min: Option<u32>,
    max: Option<u32>,
}

fn signed(data: u32, size: usize) -> i32 {
    match size {
        1 => data as u8 as i8 as i32,
        2 => data as u16 as i16 as i32,
        _ => data as i32,
    }
}

/// A local usage as a full usage: one or two bytes take the current page.
fn full(data: u32, size: usize, page: u16) -> u32 {
    match size {
        4 => data,
        _ => u32::from(page) << 16 | (data & 0xFFFF),
    }
}

/// Parses `bytes`, a report descriptor.
pub fn parse(bytes: &[u8]) -> Result<Descriptor, Error> {
    let blank = Field {
        kind: Kind::Input,
        report_id: 0,
        bit_offset: 0,
        size: 0,
        count: 0,
        logical_min: 0,
        logical_max: 0,
        variable: false,
        relative: false,
        usage_page: 0,
        first: 0,
        listed: 0,
        range: None,
    };
    let mut out = Descriptor {
        fields: [blank; MAX_FIELDS],
        len: 0,
        usages: [0; MAX_USAGES],
        used: 0,
        report_ids: false,
        bits: [[0; 256]; 3],
    };
    let mut globals = Globals::default();
    let mut stack = [Globals::default(); MAX_STACK];
    let mut depth = 0;
    let mut locals = Locals::default();
    let mut collections = 0;
    let mut without_id = false;
    let mut at = 0;
    while at < bytes.len() {
        let prefix = bytes[at];
        if prefix == 0xFE {
            // A long item: its size, its tag, its data. None is defined.
            let size = *bytes.get(at + 1).ok_or(Error::Truncated { at })?;
            let end = at + 3 + usize::from(size);
            if end > bytes.len() {
                return Err(Error::Truncated { at });
            }
            at = end;
            continue;
        }
        let size = match prefix & 0x3 {
            3 => 4,
            n => usize::from(n),
        };
        if at + 1 + size > bytes.len() {
            return Err(Error::Truncated { at });
        }
        let mut data = 0u32;
        for (shift, byte) in bytes[at + 1..at + 1 + size].iter().enumerate() {
            data |= u32::from(*byte) << (8 * shift);
        }
        let tag = prefix >> 4;
        match (prefix >> 2) & 0x3 {
            // Main.
            0 => match tag {
                0x8 | 0x9 | 0xB => {
                    let kind = match tag {
                        0x8 => Kind::Input,
                        0x9 => Kind::Output,
                        _ => Kind::Feature,
                    };
                    main(&mut out, kind, data, &globals, &locals, at, &mut without_id)?;
                }
                0xA => {
                    if collections == MAX_COLLECTIONS {
                        return Err(Error::CollectionsTooDeep { at });
                    }
                    collections += 1;
                }
                0xC => {
                    if collections == 0 {
                        return Err(Error::UnbalancedEnd { at });
                    }
                    collections -= 1;
                }
                _ => {}
            },
            // Global.
            1 => match tag {
                0x0 => globals.usage_page = data as u16,
                0x1 => globals.logical_min = signed(data, size),
                0x2 => globals.logical_max = (data, size),
                0x7 => globals.report_size = data,
                0x8 => {
                    if data == 0 || data > 255 {
                        return Err(Error::BadReportId { at, id: data });
                    }
                    globals.report_id = data as u8;
                    out.report_ids = true;
                }
                0x9 => globals.report_count = data,
                0xA => {
                    if depth == MAX_STACK {
                        return Err(Error::PushTooDeep { at });
                    }
                    stack[depth] = globals;
                    depth += 1;
                }
                0xB => {
                    if depth == 0 {
                        return Err(Error::PopEmpty { at });
                    }
                    depth -= 1;
                    globals = stack[depth];
                }
                _ => {}
            },
            // Local.
            2 => match tag {
                0x0 => {
                    if out.used == MAX_USAGES {
                        return Err(Error::TooManyUsages { at });
                    }
                    if locals.listed == 0 {
                        locals.first = out.used;
                    }
                    out.usages[out.used] = full(data, size, globals.usage_page);
                    out.used += 1;
                    locals.listed += 1;
                }
                0x1 => locals.min = Some(full(data, size, globals.usage_page)),
                0x2 => locals.max = Some(full(data, size, globals.usage_page)),
                _ => {}
            },
            // Reserved: skipped.
            _ => {}
        }
        if (prefix >> 2) & 0x3 == 0 {
            locals = Locals::default();
        }
        at += 1 + size;
    }
    if collections != 0 {
        return Err(Error::UnclosedCollection(collections));
    }
    Ok(out)
}

/// An Input, Output or Feature item: a field at the end of its report, or
/// constant padding that only moves the end.
fn main(
    out: &mut Descriptor,
    kind: Kind,
    data: u32,
    globals: &Globals,
    locals: &Locals,
    at: usize,
    without_id: &mut bool,
) -> Result<(), Error> {
    let size = globals.report_size;
    if size == 0 || size > 32 {
        return Err(Error::BadReportSize { at, size });
    }
    let id = globals.report_id;
    if id == 0 {
        *without_id = true;
    }
    if out.report_ids && *without_id {
        return Err(Error::MixedReportIds { at });
    }
    let bits = &mut out.bits[kind.index()][usize::from(id)];
    let start = u64::from(*bits);
    let end = start + u64::from(size) * u64::from(globals.report_count);
    if end > MAX_REPORT_BYTES as u64 * 8 {
        return Err(Error::ReportTooLong { at });
    }
    *bits = end as u16;
    let (max, max_size) = globals.logical_max;
    let logical_max = match globals.logical_min < 0 {
        true => signed(max, max_size),
        // A minimum of 0 or more: the maximum is unsigned.
        false => i32::try_from(max).unwrap_or(i32::MAX),
    };
    if globals.logical_min > logical_max {
        return Err(Error::BadLogical { at });
    }
    let range = match (locals.min, locals.max) {
        (Some(min), Some(max)) if min > max => return Err(Error::BadUsageRange { at }),
        (Some(min), Some(max)) => Some((min, max)),
        _ => None,
    };
    let constant = data & 1 != 0;
    if constant || globals.report_count == 0 {
        return Ok(());
    }
    if out.len == MAX_FIELDS {
        return Err(Error::TooManyFields { at });
    }
    out.fields[out.len] = Field {
        kind,
        report_id: id,
        bit_offset: start as u32,
        size,
        count: globals.report_count,
        logical_min: globals.logical_min,
        logical_max,
        variable: data & 2 != 0,
        relative: data & 4 != 0,
        usage_page: globals.usage_page,
        first: locals.first as u16,
        listed: locals.listed as u16,
        range,
    };
    out.len += 1;
    Ok(())
}
