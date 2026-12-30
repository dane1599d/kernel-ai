//! Sense data (SPC-4 4.5): fixed format (response codes 0x70 and 0x71) and
//! descriptor format (0x72 and 0x73).

use crate::Error;

/// Sense keys.
pub mod key {
    pub const NO_SENSE: u8 = 0x0;
    pub const RECOVERED_ERROR: u8 = 0x1;
    pub const NOT_READY: u8 = 0x2;
    pub const MEDIUM_ERROR: u8 = 0x3;
    pub const HARDWARE_ERROR: u8 = 0x4;
    pub const ILLEGAL_REQUEST: u8 = 0x5;
    pub const UNIT_ATTENTION: u8 = 0x6;
    pub const DATA_PROTECT: u8 = 0x7;
    pub const ABORTED_COMMAND: u8 = 0xB;
}

/// What a device said went wrong with a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sense {
    /// The sense key (0 to 15).
    pub key: u8,
    /// Additional sense code and qualifier (0 when the data has none).
    pub asc: u8,
    pub ascq: u8,
    /// The information field when it is marked valid (a failing LBA, usually).
    pub information: Option<u64>,
    /// A deferred error (response code 0x71 or 0x73).
    pub deferred: bool,
    /// In descriptor format.
    pub descriptor: bool,
}

/// The longest a sense reply can be: the 8-byte header and 255 more.
pub const MAX_SENSE: usize = 8 + 255;

impl Sense {
    pub fn parse(b: &[u8]) -> Result<Sense, Error> {
        Sense::parse_counted(b, &mut 0)
    }

    /// As [`Sense::parse`], adding the descriptors stepped over to `work`.
    pub fn parse_counted(b: &[u8], work: &mut u64) -> Result<Sense, Error> {
        if b.len() < 8 {
            return Err(Error::ShortData(b.len()));
        }
        let code = b[0] & 0x7F;
        if !(0x70..=0x73).contains(&code) {
            return Err(Error::BadSenseCode(b[0]));
        }
        // The additional length says how much follows byte 7; it must all be
        // in the buffer we were given.
        let total = 8 + usize::from(b[7]);
        if total > b.len() {
            return Err(Error::SenseLength);
        }
        let b = &b[..total];
        let mut s = Sense {
            key: b[if code < 0x72 { 2 } else { 1 }] & 0x0F,
            asc: 0,
            ascq: 0,
            information: None,
            deferred: code & 1 == 1,
            descriptor: code >= 0x72,
        };
        if !s.descriptor {
            if b[0] & 0x80 != 0 {
                s.information = Some(u64::from(u32::from_be_bytes([b[3], b[4], b[5], b[6]])));
            }
            if total >= 14 {
                (s.asc, s.ascq) = (b[12], b[13]);
            }
            return Ok(s);
        }
        (s.asc, s.ascq) = (b[2], b[3]);
        let mut at = 8;
        while at < total {
            *work += 1;
            // Each descriptor is a type, a length and that many bytes.
            if at + 2 > total || at + 2 + usize::from(b[at + 1]) > total {
                return Err(Error::SenseLength);
            }
            let n = usize::from(b[at + 1]);
            if b[at] == 0 && n == 0x0A && b[at + 2] & 0x80 != 0 && s.information.is_none() {
                let mut v = [0u8; 8];
                v.copy_from_slice(&b[at + 4..at + 12]);
                s.information = Some(u64::from_be_bytes(v));
            }
            at += 2 + n;
        }
        Ok(s)
    }

    /// The unit is not ready yet, or has just changed: worth asking again.
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.key,
            key::UNIT_ATTENTION | key::NOT_READY | key::NO_SENSE
        ) && self.asc != 0x3A // not "medium not present"
    }
}
