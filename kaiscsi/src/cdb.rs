//! Command descriptor blocks (SPC-4, SBC-3) and the fixed-size replies.

use crate::Error;

/// A CDB of 1 to 16 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cdb {
    bytes: [u8; 16],
    len: u8,
}

impl Cdb {
    fn new(b: &[u8]) -> Cdb {
        let mut bytes = [0u8; 16];
        bytes[..b.len()].copy_from_slice(b);
        Cdb {
            bytes,
            len: b.len() as u8,
        }
    }

    pub fn from_slice(b: &[u8]) -> Result<Cdb, Error> {
        if b.is_empty() || b.len() > 16 {
            return Err(Error::BadCdbLength(b.len()));
        }
        Ok(Cdb::new(b))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }

    pub fn len(&self) -> usize {
        self.len as usize
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn opcode(&self) -> u8 {
        self.bytes[0]
    }
}

/// Opcodes.
pub mod op {
    pub const TEST_UNIT_READY: u8 = 0x00;
    pub const REQUEST_SENSE: u8 = 0x03;
    pub const INQUIRY: u8 = 0x12;
    pub const MODE_SENSE_6: u8 = 0x1A;
    pub const READ_CAPACITY_10: u8 = 0x25;
    pub const READ_10: u8 = 0x28;
    pub const WRITE_10: u8 = 0x2A;
    pub const SYNCHRONIZE_CACHE_10: u8 = 0x35;
    pub const READ_16: u8 = 0x88;
    pub const WRITE_16: u8 = 0x8A;
    /// SERVICE ACTION IN(16), with service action 0x10 for READ CAPACITY(16).
    pub const SERVICE_ACTION_IN_16: u8 = 0x9E;
}

pub fn test_unit_ready() -> Cdb {
    Cdb::new(&[op::TEST_UNIT_READY, 0, 0, 0, 0, 0])
}

/// Standard INQUIRY asking for `alloc` bytes.
pub fn inquiry(alloc: u16) -> Cdb {
    let a = alloc.to_be_bytes();
    Cdb::new(&[op::INQUIRY, 0, 0, a[0], a[1], 0])
}

pub fn request_sense(alloc: u8) -> Cdb {
    Cdb::new(&[op::REQUEST_SENSE, 0, 0, 0, alloc, 0])
}

pub fn read_capacity_10() -> Cdb {
    Cdb::new(&[op::READ_CAPACITY_10, 0, 0, 0, 0, 0, 0, 0, 0, 0])
}

/// READ CAPACITY(16) asking for `alloc` bytes.
pub fn read_capacity_16(alloc: u32) -> Cdb {
    let mut c = [0u8; 16];
    c[0] = op::SERVICE_ACTION_IN_16;
    c[1] = 0x10;
    c[10..14].copy_from_slice(&alloc.to_be_bytes());
    Cdb::new(&c)
}

/// MODE SENSE(6), block descriptors off, for `page` (0x3F is all pages).
pub fn mode_sense_6(page: u8, alloc: u8) -> Cdb {
    Cdb::new(&[op::MODE_SENSE_6, 0x08, page & 0x3F, 0, alloc, 0])
}

/// SYNCHRONIZE CACHE(10) for the whole medium (LBA 0, 0 blocks).
pub fn synchronize_cache() -> Cdb {
    Cdb::new(&[op::SYNCHRONIZE_CACHE_10, 0, 0, 0, 0, 0, 0, 0, 0, 0])
}

fn rw(write: bool, lba: u64, blocks: u32) -> Cdb {
    // The 10-byte form when the whole range lies below LBA 2^32 and the count
    // fits it, as most sticks want; a range that reaches 2^32 goes in 16 bytes,
    // so no firmware works out its end in 32 bits and wraps to LBA 0.
    let inside = lba
        .checked_add(u64::from(blocks))
        .is_some_and(|e| e <= 1 << 32);
    if let (true, Ok(l), Ok(n)) = (inside, u32::try_from(lba), u16::try_from(blocks)) {
        let mut c = [0u8; 10];
        c[0] = if write { op::WRITE_10 } else { op::READ_10 };
        c[2..6].copy_from_slice(&l.to_be_bytes());
        c[7..9].copy_from_slice(&n.to_be_bytes());
        return Cdb::new(&c);
    }
    let mut c = [0u8; 16];
    c[0] = if write { op::WRITE_16 } else { op::READ_16 };
    c[2..10].copy_from_slice(&lba.to_be_bytes());
    c[10..14].copy_from_slice(&blocks.to_be_bytes());
    Cdb::new(&c)
}

/// READ(10), or READ(16) when the range or the count does not fit.
pub fn read(lba: u64, blocks: u32) -> Cdb {
    rw(false, lba, blocks)
}

/// WRITE(10), or WRITE(16) when the range or the count does not fit.
pub fn write(lba: u64, blocks: u32) -> Cdb {
    rw(true, lba, blocks)
}

/// What INQUIRY said (the first 36 bytes of standard data).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inquiry {
    /// Peripheral qualifier (3 bits).
    pub qualifier: u8,
    /// Peripheral device type (5 bits); 0 is a direct-access block device.
    pub device_type: u8,
    pub removable: bool,
    pub vendor: [u8; 8],
    pub product: [u8; 16],
    pub revision: [u8; 4],
}

/// The length of the standard INQUIRY data this crate reads.
pub const INQUIRY_LEN: usize = 36;

impl Inquiry {
    pub fn parse(b: &[u8]) -> Result<Inquiry, Error> {
        if b.len() < INQUIRY_LEN {
            return Err(Error::ShortData(b.len()));
        }
        let take = |from: usize, n: usize| &b[from..from + n];
        let mut i = Inquiry {
            qualifier: b[0] >> 5,
            device_type: b[0] & 0x1F,
            removable: b[1] & 0x80 != 0,
            vendor: [0; 8],
            product: [0; 16],
            revision: [0; 4],
        };
        i.vendor.copy_from_slice(take(8, 8));
        i.product.copy_from_slice(take(16, 16));
        i.revision.copy_from_slice(take(32, 4));
        Ok(i)
    }

    /// A direct-access (0x00) or simplified direct-access (0x0E) device that is
    /// connected.
    pub fn is_disk(&self) -> bool {
        self.qualifier == 0 && matches!(self.device_type, 0x00 | 0x0E)
    }
}

/// An INQUIRY text field as ASCII, trimmed; empty if it is not ASCII.
pub fn text(b: &[u8]) -> &str {
    if !b.iter().all(|c| (0x20..0x7F).contains(c)) {
        return "";
    }
    core::str::from_utf8(b).unwrap_or("").trim_end()
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// READ CAPACITY(10): the last LBA and the block length.
pub fn parse_capacity_10(b: &[u8]) -> Result<(u32, u32), Error> {
    if b.len() < 8 {
        return Err(Error::ShortData(b.len()));
    }
    Ok((be32(b, 0), be32(b, 4)))
}

/// READ CAPACITY(16): the last LBA and the block length.
pub fn parse_capacity_16(b: &[u8]) -> Result<(u64, u32), Error> {
    if b.len() < 12 {
        return Err(Error::ShortData(b.len()));
    }
    let last = u64::from(be32(b, 0)) << 32 | u64::from(be32(b, 4));
    Ok((last, be32(b, 8)))
}

/// MODE SENSE(6): whether the write-protect bit is set in the header.
pub fn parse_write_protect(b: &[u8]) -> Result<bool, Error> {
    // The header is 4 bytes, and its first byte counts the 3 after it.
    if b.len() < 4 || b[0] < 3 {
        return Err(Error::ShortData(b.len()));
    }
    Ok(b[2] & 0x80 != 0)
}
