//! AudioStreaming alt settings: their format, rates and endpoints, and picking
//! one for a format.

use crate::walk::Desc;
use crate::{Cap, Error, MAX_RATES, Speed, Version, iso, rate};

// Class-specific AudioStreaming subtypes (UAC1 A.6, UAC2 A.10).
const AS_GENERAL: u8 = 1;
const FORMAT_TYPE: u8 = 2;
const FORMAT_TYPE_I: u8 = 1;
/// UAC1's wFormatTag for PCM; UAC2 sets bit 0 of bmFormats.
const PCM: u16 = 1;

/// Sample rates as (min, max, res) subranges, the shape of a UAC2 RANGE
/// reply: a single rate is (rate, rate, 0); a UAC1 continuous range is
/// (min, max, 1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rates {
    ranges: [(u32, u32, u32); MAX_RATES],
    count: u8,
}

impl Rates {
    pub fn ranges(&self) -> &[(u32, u32, u32)] {
        &self.ranges[..usize::from(self.count)]
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Whether `hz` is one of the rates.
    pub fn has(&self, hz: u32) -> bool {
        self.ranges().iter().any(|&(min, max, res)| {
            (min..=max).contains(&hz) && (min == max || res == 0 || (hz - min).is_multiple_of(res))
        })
    }

    /// Adds a subrange, each end checked as a rate.
    pub(crate) fn push(&mut self, min: u32, max: u32, res: u32) -> Result<(), Error> {
        rate(min)?;
        rate(max)?;
        if min > max {
            return Err(Error::BadRange);
        }
        if usize::from(self.count) == MAX_RATES {
            return Err(Error::TooMany(Cap::Rates));
        }
        self.ranges[usize::from(self.count)] = (min, max, res);
        self.count += 1;
        Ok(())
    }
}

/// An isochronous endpoint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub address: u8,
    /// bmAttributes: bits 2-3 the sync type (1 async, 2 adaptive, 3 sync),
    /// bits 4-5 the usage (0 data, 1 feedback, 2 implicit feedback data).
    pub attributes: u8,
    /// Bytes per transaction, bits 0-10 of wMaxPacketSize.
    pub max_packet: u16,
    /// Transactions per microframe past the first, bits 11-12.
    pub extra: u8,
    pub interval: u8,
}

impl Endpoint {
    pub fn is_in(&self) -> bool {
        self.address & 0x80 != 0
    }

    /// Whether the device runs its own clock and wants feedback.
    pub fn asynchronous(&self) -> bool {
        (self.attributes >> 2) & 3 == 1
    }

    /// The most bytes one service interval carries.
    pub fn capacity(&self) -> u32 {
        u32::from(self.max_packet) * (u32::from(self.extra) + 1)
    }
}

/// One AudioStreaming alt setting with a Type I PCM format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AltSetting {
    pub interface: u8,
    pub alt: u8,
    /// The terminal the stream is linked to (bTerminalLink).
    pub terminal: u8,
    pub channels: u8,
    /// Bytes per sample (bSubframeSize, bSubslotSize).
    pub subslot: u8,
    /// Bits used of each sample.
    pub bits: u8,
    /// UAC1's rates from the format descriptor; empty for UAC2, whose rates
    /// come from the terminal's clock.
    pub rates: Rates,
    pub data: Endpoint,
    pub feedback: Option<Endpoint>,
}

/// An alt setting being read: what its descriptors have said so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Pending {
    interface: u8,
    alt: u8,
    terminal: Option<u8>,
    pcm: bool,
    channels: u8,
    format: Option<(u8, u8)>,
    rates: Rates,
    data: Option<Endpoint>,
    /// The data endpoint's bSynchAddress (UAC1).
    synch: u8,
    feedback: Option<Endpoint>,
}

impl Pending {
    pub fn new(interface: u8, alt: u8) -> Self {
        Self {
            interface,
            alt,
            terminal: None,
            pcm: false,
            channels: 0,
            format: None,
            rates: Rates::default(),
            data: None,
            synch: 0,
            feedback: None,
        }
    }

    /// A class-specific AudioStreaming interface descriptor.
    pub fn class(&mut self, desc: &Desc, version: Version) -> Result<(), Error> {
        let subtype = desc.need(3)?[2];
        match (subtype, version) {
            (AS_GENERAL, Version::Uac1) => {
                desc.need(7)?;
                self.terminal = Some(desc.body[3]);
                self.pcm = desc.u16(5) == PCM;
            }
            (AS_GENERAL, Version::Uac2) => {
                desc.need(16)?;
                self.terminal = Some(desc.body[3]);
                self.pcm = desc.body[5] == FORMAT_TYPE_I && desc.u32(6) & 1 != 0;
                self.channels = desc.body[10];
            }
            (FORMAT_TYPE, Version::Uac1) => {
                if desc.need(8)?[3] != FORMAT_TYPE_I {
                    self.pcm = false;
                    return Ok(());
                }
                self.channels = desc.body[4];
                self.format = Some(format(desc.body[5], desc.body[6])?);
                self.rates = uac1_rates(desc)?;
            }
            (FORMAT_TYPE, Version::Uac2) => {
                if desc.need(6)?[3] != FORMAT_TYPE_I {
                    self.pcm = false;
                    return Ok(());
                }
                self.format = Some(format(desc.body[4], desc.body[5])?);
            }
            _ => {}
        }
        Ok(())
    }

    /// A standard endpoint descriptor: the first isochronous one carries the
    /// data, the next is its feedback if it says so or the data one named it.
    pub fn endpoint(&mut self, desc: &Desc) -> Result<(), Error> {
        let body = desc.need(7)?;
        if body[3] & 3 != 1 {
            return Ok(());
        }
        let size = desc.u16(4);
        let endpoint = Endpoint {
            address: body[2],
            attributes: body[3],
            max_packet: size & 0x7FF,
            extra: ((size >> 11) & 3) as u8,
            interval: body[6],
        };
        let usage = (body[3] >> 4) & 3;
        match self.data {
            None if usage != 1 => {
                self.data = Some(endpoint);
                self.synch = body.get(8).copied().unwrap_or(0);
            }
            Some(_)
                if self.feedback.is_none()
                    && endpoint.is_in()
                    && (usage == 1 || endpoint.address == self.synch) =>
            {
                self.feedback = Some(endpoint)
            }
            _ => {}
        }
        Ok(())
    }

    /// The alt setting, if it is a complete Type I PCM one.
    pub fn done(self) -> Result<Option<AltSetting>, Error> {
        let (Some(terminal), Some((subslot, bits)), Some(data), true) =
            (self.terminal, self.format, self.data, self.pcm)
        else {
            return Ok(None);
        };
        if self.channels == 0 {
            return Err(Error::ZeroChannels);
        }
        Ok(Some(AltSetting {
            interface: self.interface,
            alt: self.alt,
            terminal,
            channels: self.channels,
            subslot,
            bits,
            rates: self.rates,
            data,
            feedback: self.feedback,
        }))
    }
}

/// A subslot of 1 to 4 bytes and a resolution that fits it.
fn format(subslot: u8, bits: u8) -> Result<(u8, u8), Error> {
    if !(1..=4).contains(&subslot) {
        return Err(Error::BadSubslot(subslot));
    }
    if bits == 0 || bits > subslot * 8 {
        return Err(Error::BadResolution(bits));
    }
    Ok((subslot, bits))
}

/// UAC1's bSamFreqType and its table: 0 for a continuous range, else that
/// many discrete rates, three bytes each.
fn uac1_rates(desc: &Desc) -> Result<Rates, Error> {
    let mut rates = Rates::default();
    match usize::from(desc.body[7]) {
        0 => {
            desc.need(14)?;
            let (min, max) = (desc.u24(8), desc.u24(11));
            if min > max {
                return Err(Error::BadRange);
            }
            rates.push(min, max, 1)?;
        }
        count if count > MAX_RATES => return Err(Error::TooMany(Cap::Rates)),
        count => {
            desc.need(8 + 3 * count)?;
            for at in 0..count {
                let hz = desc.u24(8 + 3 * at);
                rates.push(hz, hz, 0)?;
            }
        }
    }
    Ok(rates)
}

/// The format a stream wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Want {
    pub rate: u32,
    pub channels: u8,
    /// 16 or 24: matched against the alt setting's bit resolution.
    pub bits: u8,
    /// Host to device (an OUT data endpoint), else device to host.
    pub playback: bool,
    pub speed: Speed,
}

/// The alt setting picked for a [`Want`], and what to set up for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub setting: AltSetting,
    /// UAC2: the clock source to set the rate on. UAC1 sets it on the data
    /// endpoint instead.
    pub clock: Option<u8>,
    /// Bytes of one frame: channels times the subslot.
    pub frame_bytes: u32,
}

/// Picks among `alts`: the direction, channels and bits must match, the rate
/// must be one of the alt's (UAC1) or its clock's (`clock_rates`, UAC2), and
/// the endpoint must carry the rate's largest packet. Of those, the smallest
/// subslot wins, then the lowest interface and alt.
pub(crate) fn pick<'a>(
    alts: impl Iterator<Item = &'a AltSetting>,
    want: &Want,
    clock_for: impl Fn(&AltSetting) -> Option<u8>,
    clock_rates: impl Fn(u8) -> Option<Rates>,
) -> Result<Choice, Error> {
    let mut best: Option<Choice> = None;
    for setting in alts {
        let matches = setting.data.is_in() != want.playback
            && setting.channels == want.channels
            && setting.bits == want.bits;
        if !matches {
            continue;
        }
        let clock = clock_for(setting);
        let rates = match clock {
            Some(id) => clock_rates(id).unwrap_or_default(),
            None => setting.rates,
        };
        if !rates.has(want.rate) {
            continue;
        }
        let frame_bytes = u32::from(setting.channels) * u32::from(setting.subslot);
        if iso::Pacer::new(want.rate, want.speed, &setting.data, frame_bytes).is_err() {
            continue;
        }
        let better = best.is_none_or(|old| {
            (setting.subslot, setting.interface, setting.alt)
                < (old.setting.subslot, old.setting.interface, old.setting.alt)
        });
        if better {
            best = Some(Choice {
                setting: *setting,
                clock,
                frame_bytes,
            });
        }
    }
    best.ok_or(Error::NoFormat)
}
