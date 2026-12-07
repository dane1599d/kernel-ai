//! The 48-byte packet: the client request, and a reply read into a [`Sample`].

use crate::rules::Rules;
use crate::time::{Span, Time, from_ntp};

/// Length of an NTP packet without extensions or a MAC.
pub const PACKET_LEN: usize = 48;

/// Why a reply was dropped. A dropped reply is never a clock reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The transmit nonce was zero (a zero timestamp means "unset").
    BadNonce,
    /// Not exactly 48 bytes (extensions, a MAC and NTS are not read).
    BadLength(usize),
    /// Version other than 3 or 4.
    BadVersion(u8),
    /// Mode other than 4 (server).
    BadMode(u8),
    /// The origin timestamp is not our transmit value: spoofed or stale.
    OriginMismatch,
    /// This query already had its answer (or its refusal).
    Replayed,
    /// Kiss-o'-Death (stratum 0).
    Kod(Kod),
    /// Stratum 16 or more.
    BadStratum(u8),
    /// Leap indicator 3: the server is not synchronised.
    Unsynchronized,
    /// Root delay negative or over the bound.
    RootDelay,
    /// Root dispersion over the bound.
    RootDispersion,
    /// Receive or transmit timestamp zero.
    ZeroTimestamp,
    /// A time before 1970.
    BeforeEpoch,
    /// The server's time is before the floor.
    BeforeFloor,
    /// The server sent before it received.
    ServerOrder,
    /// The local clock read earlier on receipt than on sending.
    ClockBackwards,
    /// The reply came more than `max_delay` after the request was sent.
    TooSlow,
    /// The delay (round trip less the server's hold) is negative or over
    /// `max_delay`.
    BadDelay,
    /// An offset or delay does not fit in 68 years.
    Overflow,
}

/// A Kiss-o'-Death code (the reference id of a stratum 0 reply).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kod {
    /// `RATE`: ask less often.
    Rate,
    /// `DENY`: the server will not serve us.
    Deny,
    /// `RSTR`: restricted, as DENY.
    Restrict,
    /// Any other four bytes.
    Other([u8; 4]),
}

impl Kod {
    /// True when this server must not be asked again (until a person or a long
    /// back-off says so): RATE, DENY and RSTR.
    pub fn stops_queries(self) -> bool {
        !matches!(self, Kod::Other(_))
    }
}

/// The server's leap warning (leap indicator 3 is an error).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Leap {
    None,
    /// The last minute of the day has 61 seconds.
    Insert,
    /// The last minute of the day has 59 seconds.
    Delete,
}

/// One server's reading: how far our clock is from it, and how sure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// The caller's id for the server (one vote per id).
    pub source: u32,
    /// Server time minus local time.
    pub offset: Span,
    /// Round trip less the server's own hold time.
    pub delay: Span,
    /// Half the server's root delay plus its root dispersion.
    pub root_distance: Span,
    pub stratum: u8,
    pub leap: Leap,
    /// The server's transmit time.
    pub server_time: Time,
}

/// An outstanding request to one server.
#[derive(Debug)]
pub struct Query {
    source: u32,
    nonce: u64,
    sent: Time,
    done: bool,
}

impl Query {
    /// A request to server `source`, sent at local time `sent`, carrying
    /// `nonce` (from a CSPRNG) as its transmit timestamp. The nonce is not our
    /// clock: a reply must echo it exactly, which a forger off the path cannot
    /// guess. Zero is refused.
    pub fn new(source: u32, nonce: u64, sent: Time) -> Result<Query, Error> {
        if nonce == 0 {
            return Err(Error::BadNonce);
        }
        Ok(Query {
            source,
            nonce,
            sent,
            done: false,
        })
    }

    pub fn source(&self) -> u32 {
        self.source
    }
    pub fn sent(&self) -> Time {
        self.sent
    }

    /// The datagram to send: version 4, mode 3, all else zero but the nonce.
    pub fn packet(&self) -> [u8; PACKET_LEN] {
        let mut p = [0u8; PACKET_LEN];
        p[0] = (4 << 3) | 3;
        p[40..48].copy_from_slice(&self.nonce.to_be_bytes());
        p
    }

    /// Reads `buf`, received at local time `received`, as the answer. A reply
    /// that is not ours (length, version, mode or origin wrong) leaves the
    /// query open for the real one; one that echoes the nonce ends it, good or
    /// bad, and any later reply is [`Error::Replayed`].
    pub fn reply(&mut self, buf: &[u8], received: Time, rules: &Rules) -> Result<Sample, Error> {
        if self.done {
            return Err(Error::Replayed);
        }
        if buf.len() != PACKET_LEN {
            return Err(Error::BadLength(buf.len()));
        }
        let version = (buf[0] >> 3) & 7;
        if version != 3 && version != 4 {
            return Err(Error::BadVersion(version));
        }
        let mode = buf[0] & 7;
        if mode != 4 {
            return Err(Error::BadMode(mode));
        }
        if be64(&buf[24..32]) != self.nonce {
            return Err(Error::OriginMismatch);
        }
        self.done = true;
        let rtt = received.checked_sub(self.sent).ok_or(Error::Overflow)?;
        if rtt.is_negative() {
            return Err(Error::ClockBackwards);
        }
        if rtt > rules.max_delay {
            return Err(Error::TooSlow);
        }
        self.read(buf, received, rules)
    }

    fn read(&self, buf: &[u8], received: Time, rules: &Rules) -> Result<Sample, Error> {
        let stratum = buf[1];
        if stratum == 0 {
            let id = [buf[12], buf[13], buf[14], buf[15]];
            return Err(Error::Kod(match &id {
                b"RATE" => Kod::Rate,
                b"DENY" => Kod::Deny,
                b"RSTR" => Kod::Restrict,
                _ => Kod::Other(id),
            }));
        }
        if stratum >= 16 {
            return Err(Error::BadStratum(stratum));
        }
        let leap = match buf[0] >> 6 {
            0 => Leap::None,
            1 => Leap::Insert,
            2 => Leap::Delete,
            _ => return Err(Error::Unsynchronized),
        };
        // Root delay is a signed 16.16, dispersion an unsigned 16.16.
        let rd = i64::from(be32(&buf[4..8]) as i32) << 16;
        let rdisp = i64::from(be32(&buf[8..12])) << 16;
        if rd < 0 || rd > rules.max_root_delay.raw() {
            return Err(Error::RootDelay);
        }
        if rdisp > rules.max_root_dispersion.raw() {
            return Err(Error::RootDispersion);
        }
        let (rx, tx) = (be64(&buf[32..40]), be64(&buf[40..48]));
        if rx == 0 || tx == 0 {
            return Err(Error::ZeroTimestamp);
        }
        // The era is the one nearest the later of our clock and the floor, so
        // a clock that is wrong by decades still reads the era right.
        let pivot = received.max(rules.floor);
        let t2 = from_ntp(rx, pivot).ok_or(Error::Overflow)?;
        let t3 = from_ntp(tx, pivot).ok_or(Error::Overflow)?;
        if t2.secs() < 0 || t3.secs() < 0 {
            return Err(Error::BeforeEpoch);
        }
        if t3 < rules.floor {
            return Err(Error::BeforeFloor);
        }
        if t3 < t2 {
            return Err(Error::ServerOrder);
        }
        let (q1, q2, q3, q4) = (self.sent.q(), t2.q(), t3.q(), received.q());
        let delay = (q4 - q1) - (q3 - q2);
        let offset = ((q2 - q1) + (q3 - q4)) / 2;
        let delay = Span::from_q(delay).ok_or(Error::Overflow)?;
        let offset = Span::from_q(offset).ok_or(Error::Overflow)?;
        if delay.is_negative() || delay > rules.max_delay {
            return Err(Error::BadDelay);
        }
        // Half of at most 2^32 (the bound) plus at most 2^32 (the bound) fits.
        let root_distance = Span::from_q(i128::from(rd / 2 + rdisp)).ok_or(Error::Overflow)?;
        Ok(Sample {
            source: self.source,
            offset,
            delay,
            root_distance,
            stratum,
            leap,
            server_time: t3,
        })
    }
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}
