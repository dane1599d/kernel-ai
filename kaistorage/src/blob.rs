//! The byte form a partition is kept in on disk.
//!
//! ```text
//! "KSTO"                     magic
//! u16 version                1
//! u32 count                  entries, at most Limits::max_entries
//! count × {
//!     u32 key length         in code units
//!     u16 × key length
//!     u32 value length
//!     u16 × value length
//! }
//! u32 CRC-32                 IEEE, of every byte before it
//! ```
//!
//! Every number is little-endian. Keys come in strictly rising code-unit
//! order, as [`Area::export`] writes them, so a duplicate key is seen at once.
//!
//! The CRC-32 catches damage (a torn write, a flipped bit), not tampering:
//! anyone who can write the blob can sign it again. Keep blobs where only the
//! browser writes, or put them under a MAC. Either way, `restore` checks every
//! limit, so a forged blob is still held to them.

use crate::area::{Partition, Units};
use crate::{Area, StorageKey};
use alloc::vec::Vec;

const MAGIC: &[u8; 4] = b"KSTO";
const VERSION: u16 = 1;
const HEAD: usize = 4 + 2 + 4;
const TAIL: usize = 4;

/// Why [`Area::restore`] refused a blob. The partition keeps what it held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlobError {
    /// Longer than the most a partition within the limits can take.
    TooLarge,
    /// Shorter than its header, or than what its lengths claim.
    Truncated,
    /// Not this format.
    Magic,
    /// A version this build does not read.
    Version,
    /// The CRC-32 does not match.
    Checksum,
    /// More entries than [`Limits::max_entries`](crate::Limits::max_entries).
    Count,
    /// More code units than the quota, or more than the site's or the area's
    /// budget takes.
    Quota,
    /// The same key twice.
    Duplicate,
    /// Keys out of order.
    Order,
    /// Bytes left between the last entry and the checksum.
    Trailing,
}

/// CRC-32 (IEEE 802.3, reflected, as gzip and zip use).
fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    let mut crc = !0u32;
    for &b in bytes {
        crc = TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn put_units(out: &mut Vec<u8>, units: &[u16]) {
    // Within the quota, which Area::new holds to u32.
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
}

/// Reads the blob after its header, one field at a time.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], BlobError> {
        if n > self.bytes.len() {
            return Err(BlobError::Truncated);
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Ok(head)
    }

    fn u32(&mut self) -> Result<usize, BlobError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }

    /// A length and that many code units. The length is checked against the
    /// bytes there before anything is allocated.
    fn units(&mut self) -> Result<Units, BlobError> {
        let len = self.u32()?;
        let bytes = self.take(len.checked_mul(2).ok_or(BlobError::Truncated)?)?;
        let (pairs, _) = bytes.as_chunks::<2>();
        Ok(pairs.iter().map(|c| u16::from_le_bytes(*c)).collect())
    }
}

impl<K: StorageKey> Area<K> {
    /// `partition` in the byte form above. An empty or absent partition is a
    /// blob with no entries.
    pub fn export(&self, partition: &K) -> Vec<u8> {
        let part = self.parts.get(partition);
        let count = part.map_or(0, |p| p.map.len());
        let units = part.map_or(0, |p| p.units);
        let mut out = Vec::with_capacity(HEAD + count * 8 + units * 2 + TAIL);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        // At most max_entries, which Area::new holds to u32.
        out.extend_from_slice(&(count as u32).to_le_bytes());
        for (k, v) in part.into_iter().flat_map(|p| &p.map) {
            put_units(&mut out, k);
            put_units(&mut out, v);
        }
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// Replaces `partition`'s map with `blob`'s, checked whole first: on any
    /// error nothing changes. No event is sent.
    pub fn restore(&mut self, partition: K, blob: &[u8]) -> Result<(), BlobError> {
        let limits = self.limits();
        let most = (limits.max_entries.saturating_mul(8))
            .saturating_add(limits.quota.saturating_mul(2))
            .saturating_add(HEAD + TAIL);
        if blob.len() > most {
            return Err(BlobError::TooLarge);
        }
        if blob.len() < HEAD + TAIL {
            return Err(BlobError::Truncated);
        }
        // The checksum first, so a damaged header reads as damage, not as a
        // blob from another build.
        let (body, sum) = blob.split_at(blob.len() - TAIL);
        if crc32(body).to_le_bytes() != sum {
            return Err(BlobError::Checksum);
        }
        if &blob[..4] != MAGIC {
            return Err(BlobError::Magic);
        }
        if u16::from_le_bytes([blob[4], blob[5]]) != VERSION {
            return Err(BlobError::Version);
        }
        let mut r = Reader { bytes: &body[6..] };
        let count = r.u32()?;
        if count > limits.max_entries {
            return Err(BlobError::Count);
        }
        let mut part = Partition::default();
        for _ in 0..count {
            let key = r.units()?;
            let value = r.units()?;
            part.units = part
                .units
                .checked_add(key.len() + value.len())
                .filter(|n| *n <= limits.quota)
                .ok_or(BlobError::Quota)?;
            if let Some((last, _)) = part.map.last_key_value() {
                match (**last).cmp(&*key) {
                    core::cmp::Ordering::Less => {}
                    core::cmp::Ordering::Equal => return Err(BlobError::Duplicate),
                    core::cmp::Ordering::Greater => return Err(BlobError::Order),
                }
            }
            part.map.insert(key, value);
        }
        if !r.bytes.is_empty() {
            return Err(BlobError::Trailing);
        }
        let before = self.parts.get(&partition).map(|p| p.units);
        let after = (!part.map.is_empty()).then_some(part.units);
        if !self.budget.fits(&limits, &partition, before, after) {
            return Err(BlobError::Quota);
        }
        self.budget.apply(&partition, before, after);
        if after.is_some() {
            self.parts.insert(partition, part);
        } else {
            self.parts.remove(&partition);
        }
        Ok(())
    }
}
