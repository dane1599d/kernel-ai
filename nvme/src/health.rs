//! The SMART/Health log page and the asynchronous events that say when to read
//! it (plan 6.4 H-2's data safety; NVMe Base 2.0, 5.2 and 5.16.1.3).
//!
//! [`Health::parse`] reads the log page (02h): the critical warning bits, the
//! composite temperature, the spare, how much of its rated life the drive has
//! used, and its media errors and unsafe shutdowns. A temperature of 0 or
//! 0xFFFF is no reading. A percentage used past 100 is kept as the drive gave
//! it and shown as "100+".
//!
//! [`Events`] keeps Asynchronous Event Requests outstanding, as many as the
//! controller takes (AERL + 1, at most [`MAX_OUTSTANDING`]). When one
//! completes, its dword 0 says the event's type, information and log page;
//! the page is read with RAE clear, which clears the event, and one request
//! is sent again in its place. An event of a type this driver does not know
//! has no page read and is still re-armed. More than [`STORM_LIMIT`]
//! completions in [`STORM_WINDOW_US`] is a storm: nothing more is re-armed,
//! and the storm is reported once. A failed request (aborted when the queue
//! goes, or over the limit) is not re-armed.
//!
//! The commands go through [`Admin`], the kernel's admin queue or a test's
//! fake, as Identify goes through `namespaces::Identify`.

use crate::command::Completion;
use core::fmt;

/// The SMART/Health log page's identifier, its length, and the NSID that
/// asks for the whole controller.
pub const SMART_LOG: u8 = 0x02;
pub const SMART_BYTES: usize = 512;
pub const ALL_NAMESPACES: u32 = u32::MAX;

/// The most Asynchronous Event Requests kept outstanding, whatever AERL says.
pub const MAX_OUTSTANDING: u8 = 4;
/// Completions in a window past which re-arming stops.
pub const STORM_LIMIT: u32 = 16;
pub const STORM_WINDOW_US: u64 = 1_000_000;

/// Where the commands go: the kernel's admin queue, or a test's fake.
pub trait Admin {
    type Error;
    /// Get Log Page `lid` for `nsid`, `bytes` long, with RAE clear; the
    /// bytes the controller wrote.
    fn log_page(&mut self, lid: u8, nsid: u32, bytes: usize) -> Result<&[u8], Self::Error>;
    /// Submits one Asynchronous Event Request; it is not waited for.
    fn async_event_request(&mut self) -> Result<(), Self::Error>;
}

/// The critical warning byte (log page 02h byte 0).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Critical(pub u8);

impl Critical {
    /// The available spare is below its threshold.
    pub const SPARE: u8 = 1 << 0;
    /// The temperature is past a threshold.
    pub const TEMPERATURE: u8 = 1 << 1;
    /// Reliability is degraded by media or internal errors.
    pub const RELIABILITY: u8 = 1 << 2;
    /// The media is read-only.
    pub const READ_ONLY: u8 = 1 << 3;
    /// The volatile memory backup has failed.
    pub const VOLATILE_BACKUP: u8 = 1 << 4;

    const NAMES: [(u8, &'static str); 5] = [
        (Self::SPARE, "spare low"),
        (Self::TEMPERATURE, "temperature"),
        (Self::RELIABILITY, "reliability degraded"),
        (Self::READ_ONLY, "read-only"),
        (Self::VOLATILE_BACKUP, "volatile backup failed"),
    ];

    pub fn any(self) -> bool {
        self.0 != 0
    }

    pub fn has(self, bit: u8) -> bool {
        self.0 & bit != 0
    }
}

impl fmt::Display for Critical {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.any() {
            return f.write_str("none");
        }
        let mut first = true;
        for (bit, name) in Self::NAMES {
            if self.has(bit) {
                f.write_str(if first { "" } else { ", " })?;
                f.write_str(name)?;
                first = false;
            }
        }
        // Bits 5 to 7: newer or reserved ones, shown as they are.
        let rest = self.0 & !0x1F;
        if rest != 0 {
            write!(f, "{}bits {rest:#04x}", if first { "" } else { ", " })?;
        }
        Ok(())
    }
}

/// What the driver takes from the SMART/Health log page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Health {
    pub critical: Critical,
    /// The composite temperature in kelvin; None for 0 or 0xFFFF.
    pub kelvin: Option<u16>,
    /// The spare left, and the threshold below which it warns, in percent.
    pub available_spare: u8,
    pub spare_threshold: u8,
    /// The rated life used, in percent; may pass 100.
    pub percentage_used: u8,
    pub media_errors: u128,
    pub unsafe_shutdowns: u128,
    pub power_cycles: u128,
    pub power_on_hours: u128,
}

/// Why a log page was not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogError<E> {
    /// Get Log Page failed.
    Failed(E),
    /// The page is shorter than its fields: this many bytes.
    Short(usize),
}

fn u128_at(page: &[u8], at: usize) -> u128 {
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&page[at..at + 16]);
    u128::from_le_bytes(bytes)
}

impl Health {
    /// The SMART/Health page: all [`SMART_BYTES`] of it, or Short.
    pub fn parse<E>(page: &[u8]) -> Result<Self, LogError<E>> {
        if page.len() < SMART_BYTES {
            return Err(LogError::Short(page.len()));
        }
        let kelvin = u16::from_le_bytes([page[1], page[2]]);
        Ok(Self {
            critical: Critical(page[0]),
            kelvin: (kelvin != 0 && kelvin != u16::MAX).then_some(kelvin),
            available_spare: page[3],
            spare_threshold: page[4],
            percentage_used: page[5],
            power_cycles: u128_at(page, 112),
            power_on_hours: u128_at(page, 128),
            unsafe_shutdowns: u128_at(page, 144),
            media_errors: u128_at(page, 160),
        })
    }

    /// The temperature in whole degrees Celsius.
    pub fn celsius(&self) -> Option<i32> {
        self.kelvin.map(|k| i32::from(k) - 273)
    }
}

impl fmt::Display for Health {
    /// One line: "critical warning none, 35 C, spare 100% (warns below
    /// 10%), 3% used, 0 media errors, 2 unsafe shutdowns".
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "critical warning {}, ", self.critical)?;
        match self.celsius() {
            Some(c) => write!(f, "{c} C, ")?,
            None => f.write_str("no temperature, ")?,
        }
        write!(
            f,
            "spare {}% (warns below {}%), ",
            self.available_spare, self.spare_threshold
        )?;
        match self.percentage_used {
            0..=100 => write!(f, "{}% used, ", self.percentage_used)?,
            _ => f.write_str("100+% used, ")?,
        }
        write!(
            f,
            "{} media errors, {} unsafe shutdowns",
            self.media_errors, self.unsafe_shutdowns
        )
    }
}

/// Reads the controller's SMART/Health page.
pub fn read<A: Admin>(admin: &mut A) -> Result<Health, LogError<A::Error>> {
    let page = admin
        .log_page(SMART_LOG, ALL_NAMESPACES, SMART_BYTES)
        .map_err(LogError::Failed)?;
    Health::parse(page)
}

/// An asynchronous event's type (NVMe Base 2.0, figure 146).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Error,
    Health,
    Notice,
    CommandSet,
    Vendor,
    /// A type the driver does not know: 3, 4 or 5.
    Unknown(u8),
}

/// One asynchronous event, from its completion's dword 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    /// Asynchronous Event Information: what in particular.
    pub info: u8,
    /// The log page that tells more, and whose read clears the event.
    pub log: u8,
}

impl Event {
    pub fn decode(dword0: u32) -> Self {
        let kind = match (dword0 & 0x7) as u8 {
            0 => Kind::Error,
            1 => Kind::Health,
            2 => Kind::Notice,
            6 => Kind::CommandSet,
            7 => Kind::Vendor,
            other => Kind::Unknown(other),
        };
        Self {
            kind,
            info: (dword0 >> 8) as u8,
            log: (dword0 >> 16) as u8,
        }
    }

    /// How much of its log page is read to clear it: an error log entry is
    /// 64 bytes, the changed namespace list 4 KiB, and the rest one SMART
    /// page's worth.
    pub fn log_bytes(&self) -> usize {
        match self.log {
            0x01 => 64,
            0x04 => 4096,
            _ => SMART_BYTES,
        }
    }
}

/// What came of one Asynchronous Event Request's completion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Handled<E> {
    /// The event, when the request completed with one.
    pub event: Option<Event>,
    /// The request failed with this status: not re-armed.
    pub failed: Option<u16>,
    /// For a health event on the SMART page: what it says.
    pub health: Option<Result<Health, LogError<E>>>,
    /// The log read that clears the event failed.
    pub log_failed: Option<E>,
    /// Another request went out in its place.
    pub rearmed: bool,
    /// The first completion past the storm limit: re-arming stops here.
    pub storm: bool,
}

/// The Asynchronous Event Requests kept outstanding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Events {
    limit: u8,
    outstanding: u8,
    window: u64,
    count: u32,
    stormed: bool,
}

impl Events {
    /// For a controller whose Identify gives AERL `aer_limit`.
    pub fn new(aer_limit: u8) -> Self {
        let limit = (u16::from(aer_limit) + 1).min(u16::from(MAX_OUTSTANDING)) as u8;
        Self {
            limit,
            outstanding: 0,
            window: 0,
            count: 0,
            stormed: false,
        }
    }

    /// Sends requests until [`limit`](Self::limit) are outstanding (none
    /// after a storm); how many went.
    pub fn arm<A: Admin>(&mut self, admin: &mut A) -> Result<u8, A::Error> {
        let mut sent = 0;
        while !self.stormed && self.outstanding < self.limit {
            admin.async_event_request()?;
            self.outstanding += 1;
            sent += 1;
        }
        Ok(sent)
    }

    /// One request's completion, with its dword 0, at `now_us`: its event's
    /// log page read to clear it, and a request sent in its place.
    pub fn completed<A: Admin>(
        &mut self,
        admin: &mut A,
        completion: &Completion,
        dword0: u32,
        now_us: u64,
    ) -> Handled<A::Error> {
        self.outstanding = self.outstanding.saturating_sub(1);
        let mut handled = Handled {
            event: None,
            failed: None,
            health: None,
            log_failed: None,
            rearmed: false,
            storm: false,
        };
        if !completion.ok() {
            handled.failed = Some(completion.status);
            return handled;
        }
        let event = Event::decode(dword0);
        handled.event = Some(event);
        if !matches!(event.kind, Kind::Unknown(_)) {
            match admin.log_page(event.log, ALL_NAMESPACES, event.log_bytes()) {
                Ok(page) if event.kind == Kind::Health && event.log == SMART_LOG => {
                    handled.health = Some(Health::parse(page));
                }
                Ok(_) => {}
                Err(error) => handled.log_failed = Some(error),
            }
        }
        if now_us.saturating_sub(self.window) >= STORM_WINDOW_US || now_us < self.window {
            self.window = now_us;
            self.count = 0;
        }
        self.count = self.count.saturating_add(1);
        if self.count > STORM_LIMIT {
            handled.storm = !self.stormed;
            self.stormed = true;
            return handled;
        }
        if admin.async_event_request().is_ok() {
            self.outstanding += 1;
            handled.rearmed = true;
        }
        handled
    }

    /// Requests the controller takes at once, as kept here.
    pub fn limit(&self) -> u8 {
        self.limit
    }

    pub fn outstanding(&self) -> u8 {
        self.outstanding
    }

    /// Whether a storm stopped re-arming.
    pub fn stormed(&self) -> bool {
        self.stormed
    }
}

#[cfg(test)]
mod tests;
