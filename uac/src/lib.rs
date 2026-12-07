//! uac, USB Audio Class 1 and 2 descriptors and requests: the logic audiod
//! needs before it moves a sample, with no hardware and no allocation.
//!
//! - [`Device::parse`] walks a configuration descriptor (bytes xhci read with
//!   its GET_DESCRIPTOR) and keeps the AudioControl interface's entities
//!   (input and output terminals, feature, mixer, selector, processing and
//!   extension units, and UAC2's clock sources, selectors and multipliers)
//!   and each AudioStreaming alt setting's format and endpoints.
//! - The unit and clock graph is checked whole: every id it references is
//!   there, ids are unique and never 0, and following sources never loops.
//! - [`Device::pick`] chooses the alt setting for a format (a rate, a channel
//!   count, 16 or 24 bits); a UAC2 alt's rates come from its clock's RANGE
//!   reply, a UAC1 alt's from its format descriptor.
//! - [`request`] builds SET_CUR, GET_CUR and RANGE (UAC1's GET_MIN, GET_MAX
//!   and GET_RES) for sample rate, volume and mute, on xhci's 8-byte SETUP
//!   packet, and decodes the replies.
//! - [`iso`] sizes isochronous packets per frame or microframe from bInterval
//!   and the rate, 44.1 kHz's remainder included, and decodes and checks
//!   async feedback (10.14 at full speed, 16.16 at high speed).
//!
//! Every bad input is a named [`Error`], never a panic or a loop: lengths are
//! checked before every read, every table has a cap ([`MAX_ENTITIES`] and the
//! rest), and the graph walks are bounded by the entity count. A bad length
//! or a bad AudioControl graph fails the parse; an alt setting with a bad
//! format, or one past [`MAX_ALTS`], is skipped and counted in
//! [`Device::skipped`], so one bad alt does not cost the device. Each parse
//! counts its steps in [`Device::work`].
//!
//! Only the first audio function's streams are kept: for UAC1 the
//! interfaces its header lists, for UAC2 those in its Interface Association
//! descriptor's range, or without one those up to the next AudioControl
//! interface.
//!
//! Written from the USB Device Class Definition for Audio Devices 1.0 and 2.0,
//! their Audio Data Formats documents, and USB 2.0 chapters 5 and 9; no code
//! was taken from another driver.

#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

mod control;
mod device;
pub mod iso;
pub mod request;
mod stream;
mod walk;

pub use control::{Clock, Control, Entity, Feature, Kind};
pub use device::Device;
pub use stream::{AltSetting, Choice, Endpoint, Rates, Want};

/// AudioControl entities kept from one interface.
pub const MAX_ENTITIES: usize = 32;
/// Inputs a mixer, selector, processing or extension unit, or a clock
/// selector, may have.
pub const MAX_PINS: usize = 8;
/// Logical channels a feature unit may control, besides its master.
pub const MAX_CHANNELS: usize = 31;
/// AudioStreaming alt settings kept, over all streaming interfaces; more
/// are skipped.
pub const MAX_ALTS: usize = 16;
/// Streaming interfaces a UAC1 header may list.
pub const MAX_STREAMS: usize = 8;
/// Discrete rates a UAC1 format may list, and subranges a RANGE reply may hold.
pub const MAX_RATES: usize = 16;
/// The highest sample rate taken, in Hz.
pub const MAX_RATE: u32 = 768_000;

/// Which class definition the device follows, from the AudioControl header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    /// bcdADC 1.00.
    Uac1,
    /// bcdADC 2.00.
    Uac2,
}

/// The bus speed the device runs at: it sets the isochronous period (a 1 ms
/// frame or a 125 us microframe) and the feedback format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Speed {
    Full,
    High,
}

/// The table a cap was reached in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cap {
    Entities,
    Pins,
    Channels,
    Rates,
    Streams,
}

/// Why a descriptor, a reply or a timing was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The bytes do not start with a configuration descriptor.
    NotConfiguration,
    /// wTotalLength is past the bytes read, or under 9.
    Truncated,
    /// A descriptor at this offset has bLength 0.
    ZeroLength { at: u16 },
    /// A descriptor at this offset has bLength 1, or one too short for its kind.
    Short { at: u16 },
    /// A descriptor at this offset runs past wTotalLength.
    PastEnd { at: u16 },
    /// No AudioControl interface, or no header in it.
    NoControl,
    /// The header's bcdADC is neither 1.00 nor 2.00.
    Version(u16),
    /// A terminal, unit or clock with id 0.
    ZeroId,
    /// Two entities with this id.
    DuplicateId(u8),
    /// This id is referenced and missing.
    Missing(u8),
    /// This id is referenced as a clock and is not one.
    NotAClock(u8),
    /// Following sources from this id comes back to it.
    Loop(u8),
    /// More than a table holds.
    TooMany(Cap),
    /// A format with no channels, or a packet of no bytes. [`Device::parse`]
    /// skips an alt setting with this or a subslot, resolution or rate error
    /// and counts it in [`Device::skipped`].
    ZeroChannels,
    /// A subslot (subframe) size other than 1 to 4 bytes.
    BadSubslot(u8),
    /// A bit resolution of 0, or more than the subslot holds.
    BadResolution(u8),
    /// A sample rate of 0 or over [`MAX_RATE`].
    BadRate(u32),
    /// A UAC1 feature unit with bControlSize 0.
    BadControlSize,
    /// A RANGE reply with no subranges.
    EmptyRange,
    /// A RANGE reply's count needs more bytes than the reply holds.
    Overrun { count: u16, bytes: u16 },
    /// A range or subrange with its minimum over its maximum.
    BadRange,
    /// A reply shorter than its control's value.
    ShortReply,
    /// A bInterval outside 1 to 16.
    BadInterval(u8),
    /// A packet bigger than the endpoint takes.
    PacketTooBig { bytes: u32, max: u32 },
    /// A feedback value more than 1/8 off nominal, both in 16.16 frames per
    /// frame or microframe.
    Feedback { value: u32, nominal: u32 },
    /// No alt setting has the format asked for.
    NoFormat,
}

impl Error {
    /// A short text for log lines.
    pub fn text(self) -> &'static str {
        match self {
            Error::NotConfiguration => "not a configuration descriptor",
            Error::Truncated => "the configuration's length is wrong",
            Error::ZeroLength { .. } => "a descriptor of length 0",
            Error::Short { .. } => "a descriptor too short for its kind",
            Error::PastEnd { .. } => "a descriptor past the configuration",
            Error::NoControl => "no audio control interface",
            Error::Version(_) => "an audio class version not 1.0 or 2.0",
            Error::ZeroId => "an audio entity with id 0",
            Error::DuplicateId(_) => "two audio entities with one id",
            Error::Missing(_) => "an audio entity referenced and missing",
            Error::NotAClock(_) => "a clock reference to something else",
            Error::Loop(_) => "a loop in the audio graph",
            Error::TooMany(_) => "more than the driver keeps",
            Error::ZeroChannels => "a format with no channels",
            Error::BadSubslot(_) => "a bad subslot size",
            Error::BadResolution(_) => "a bad bit resolution",
            Error::BadRate(_) => "a bad sample rate",
            Error::BadControlSize => "a feature unit with no control size",
            Error::EmptyRange => "a range reply with no entries",
            Error::Overrun { .. } => "a range reply's count overruns it",
            Error::BadRange => "a range upside down",
            Error::ShortReply => "a reply too short",
            Error::BadInterval(_) => "a bad isochronous interval",
            Error::PacketTooBig { .. } => "a packet bigger than the endpoint",
            Error::Feedback { .. } => "feedback too far from nominal",
            Error::NoFormat => "no alt setting has the format",
        }
    }
}

/// A rate checked against 0 and [`MAX_RATE`].
pub(crate) fn rate(hz: u32) -> Result<u32, Error> {
    match hz {
        1..=MAX_RATE => Ok(hz),
        _ => Err(Error::BadRate(hz)),
    }
}
