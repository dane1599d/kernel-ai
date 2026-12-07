//! The walk over a configuration descriptor, one descriptor at a time, with
//! each bLength checked before its bytes are read.

use crate::Error;
use xhci::descriptor::{CONFIGURATION, CONFIGURATION_BYTES};

/// One descriptor: where it starts and its bytes, bLength of them.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Desc<'a> {
    pub at: u16,
    pub body: &'a [u8],
}

impl Desc<'_> {
    pub fn kind(&self) -> u8 {
        self.body[1]
    }

    /// The body when it is at least `len` bytes, else [`Error::Short`].
    pub fn need(&self, len: usize) -> Result<&[u8], Error> {
        match self.body.len() >= len {
            true => Ok(self.body),
            false => Err(Error::Short { at: self.at }),
        }
    }

    pub fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.body[at], self.body[at + 1]])
    }

    pub fn u24(&self, at: usize) -> u32 {
        u32::from_le_bytes([self.body[at], self.body[at + 1], self.body[at + 2], 0])
    }

    pub fn u32(&self, at: usize) -> u32 {
        u32::from_le_bytes([
            self.body[at],
            self.body[at + 1],
            self.body[at + 2],
            self.body[at + 3],
        ])
    }
}

/// The descriptors of a configuration, the configuration's own first.
pub(crate) struct Walk<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Walk<'a> {
    /// Checks the configuration descriptor and its wTotalLength, which must
    /// lie within `bytes`; bytes past it are not looked at.
    pub fn new(bytes: &'a [u8]) -> Result<Self, Error> {
        let head = usize::from(CONFIGURATION_BYTES);
        if bytes.len() < head || bytes[1] != CONFIGURATION || usize::from(bytes[0]) < head {
            return Err(Error::NotConfiguration);
        }
        let total = usize::from(u16::from_le_bytes([bytes[2], bytes[3]]));
        if total < head || total > bytes.len() {
            return Err(Error::Truncated);
        }
        Ok(Self {
            bytes: &bytes[..total],
            at: 0,
        })
    }
}

impl<'a> Iterator for Walk<'a> {
    type Item = Result<Desc<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let at = self.at;
        let len = usize::from(*self.bytes.get(at)?);
        // wTotalLength is a u16 and `at` lies under it.
        let here = at as u16;
        if len == 0 {
            self.at = self.bytes.len();
            return Some(Err(Error::ZeroLength { at: here }));
        }
        if len < 2 {
            self.at = self.bytes.len();
            return Some(Err(Error::Short { at: here }));
        }
        let Some(body) = self.bytes.get(at..at + len) else {
            self.at = self.bytes.len();
            return Some(Err(Error::PastEnd { at: here }));
        };
        self.at = at + len;
        Some(Ok(Desc { at: here, body }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec::Vec;

    fn config(rest: &[u8]) -> Vec<u8> {
        let total = (9 + rest.len()) as u16;
        let mut bytes = std::vec![9, 2, total as u8, (total >> 8) as u8, 1, 1, 0, 0x80, 50];
        bytes.extend_from_slice(rest);
        bytes
    }

    #[test]
    fn the_walk_stops_at_every_bad_length() {
        fn walked(bytes: &[u8]) -> Vec<Result<Desc<'_>, Error>> {
            Walk::new(bytes).unwrap().collect()
        }
        let good = config(&[3, 0x24, 1]);
        let all = walked(&good);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1].as_ref().unwrap().at, 9);
        assert_eq!(
            walked(&config(&[0, 0x24]))[1].as_ref().unwrap_err(),
            &Error::ZeroLength { at: 9 }
        );
        assert_eq!(
            walked(&config(&[1, 0x24]))[1].as_ref().unwrap_err(),
            &Error::Short { at: 9 }
        );
        assert_eq!(
            walked(&config(&[4, 0x24]))[1].as_ref().unwrap_err(),
            &Error::PastEnd { at: 9 }
        );
        assert_eq!(walked(&config(&[0, 0x24])).len(), 2);
    }

    #[test]
    fn the_configuration_must_hold_its_total() {
        let mut bytes = config(&[3, 0x24, 1]);
        bytes[2] = 13;
        assert_eq!(Walk::new(&bytes).err(), Some(Error::Truncated));
        bytes[2] = 8;
        assert_eq!(Walk::new(&bytes).err(), Some(Error::Truncated));
        bytes[1] = 4;
        assert_eq!(Walk::new(&bytes).err(), Some(Error::NotConfiguration));
        assert_eq!(Walk::new(&[]).err(), Some(Error::NotConfiguration));
    }
}
