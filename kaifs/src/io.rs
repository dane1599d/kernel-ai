//! Everything below the trees (ADR 0004 §1, §3): the disk, checksums, the
//! allocator, data records and values, and the reuse rule for replaced blocks,
//! with the stores the trees see the disk through.

use crate::Error;
use crate::allocator::{Allocator, run_of};
use crate::buddy::level_for;
use crate::csum::CsumKind;
use crate::dev::BlockDev;
use crate::format::{self, BlockPtr, FLAG_SEALED, FLAG_SHARED, KIND_NODE, KIND_RECORD, PTR_BYTES};
use crate::tree::{MAX_VALUE, Node, Store};
use crate::{BLOCK, Block};
use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;

/// The largest data record: 128 KiB (ADR 0004 §1; sealed 2 MiB blobs come with
/// task 10's model store).
pub const MAX_RECORD: usize = 128 << 10;
/// The longest record of a sealed file's data item (ADR 0004 §8): one top-level
/// buddy run.
pub const MAX_SEALED: usize = 2 << 20;
/// The largest inline value: a tree value less its tag byte.
pub const MAX_INLINE: usize = MAX_VALUE - 1;

const TAG_INLINE: u8 = 0;
pub(crate) const TAG_RECORD: u8 = 1;
pub(crate) const RECORD_VALUE: usize = 1 + PTR_BYTES + 4;

/// A value as a caller sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Inline(Vec<u8>),
    Record(Vec<u8>),
}

impl Value {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Value::Inline(bytes) | Value::Record(bytes) => bytes,
        }
    }

    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            Value::Inline(bytes) | Value::Record(bytes) => bytes,
        }
    }
}

/// Deliberate bugs, so the crash gates can show they catch each one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// No flush between a commit's blocks and its superblock.
    pub skip_data_flush: bool,
    /// A replaced block freed at once, reusable in its own transaction.
    pub reuse_now: bool,
    /// Replaced blocks freed whatever snapshots hold them.
    pub ignore_snapshots: bool,
    /// The reuse rule judged at commit rather than at replacement: S04-1's bug.
    pub decide_at_commit: bool,
    /// Freed blocks reusable at N+1: safe with two flushes a commit.
    pub reuse_next: bool,
    /// An action that does not count as a snapshot while it is open, so its
    /// undo snapshot can hold blocks already freed.
    pub unpinned_action: bool,
    /// A GC pass that marks only the live trees, so it frees what only
    /// snapshots hold.
    pub gc_skips_snapshots: bool,
}

/// Everything below the trees: the disk, checksums, the allocator and the rule
/// for replaced blocks.
pub struct Io<D> {
    pub dev: D,
    pub kind: CsumKind,
    pub alloc: Allocator,
    /// The generation being built: the last commit's plus one.
    pub txn: u64,
    /// Nodes read since mount, so tests can see what a walk cost.
    pub node_reads: u64,
    /// A running GC pass's generation, 0 with none: no volume-table block born
    /// by then is freed while it runs, as it may still read them.
    pub(crate) gc_pin: u64,
    pub(crate) faults: Faults,
    /// Replaced blocks the faulty rule judges at commit, with their volume.
    pub(crate) deferred: Vec<(BlockPtr, u64)>,
}

impl<D: BlockDev> Io<D> {
    pub fn load_node(&mut self, ptr: &BlockPtr) -> Result<Node, Error> {
        self.load_node_block(ptr).map(|(node, _)| node)
    }

    /// [`Io::load_node`], with the block it was read from.
    pub(crate) fn load_node_block(&mut self, ptr: &BlockPtr) -> Result<(Node, Box<Block>), Error> {
        if ptr.kind != KIND_NODE {
            return Err(Error::Corrupt("node pointer kind"));
        }
        self.node_reads += 1;
        let block = format::read_checked(&mut self.dev, self.kind, ptr, "node")?;
        let node = Node::decode(&block)?;
        match node.level() == ptr.level {
            true => Ok((node, block)),
            false => Err(Error::Corrupt("node level")),
        }
    }

    pub(crate) fn store_node(&mut self, block: &Block, level: u8) -> Result<BlockPtr, Error> {
        let run = self.alloc.alloc(0)?;
        self.dev.write(run.addr, block)?;
        Ok(BlockPtr {
            addr: run.addr,
            birth: self.txn,
            blocks: 1,
            kind: KIND_NODE,
            level,
            flags: 0,
            csum: self.kind.sum(block),
        })
    }

    /// Whether a block can be freed now, its volume's newest snapshot (or open
    /// action) being of generation `newest`.
    pub(crate) fn reusable(&self, ptr: &BlockPtr, newest: u64) -> bool {
        // A birth past this transaction is a lie no writer told (a mount that
        // skipped `check` may hold one): never free on its word.
        ptr.flags & FLAG_SHARED == 0
            && ptr.birth <= self.txn
            && (ptr.birth > newest || self.faults.ignore_snapshots)
    }

    /// A block of volume `vol` replaced in this transaction: freed if no snapshot
    /// can hold it now; else it waits for the GC. A run past the data area (a
    /// hostile disk's record) is no block the allocator has, and is never freed.
    pub(crate) fn replaced_volume_block(&mut self, ptr: BlockPtr, newest: u64, vol: u64) {
        let (run, area) = (run_of(&ptr), format::data_area(self.dev.info().blocks));
        if !in_area(area, run.addr, run.blocks()) {
            return;
        }
        if self.faults.reuse_now {
            self.alloc.free_now(run);
        } else if self.faults.decide_at_commit {
            self.deferred.push((ptr, vol));
        } else if self.reusable(&ptr, newest) {
            self.alloc.free_later(self.txn, run);
        }
    }

    /// Writes `data` as a record to a free run and returns its pointer.
    pub(crate) fn write_record(&mut self, data: &[u8]) -> Result<BlockPtr, Error> {
        self.write_record_as(data, 0)
    }

    /// [`Io::write_record`] with the pointer's `flags`: SEALED for a sealed
    /// file's data.
    pub(crate) fn write_record_as(&mut self, data: &[u8], flags: u16) -> Result<BlockPtr, Error> {
        let blocks = data.len().div_ceil(BLOCK);
        let level = match flags & FLAG_SEALED {
            0 => level_for(blocks as u64),
            _ => crate::buddy::TOP,
        };
        let run = self.alloc.alloc(level)?;
        let mut padded = vec![0; blocks * BLOCK];
        padded[..data.len()].copy_from_slice(data);
        for (i, chunk) in padded.as_chunks::<BLOCK>().0.iter().enumerate() {
            self.dev.write(run.addr + i as u64, chunk)?;
        }
        Ok(BlockPtr {
            addr: run.addr,
            birth: self.txn,
            blocks: blocks as u32,
            kind: KIND_RECORD,
            level: 0,
            flags,
            csum: self.kind.sum(&padded),
        })
    }

    /// Reads and verifies the `len` bytes of the record `ptr` names.
    pub fn read_record(&mut self, ptr: &BlockPtr, len: usize) -> Result<Vec<u8>, Error> {
        let bad = Error::Corrupt("record");
        let (start, end) = format::data_area(self.dev.info().blocks);
        let blocks = ptr.blocks as usize;
        let max = match ptr.flags & FLAG_SEALED {
            0 => MAX_RECORD,
            _ => MAX_SEALED,
        };
        if ptr.kind != KIND_RECORD
            || blocks == 0
            || blocks * BLOCK > max
            || len > blocks * BLOCK
            || len <= (blocks - 1) * BLOCK
            || !in_area((start, end), ptr.addr, blocks as u64)
        {
            return Err(bad);
        }
        let mut data = vec![0; blocks * BLOCK];
        for (i, chunk) in data.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
            self.dev.read(ptr.addr + i as u64, chunk)?;
        }
        if self.kind.sum(&data) != ptr.csum {
            return Err(bad);
        }
        data.truncate(len);
        Ok(data)
    }
}

/// A volume's trees' view of the disk: replaced blocks follow the reuse rule
/// with the volume's newest snapshot, or its open action.
pub(crate) struct Volume<'a, D> {
    pub(crate) io: &'a mut Io<D>,
    pub(crate) newest: u64,
    pub(crate) vol: u64,
}

/// The volume table's: its replaced blocks are freed, but for those a running GC
/// pass may read.
pub(crate) struct Meta<'a, D>(pub(crate) &'a mut Io<D>);

impl<D: BlockDev> Store for Volume<'_, D> {
    fn load(&mut self, ptr: &BlockPtr) -> Result<Node, Error> {
        self.io.load_node(ptr)
    }

    fn replaced(&mut self, ptr: BlockPtr) {
        self.io.replaced_volume_block(ptr, self.newest, self.vol);
    }

    fn store(&mut self, block: &Block, level: u8) -> Result<BlockPtr, Error> {
        self.io.store_node(block, level)
    }
}

impl<D: BlockDev> Store for Meta<'_, D> {
    fn load(&mut self, ptr: &BlockPtr) -> Result<Node, Error> {
        self.0.load_node(ptr)
    }

    fn replaced(&mut self, ptr: BlockPtr) {
        // A block a running GC pass may still read waits for the next pass.
        if ptr.birth > self.0.gc_pin {
            let txn = self.0.txn;
            self.0.alloc.free_later(txn, run_of(&ptr));
        }
    }

    fn store(&mut self, block: &Block, level: u8) -> Result<BlockPtr, Error> {
        self.0.store_node(block, level)
    }
}

/// A raw tree value as the caller's value, reading a record through `io`.
pub fn decode_value<D: BlockDev>(raw: &[u8], io: &mut Io<D>) -> Result<Value, Error> {
    match raw.first() {
        Some(&TAG_INLINE) => Ok(Value::Inline(raw[1..].to_vec())),
        Some(&TAG_RECORD) => {
            let (ptr, len) = record_of(raw).ok_or(Error::Corrupt("record value"))?;
            io.read_record(&ptr, len).map(Value::Record)
        }
        _ => Err(Error::Corrupt("value tag")),
    }
}

/// The raw value holding `bytes` inline.
pub(crate) fn inline_raw(bytes: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(1 + bytes.len());
    raw.push(TAG_INLINE);
    raw.extend_from_slice(bytes);
    raw
}

/// The raw value naming the record `ptr` of `len` bytes.
pub(crate) fn record_raw(ptr: &BlockPtr, len: usize) -> Vec<u8> {
    let mut raw = Vec::with_capacity(RECORD_VALUE);
    raw.push(TAG_RECORD);
    raw.extend_from_slice(&ptr.encode());
    raw.extend_from_slice(&(len as u32).to_le_bytes());
    raw
}

/// Whether a raw value names a SEALED record: a sealed file's data.
pub fn sealed_of(raw: &[u8]) -> bool {
    record_of(raw).is_some_and(|(ptr, _)| ptr.flags & FLAG_SEALED != 0)
}

/// A raw value's inline bytes, if it holds them inline.
pub fn inline_of(raw: &[u8]) -> Option<&[u8]> {
    match raw.first() {
        Some(&TAG_INLINE) => Some(&raw[1..]),
        _ => None,
    }
}

/// The bytes a raw value holds, inline or in its record, without reading the
/// record.
pub fn value_len(raw: &[u8]) -> Option<usize> {
    match raw.first() {
        Some(&TAG_INLINE) => Some(raw.len() - 1),
        _ => record_of(raw).map(|(_, len)| len),
    }
}

/// Whether `blocks` blocks from `addr` lie in the data area `area`, worked out
/// with no sum that can overflow, whatever a hostile pointer holds.
pub(crate) fn in_area(area: (u64, u64), addr: u64, blocks: u64) -> bool {
    addr >= area.0 && addr < area.1 && blocks <= area.1 - addr
}

/// The record a raw value names, if it names one: its pointer and length. A
/// pointer whose run would end past the last address there is (a hostile
/// disk's) names none, so no reader works out where it ends.
pub fn record_of(raw: &[u8]) -> Option<(BlockPtr, usize)> {
    if raw.first() != Some(&TAG_RECORD) || raw.len() != RECORD_VALUE {
        return None;
    }
    let ptr = BlockPtr::decode_at(raw, 1).ok()?;
    let run = run_of(&ptr);
    run.addr.checked_add(run.blocks())?;
    let mut word = [0; 4];
    word.copy_from_slice(&raw[1 + PTR_BYTES..]);
    Some((ptr, u32::from_le_bytes(word) as usize))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::{Cache, check};
    use crate::dev::MemDisk;
    use crate::fs::Fs;
    use crate::tree::Key;

    /// Record pointers past the disk, at the last addresses there are, as a
    /// hostile disk can hold under a re-signed leaf (bug hunt 2, H2-3): every
    /// reader refuses them and none overflows, and dropping their items frees
    /// nothing, so the disk still mounts.
    #[test]
    fn a_record_past_the_disk_is_refused_and_never_freed() {
        for addr in [u64::MAX, u64::MAX - 1000] {
            let mut fs = Fs::format(MemDisk::new(4096), [5; 16], "t").unwrap();
            let bad = BlockPtr {
                addr,
                birth: 1,
                blocks: 1,
                kind: KIND_RECORD,
                level: 0,
                flags: 0,
                csum: [0; 32],
            };
            let keys = [Key::new(70, 1, 0), Key::new(70, 1, 4096)];
            for key in keys {
                fs.set(key, record_raw(&bad, 100)).unwrap();
            }
            fs.commit().unwrap();
            let mut fs = Fs::mount(fs.into_dev()).unwrap();
            assert!(matches!(fs.get(&keys[0]), Err(Error::Corrupt(_))), "{addr}");
            assert!(matches!(
                fs.io.read_record(&bad, 100),
                Err(Error::Corrupt(_))
            ));
            fs.gc(64).unwrap();
            assert!(check(&mut fs, &mut Cache::default()).is_err());
            for key in keys {
                assert!(fs.delete(&key).unwrap());
            }
            fs.commit().unwrap();
            let mut fs = Fs::mount(fs.into_dev()).unwrap();
            check(&mut fs, &mut Cache::default()).unwrap();
        }
    }
}
