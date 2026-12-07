//! Isochronous timing: how many frames each packet carries, and async
//! feedback.
//!
//! A full-speed endpoint is served every 2^(bInterval-1) 1 ms frames, a
//! high-speed one every 2^(bInterval-1) 125 us microframes. Each packet
//! carries the frames due by its end: an exact running sum, so 44.1 kHz at
//! one packet a millisecond is nine packets of 44 and one of 45, and a
//! second's packets always sum to the rate. An async endpoint's feedback
//! replaces the nominal rate with the device's own, checked to be within
//! 1/8 of nominal.

use crate::stream::Endpoint;
use crate::{Error, Speed, rate};

/// Frames (or microframes) per second.
fn units(speed: Speed) -> u64 {
    match speed {
        Speed::Full => 1_000,
        Speed::High => 8_000,
    }
}

/// Frames or microframes between packets, from bInterval (1 to 16).
pub fn period(interval: u8) -> Result<u64, Error> {
    match interval {
        1..=16 => Ok(1 << (interval - 1)),
        _ => Err(Error::BadInterval(interval)),
    }
}

/// Decodes an async feedback value to 16.16 frames per frame or microframe:
/// 10.14 in three bytes at full speed, 16.16 in four at high speed.
///
/// Some full-speed devices send four bytes of 16.16 instead. Only the first
/// three are read, as 10.14, which gives four times the true rate (the top
/// byte is 0 below 256 frames a frame): far outside 1/8 of nominal, so
/// [`Pacer::feedback`] refuses it and keeps the rate it had. Such a device
/// is paced at nominal, never at a wrong rate.
pub fn feedback(speed: Speed, bytes: &[u8]) -> Result<u32, Error> {
    match (speed, bytes) {
        (Speed::Full, [a, b, c, ..]) => Ok(u32::from_le_bytes([*a, *b, *c, 0]) << 2),
        (Speed::High, [a, b, c, d, ..]) => Ok(u32::from_le_bytes([*a, *b, *c, *d])),
        _ => Err(Error::ShortReply),
    }
}

/// The frame count of each packet in turn, as an exact fraction: `step`
/// frames over `per` are due each packet, and `owed` carries the remainder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pacer {
    step: u64,
    per: u64,
    owed: u64,
    period: u64,
    /// The nominal rate in 16.16 frames per frame or microframe.
    nominal: u64,
    frame_bytes: u32,
    capacity: u32,
}

impl Pacer {
    /// A pacer at the nominal `hz` on `endpoint`, whose packets must fit its
    /// wMaxPacketSize.
    pub fn new(
        hz: u32,
        speed: Speed,
        endpoint: &Endpoint,
        frame_bytes: u32,
    ) -> Result<Self, Error> {
        let hz = u64::from(rate(hz)?);
        if frame_bytes == 0 {
            return Err(Error::ZeroChannels);
        }
        let period = period(endpoint.interval)?;
        let per = units(speed);
        let pacer = Self {
            step: hz * period,
            per,
            owed: 0,
            period,
            nominal: (hz << 16) / per,
            frame_bytes,
            capacity: endpoint.capacity(),
        };
        pacer.fits(pacer.step, pacer.per)?;
        Ok(pacer)
    }

    /// The largest packet `step / per` makes must fit the endpoint.
    fn fits(&self, step: u64, per: u64) -> Result<(), Error> {
        let bytes = step.div_ceil(per) * u64::from(self.frame_bytes);
        let max = self.capacity;
        match bytes <= u64::from(max) {
            true => Ok(()),
            false => Err(Error::PacketTooBig {
                bytes: bytes.min(u64::from(u32::MAX)) as u32,
                max,
            }),
        }
    }

    /// The next packet's frame count.
    pub fn next_frames(&mut self) -> u32 {
        self.owed += self.step;
        let frames = self.owed / self.per;
        self.owed -= frames * self.per;
        frames as u32
    }

    /// The next packet's size in bytes.
    pub fn next_bytes(&mut self) -> u32 {
        self.next_frames() * self.frame_bytes
    }

    pub fn frame_bytes(&self) -> u32 {
        self.frame_bytes
    }

    /// Takes a decoded feedback value (16.16, see [`feedback`]) as the rate
    /// from here on. A value more than 1/8 off nominal, or one whose packets
    /// would not fit, is refused and the pacer kept as it was.
    pub fn feedback(&mut self, value: u32) -> Result<(), Error> {
        let off = u64::from(value).abs_diff(self.nominal);
        if off * 8 > self.nominal {
            return Err(Error::Feedback {
                value,
                nominal: self.nominal.min(u64::from(u32::MAX)) as u32,
            });
        }
        let step = u64::from(value) * self.period;
        self.fits(step, 1 << 16)?;
        // The remainder owed is kept, scaled to the new denominator.
        self.owed = (self.owed << 16) / self.per;
        self.step = step;
        self.per = 1 << 16;
        Ok(())
    }
}
