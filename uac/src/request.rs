//! Class requests for sample rate, volume and mute, on xhci's 8-byte SETUP
//! packet, and their replies.
//!
//! UAC1 sets a stream's rate on its data endpoint and reads a control's
//! bounds with GET_MIN, GET_MAX and GET_RES; UAC2 sets it on the clock source
//! and reads bounds with one RANGE request. Volume is in 1/256 dB, signed.

use crate::stream::Rates;
use crate::{Cap, Error, MAX_RATES, Version, rate};
pub use xhci::descriptor::Request;

// UAC1 A.9: request codes.
const UAC1_SET_CUR: u8 = 0x01;
const UAC1_GET_CUR: u8 = 0x81;
const UAC1_GET_MIN: u8 = 0x82;
const UAC1_GET_MAX: u8 = 0x83;
const UAC1_GET_RES: u8 = 0x84;
// UAC2 A.14: request codes.
const UAC2_CUR: u8 = 0x01;
const UAC2_RANGE: u8 = 0x02;

/// The sampling frequency control: UAC1's endpoint control, UAC2's clock
/// source control; a clock selector's one control has the same number.
const SAMPLING_FREQ: u16 = 0x01;
const CLOCK_SELECTOR: u16 = 0x01;
// Feature unit controls, both versions.
const MUTE: u16 = 0x01;
const VOLUME: u16 = 0x02;

// bmRequestType: class requests to an interface or an endpoint.
const TO_INTERFACE: u8 = 0x21;
const FROM_INTERFACE: u8 = 0xA1;
const TO_ENDPOINT: u8 = 0x22;
const FROM_ENDPOINT: u8 = 0xA2;

/// The longest RANGE reply read for rates: a count and [`MAX_RATES`]
/// subranges of three 4-byte values.
pub const RATES_REPLY: u16 = 2 + 12 * MAX_RATES as u16;
/// The longest RANGE reply read for volume: a count and [`MAX_RATES`]
/// subranges of three 2-byte values.
pub const VOLUME_REPLY: u16 = 2 + 6 * MAX_RATES as u16;

fn setup(kind: u8, request: u8, value: u16, index: u16, length: u16) -> Request {
    let [v0, v1] = value.to_le_bytes();
    let [i0, i1] = index.to_le_bytes();
    let [l0, l1] = length.to_le_bytes();
    [kind, request, v0, v1, i0, i1, l0, l1]
}

/// A request with the bytes it sends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Out {
    pub setup: Request,
    data: [u8; 4],
    len: u8,
}

impl Out {
    fn new(kind: u8, request: u8, value: u16, index: u16, data: &[u8]) -> Self {
        let mut out = Self {
            setup: setup(kind, request, value, index, data.len() as u16),
            data: [0; 4],
            len: data.len() as u8,
        };
        out.data[..data.len()].copy_from_slice(data);
        out
    }

    pub fn data(&self) -> &[u8] {
        &self.data[..usize::from(self.len)]
    }
}

/// Where a stream's rate is set and read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateAt {
    /// UAC1: the data endpoint's address.
    Endpoint(u8),
    /// UAC2: the clock source and the AudioControl interface.
    Clock { id: u8, interface: u8 },
}

impl RateAt {
    fn place(self) -> (u8, u8, u16, usize) {
        match self {
            RateAt::Endpoint(address) => (TO_ENDPOINT, FROM_ENDPOINT, u16::from(address), 3),
            RateAt::Clock { id, interface } => (
                TO_INTERFACE,
                FROM_INTERFACE,
                u16::from_be_bytes([id, interface]),
                4,
            ),
        }
    }

    fn version(self) -> Version {
        match self {
            RateAt::Endpoint(_) => Version::Uac1,
            RateAt::Clock { .. } => Version::Uac2,
        }
    }
}

fn set_code(version: Version) -> u8 {
    match version {
        Version::Uac1 => UAC1_SET_CUR,
        Version::Uac2 => UAC2_CUR,
    }
}

fn cur_code(version: Version) -> u8 {
    match version {
        Version::Uac1 => UAC1_GET_CUR,
        Version::Uac2 => UAC2_CUR,
    }
}

/// SET_CUR of the sample rate: three bytes for UAC1, four for UAC2.
pub fn set_rate(at: RateAt, hz: u32) -> Result<Out, Error> {
    let (to, _, index, len) = at.place();
    let bytes = rate(hz)?.to_le_bytes();
    let request = set_code(at.version());
    Ok(Out::new(
        to,
        request,
        SAMPLING_FREQ << 8,
        index,
        &bytes[..len],
    ))
}

/// GET_CUR of the sample rate.
pub fn get_rate(at: RateAt) -> Request {
    let (_, from, index, len) = at.place();
    setup(
        from,
        cur_code(at.version()),
        SAMPLING_FREQ << 8,
        index,
        len as u16,
    )
}

/// UAC2's RANGE of a clock source's rates, read with [`rates_reply`].
pub fn rate_range(clock: u8, interface: u8) -> Request {
    setup(
        FROM_INTERFACE,
        UAC2_RANGE,
        SAMPLING_FREQ << 8,
        u16::from_be_bytes([clock, interface]),
        RATES_REPLY,
    )
}

/// UAC2's SET_CUR on a clock selector: which input (1-based) it takes.
pub fn select_clock(selector: u8, interface: u8, pin: u8) -> Out {
    let index = u16::from_be_bytes([selector, interface]);
    Out::new(TO_INTERFACE, UAC2_CUR, CLOCK_SELECTOR << 8, index, &[pin])
}

/// A feature unit control on one channel (0 is the master).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FeatureAt {
    pub version: Version,
    pub unit: u8,
    pub interface: u8,
    pub channel: u8,
}

impl FeatureAt {
    fn value(self, control: u16) -> u16 {
        control << 8 | u16::from(self.channel)
    }

    fn index(self) -> u16 {
        u16::from_be_bytes([self.unit, self.interface])
    }
}

/// What to read of a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Get {
    Cur,
    /// UAC1's GET_MIN, GET_MAX and GET_RES.
    Min,
    Max,
    Res,
    /// UAC2's RANGE, read with [`volume_range_reply`].
    Range,
}

pub fn set_mute(at: FeatureAt, on: bool) -> Out {
    let request = set_code(at.version);
    Out::new(
        TO_INTERFACE,
        request,
        at.value(MUTE),
        at.index(),
        &[u8::from(on)],
    )
}

pub fn get_mute(at: FeatureAt) -> Request {
    setup(
        FROM_INTERFACE,
        cur_code(at.version),
        at.value(MUTE),
        at.index(),
        1,
    )
}

/// SET_CUR of the volume in 1/256 dB.
pub fn set_volume(at: FeatureAt, volume: i16) -> Out {
    let request = set_code(at.version);
    let bytes = volume.to_le_bytes();
    Out::new(TO_INTERFACE, request, at.value(VOLUME), at.index(), &bytes)
}

/// A read of the volume. A version's own kinds only: UAC1 has no RANGE and
/// UAC2 no MIN, MAX or RES, and those give None.
pub fn get_volume(at: FeatureAt, get: Get) -> Option<Request> {
    let (request, length) = match (at.version, get) {
        (version, Get::Cur) => (cur_code(version), 2),
        (Version::Uac1, Get::Min) => (UAC1_GET_MIN, 2),
        (Version::Uac1, Get::Max) => (UAC1_GET_MAX, 2),
        (Version::Uac1, Get::Res) => (UAC1_GET_RES, 2),
        (Version::Uac2, Get::Range) => (UAC2_RANGE, VOLUME_REPLY),
        _ => return None,
    };
    Some(setup(
        FROM_INTERFACE,
        request,
        at.value(VOLUME),
        at.index(),
        length,
    ))
}

/// A rate read with [`get_rate`]: three bytes for UAC1, four for UAC2.
pub fn rate_reply(at: RateAt, bytes: &[u8]) -> Result<u32, Error> {
    let (_, _, _, len) = at.place();
    let value = bytes.get(..len).ok_or(Error::ShortReply)?;
    let mut word = [0; 4];
    word[..len].copy_from_slice(value);
    rate(u32::from_le_bytes(word))
}

pub fn mute_reply(bytes: &[u8]) -> Result<bool, Error> {
    bytes.first().map(|&b| b != 0).ok_or(Error::ShortReply)
}

/// A volume in 1/256 dB: GET_CUR, or UAC1's GET_MIN, GET_MAX or GET_RES.
pub fn volume_reply(bytes: &[u8]) -> Result<i16, Error> {
    match bytes {
        [lo, hi, ..] => Ok(i16::from_le_bytes([*lo, *hi])),
        _ => Err(Error::ShortReply),
    }
}

/// wNumSubRanges and the bytes its subranges need, checked against the reply.
fn subranges(bytes: &[u8], size: usize) -> Result<usize, Error> {
    let [lo, hi, ..] = bytes else {
        return Err(Error::ShortReply);
    };
    let count = u16::from_le_bytes([*lo, *hi]);
    let need = 2 + usize::from(count) * size;
    if need > bytes.len() {
        return Err(Error::Overrun {
            count,
            bytes: bytes.len().min(usize::from(u16::MAX)) as u16,
        });
    }
    match usize::from(count) {
        0 => Err(Error::EmptyRange),
        count if count > MAX_RATES => Err(Error::TooMany(Cap::Rates)),
        count => Ok(count),
    }
}

/// A UAC2 RANGE reply of rates: (min, max, res) per subrange, four bytes each.
pub fn rates_reply(bytes: &[u8]) -> Result<Rates, Error> {
    let count = subranges(bytes, 12)?;
    let mut rates = Rates::default();
    for at in 0..count {
        let word = |k: usize| {
            let from = 2 + 12 * at + 4 * k;
            u32::from_le_bytes([
                bytes[from],
                bytes[from + 1],
                bytes[from + 2],
                bytes[from + 3],
            ])
        };
        rates.push(word(0), word(1), word(2))?;
    }
    Ok(rates)
}

/// A volume's bounds and step, in 1/256 dB.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VolumeRange {
    pub min: i16,
    pub max: i16,
    pub res: i16,
}

/// A UAC2 RANGE reply of volume: the lowest minimum and highest maximum of
/// its subranges, and the first one's step.
pub fn volume_range_reply(bytes: &[u8]) -> Result<VolumeRange, Error> {
    let count = subranges(bytes, 6)?;
    let value = |at: usize, k: usize| {
        let from = 2 + 6 * at + 2 * k;
        i16::from_le_bytes([bytes[from], bytes[from + 1]])
    };
    let mut range = VolumeRange {
        min: i16::MAX,
        max: i16::MIN,
        res: value(0, 2),
    };
    for at in 0..count {
        let (min, max) = (value(at, 0), value(at, 1));
        if min > max {
            return Err(Error::BadRange);
        }
        range.min = range.min.min(min);
        range.max = range.max.max(max);
    }
    Ok(range)
}
