//! HID report descriptors (Device Class Definition for HID 1.11, 6.2.2) and
//! the fields of the reports they describe. xhci's own parser finds a
//! pointer's buttons and axes only; this one reads any descriptor: main,
//! global and local items, short and long, push and pop, usage pages,
//! extended usages, report IDs and collections. Per field it gives the
//! report it is in, its bit offset, size and count, its logical minimum and
//! maximum, whether it is variable or an array, and its usages.
//!
//! [`consumer`] turns a consumer-page report into media key presses (volume,
//! mute, play/pause, next, previous); [`keyboard`] turns a non-boot keyboard
//! report, NKRO bitmaps and arrays alike, into key presses.
//!
//! The descriptor comes from the device and nothing here trusts it: push
//! past [`MAX_STACK`] or pop on an empty stack, a report size past 32 bits,
//! a report past [`MAX_REPORT_BYTES`], a long item past the end, a usage
//! minimum above its maximum, a report ID of 0 or past 255, a collection
//! never closed or closed twice, and a logical minimum above its maximum are
//! each an [`Error`]. Nothing allocates: a [`Descriptor`] holds at most
//! [`MAX_FIELDS`] fields and [`MAX_USAGES`] usages, and the parse is linear
//! in the descriptor.
//!
//! Written from the HID 1.11 specification and HID Usage Tables 1.5; no code
//! was taken from another parser.

#![no_std]
#![forbid(unsafe_code)]

pub mod consumer;
pub mod keyboard;
mod parse;

pub use parse::parse;

/// The most fields a descriptor's [`Descriptor`] keeps (constant padding is
/// not a field).
pub const MAX_FIELDS: usize = 128;
/// The most usages listed one by one, across all fields.
pub const MAX_USAGES: usize = 512;
/// How deep Push may go.
pub const MAX_STACK: usize = 8;
/// How deep collections may nest.
pub const MAX_COLLECTIONS: usize = 32;
/// The longest report, its ID byte not counted.
pub const MAX_REPORT_BYTES: usize = 4096;

/// Why a descriptor was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// An item whose data runs past the descriptor's end, at this offset.
    Truncated {
        at: usize,
    },
    /// Push with [`MAX_STACK`] already pushed.
    PushTooDeep {
        at: usize,
    },
    /// Pop with nothing pushed.
    PopEmpty {
        at: usize,
    },
    /// A report size of 0 or past 32 bits.
    BadReportSize {
        at: usize,
        size: u32,
    },
    /// A report that would pass [`MAX_REPORT_BYTES`].
    ReportTooLong {
        at: usize,
    },
    /// A report ID of 0 or past 255.
    BadReportId {
        at: usize,
        id: u32,
    },
    /// Fields both with and without a report ID.
    MixedReportIds {
        at: usize,
    },
    /// A usage minimum above its maximum.
    BadUsageRange {
        at: usize,
    },
    /// A logical minimum above its maximum.
    BadLogical {
        at: usize,
    },
    /// End Collection with none open.
    UnbalancedEnd {
        at: usize,
    },
    /// Collections nested past [`MAX_COLLECTIONS`].
    CollectionsTooDeep {
        at: usize,
    },
    /// The descriptor ended with this many collections open.
    UnclosedCollection(usize),
    /// More fields than [`MAX_FIELDS`], or usages than [`MAX_USAGES`].
    TooManyFields {
        at: usize,
    },
    TooManyUsages {
        at: usize,
    },
}

/// Which report a field is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Input,
    Output,
    Feature,
}

impl Kind {
    fn index(self) -> usize {
        match self {
            Kind::Input => 0,
            Kind::Output => 1,
            Kind::Feature => 2,
        }
    }
}

/// One field: `count` elements of `size` bits from `bit_offset` of its
/// report's payload (after the ID byte, where there is one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    pub kind: Kind,
    /// The report ID, 0 where the descriptor uses none.
    pub report_id: u8,
    pub bit_offset: u32,
    pub size: u32,
    pub count: u32,
    pub logical_min: i32,
    pub logical_max: i32,
    /// Each element is its own value (Variable); else each holds a usage
    /// index (Array).
    pub variable: bool,
    /// Relative values (a mouse's motion), not absolute.
    pub relative: bool,
    /// The usage page in effect at the field (for usages given without one).
    pub usage_page: u16,
    /// Usages listed one by one: `usages[first..first + listed]` of the
    /// descriptor's pool.
    first: u16,
    listed: u16,
    /// Usage Minimum and Maximum, as full (page << 16 | id) usages.
    pub range: Option<(u32, u32)>,
}

impl Field {
    /// Element `index`'s raw value in `payload` (the report after its ID
    /// byte), sign-extended when the logical minimum is negative; None past
    /// the payload or the count.
    pub fn value(&self, payload: &[u8], index: u32) -> Option<i32> {
        if index >= self.count {
            return None;
        }
        let start = u64::from(self.bit_offset) + u64::from(index) * u64::from(self.size);
        let end = start + u64::from(self.size);
        if end > payload.len() as u64 * 8 {
            return None;
        }
        let mut raw: u64 = 0;
        for bit in 0..u64::from(self.size) {
            let at = start + bit;
            let byte = payload[(at / 8) as usize];
            raw |= u64::from((byte >> (at % 8)) & 1) << bit;
        }
        let size = self.size;
        Some(
            if self.logical_min < 0 && size < 64 && raw & (1 << (size - 1)) != 0 {
                (raw | (!0u64 << size)) as i64 as i32
            } else {
                raw as u32 as i32
            },
        )
    }
}

/// A parsed descriptor.
#[derive(Clone, Debug)]
pub struct Descriptor {
    fields: [Field; MAX_FIELDS],
    len: usize,
    usages: [u32; MAX_USAGES],
    used: usize,
    /// Whether its reports start with an ID byte.
    pub report_ids: bool,
    /// Each report's length in bits, by kind and ID.
    bits: [[u16; 256]; 3],
}

impl Descriptor {
    pub fn fields(&self) -> &[Field] {
        &self.fields[..self.len]
    }

    /// The usages `field` lists one by one.
    pub fn listed(&self, field: &Field) -> &[u32] {
        &self.usages[usize::from(field.first)..usize::from(field.first + field.listed)]
    }

    /// The usage of a Variable field's element `index`: its listed usage
    /// (the last repeats), else Usage Minimum + `index` up to the Maximum.
    pub fn usage(&self, field: &Field, index: u32) -> Option<u32> {
        let listed = self.listed(field);
        if let Some(last) = listed.last() {
            return Some(*listed.get(index as usize).unwrap_or(last));
        }
        let (min, max) = field.range?;
        Some(min.saturating_add(index).min(max))
    }

    /// The usage an Array field's element holds as `value`: the value's
    /// place from the logical minimum, in the listed usages or the range.
    /// None for a value outside them (no key, or a broken report).
    pub fn array_usage(&self, field: &Field, value: i32) -> Option<u32> {
        if value < field.logical_min || value > field.logical_max {
            return None;
        }
        let at = (i64::from(value) - i64::from(field.logical_min)) as u64;
        let listed = self.listed(field);
        if !listed.is_empty() {
            return listed.get(at as usize).copied();
        }
        let (min, max) = field.range?;
        let usage = u64::from(min) + at;
        (usage <= u64::from(max)).then_some(usage as u32)
    }

    /// A report's ID and payload: its first byte and the rest where the
    /// descriptor uses IDs, else 0 and all of it.
    pub fn split<'a>(&self, report: &'a [u8]) -> Option<(u8, &'a [u8])> {
        match self.report_ids {
            true => report.split_first().map(|(id, rest)| (*id, rest)),
            false => Some((0, report)),
        }
    }

    /// The fields of the `kind` report with ID `id`.
    pub fn report(&self, kind: Kind, id: u8) -> impl Iterator<Item = &Field> {
        self.fields()
            .iter()
            .filter(move |f| f.kind == kind && f.report_id == id)
    }

    /// Whether `field`'s usages are on `page`: its listed ones or its range,
    /// or, with neither, the page in effect at it.
    pub fn on_page(&self, field: &Field, page: u16) -> bool {
        let of = |usage: u32| (usage >> 16) as u16 == page;
        let listed = self.listed(field);
        match (listed.is_empty(), field.range) {
            (false, _) => listed.iter().any(|&u| of(u)),
            (true, Some((min, _))) => of(min),
            (true, None) => field.usage_page == page,
        }
    }

    /// The `kind` report with ID `id`'s payload length in bytes.
    pub fn report_bytes(&self, kind: Kind, id: u8) -> usize {
        usize::from(self.bits[kind.index()][usize::from(id)]).div_ceil(8)
    }
}

/// The usage pages the decoders read.
pub mod page {
    pub const GENERIC_DESKTOP: u16 = 0x01;
    pub const KEYBOARD: u16 = 0x07;
    pub const LED: u16 = 0x08;
    pub const BUTTON: u16 = 0x09;
    pub const CONSUMER: u16 = 0x0C;
}

/// A full usage: its page in the top half.
pub const fn usage(page: u16, id: u16) -> u32 {
    (page as u32) << 16 | id as u32
}
