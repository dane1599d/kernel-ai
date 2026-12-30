//! One identity-mapped domain (IOVA = physical address) for memory the
//! kernel hands devices, held by count ([`crate::refs`]), and the rule for
//! its page tables: a table an unmap empties is freed only after a flush
//! (INVALIDATE_IOMMU_PAGES with PDE, then a COMPLETION_WAIT) has completed,
//! as the IOMMU may walk it through a cached entry until then. The kernel
//! gives the flush ([`Flush`]) and frees what these calls hand back.
//!
//! Every flush sends PDE: after a map writes new directory entries, an IOMMU
//! that caches not-present entries (NpCache) could otherwise keep one.

use crate::pagetable::{Access, DmaAlloc, IoPageTable, MapError};
use crate::refs::PageRefs;
use alloc::vec::Vec;

/// The kernel's INVALIDATE_IOMMU_PAGES over the whole domain, with PDE,
/// then a COMPLETION_WAIT: whether the wait completed.
pub trait Flush {
    fn flush(&mut self) -> bool;
}

/// Why a hold mapped nothing: a page did not map (`error`, most often
/// [`MapError::NoMemory`], no frame for a table), and the pages it had
/// mapped were undone.
#[derive(Debug, PartialEq, Eq)]
pub enum HoldError {
    /// Nothing this hold mapped stays mapped, and the flush completed: the caller may free
    /// its memory, and these tables.
    Undone { error: MapError, free: Vec<u64> },
    /// The flush after the undo did not complete: the IOMMU may still reach
    /// the memory, so the caller keeps it.
    Stuck { error: MapError },
}

/// Why a release may have left the memory reachable: the caller keeps it.
#[derive(Debug, PartialEq, Eq)]
pub enum Stuck {
    /// The flush after the unmap did not complete. The emptied tables stay.
    NotFlushed,
    /// A page's path is not one this crate wrote, so its PTE may still be
    /// live; the flush completed, and these tables may be freed.
    NotUnmapped { free: Vec<u64> },
}

/// A hold that mapped: the tables now safe to free, and whether the flush
/// completed (when it did not, the pages are mapped all the same, and an
/// IOMMU that kept a not-present copy may fault the device's first access).
#[derive(Debug, PartialEq, Eq)]
pub struct Held {
    pub free: Vec<u64>,
    pub flushed: bool,
}

/// The domain: its table, the holds on each page, and the tables emptied
/// since the last completed flush.
#[derive(Debug)]
pub struct Domain {
    table: IoPageTable,
    refs: PageRefs,
    retired: Vec<u64>,
}

/// The kernel's allocator, with the tables an unmap retires kept here.
struct Retiring<'a, A> {
    inner: &'a mut A,
    retired: &'a mut Vec<u64>,
}

impl<A: DmaAlloc> DmaAlloc for Retiring<'_, A> {
    fn alloc(&mut self) -> Option<u64> {
        self.inner.alloc()
    }

    fn retire(&mut self, phys: u64) {
        self.retired.push(phys);
    }

    fn read(&self, phys: u64, index: usize) -> u64 {
        self.inner.read(phys, index)
    }

    fn write(&mut self, phys: u64, index: usize, value: u64) {
        self.inner.write(phys, index, value)
    }
}

impl Domain {
    /// An empty domain of `levels` levels.
    pub fn new(a: &mut impl DmaAlloc, levels: u8) -> Result<Self, MapError> {
        Ok(Self {
            table: IoPageTable::new(a, levels)?,
            refs: PageRefs::new(),
            retired: Vec::new(),
        })
    }

    /// The table a device table entry names.
    pub fn table(&self) -> &IoPageTable {
        &self.table
    }

    /// Tables emptied and not yet freed.
    pub fn retired(&self) -> usize {
        self.retired.len()
    }

    /// Whether some hold keeps `address`'s page.
    pub fn holds(&self, address: u64) -> bool {
        self.refs.holds(address)
    }

    /// Whether `address`'s page is mapped.
    pub fn mapped(&self, a: &impl DmaAlloc, address: u64) -> bool {
        self.table.translate(a, address & !0xfff).is_some()
    }

    /// Flushes; on completion every retired table may be freed.
    fn flush(&mut self, f: &mut impl Flush) -> Option<Vec<u64>> {
        f.flush().then(|| core::mem::take(&mut self.retired))
    }

    /// Holds the pages under `bytes` bytes from `phys`, mapping those no
    /// hold kept, then flushes if any were new.
    pub fn hold(
        &mut self,
        a: &mut impl DmaAlloc,
        f: &mut impl Flush,
        phys: u64,
        bytes: u64,
    ) -> Result<Held, HoldError> {
        let new = self.refs.hold(phys, bytes);
        let mut a = Retiring {
            inner: a,
            retired: &mut self.retired,
        };
        for (n, &page) in new.iter().enumerate() {
            if let Err(error) = self.table.map(&mut a, page, page, 1, Access::READ_WRITE) {
                for &done in &new[..n] {
                    let _ = self.table.unmap(&mut a, done, 1);
                }
                self.refs.release(phys, bytes);
                // The new directory entries were live in a tree a device
                // entry names: nothing is freed before a completed flush.
                return match self.flush(f) {
                    Some(free) => Err(HoldError::Undone { error, free }),
                    None => Err(HoldError::Stuck { error }),
                };
            }
        }
        if new.is_empty() {
            return Ok(Held {
                free: Vec::new(),
                flushed: true,
            });
        }
        Ok(match self.flush(f) {
            Some(free) => Held {
                free,
                flushed: true,
            },
            None => Held {
                free: Vec::new(),
                flushed: false,
            },
        })
    }

    /// Releases one hold on those pages, unmapping the pages no hold keeps,
    /// then flushes: the tables now safe to free.
    pub fn release(
        &mut self,
        a: &mut impl DmaAlloc,
        f: &mut impl Flush,
        phys: u64,
        bytes: u64,
    ) -> Result<Vec<u64>, Stuck> {
        let last = self.refs.release(phys, bytes);
        if last.is_empty() {
            return Ok(Vec::new());
        }
        let mut a = Retiring {
            inner: a,
            retired: &mut self.retired,
        };
        // Each page was mapped by its first hold, so this only fails on a
        // table this crate did not write; the flush still runs for the rest.
        let mut unmapped = true;
        for &page in &last {
            unmapped &= self.table.unmap(&mut a, page, 1).is_ok();
        }
        match (self.flush(f), unmapped) {
            (None, _) => Err(Stuck::NotFlushed),
            (Some(free), true) => Ok(free),
            (Some(free), false) => Err(Stuck::NotUnmapped { free }),
        }
    }
}

/// The most new tables a hold of `bytes` bytes from `phys` can need in a
/// table of `levels` levels: one per 2 MiB, 1 GiB, ... region it touches,
/// below the root. The kernel takes that many frames before its lock.
pub fn tables_for(phys: u64, bytes: u64, levels: u8) -> usize {
    // A hold of 0 bytes maps one page, as refs::pages counts it.
    let last = phys.saturating_add(bytes.max(1) - 1);
    (1..u32::from(levels))
        .map(|level| {
            let shift = 12 + 9 * level;
            ((last >> shift) - (phys >> shift) + 1) as usize
        })
        .sum()
}

/// What [`admit`] takes as `listed` for requester ID `device`, from the
/// IVHD's entry for it (`entry`: `None` when no entry lists it, else the
/// alias the entry gives, if any). An alias that is the device itself is no
/// alias: its DMA arrives under its own ID, so its own entry is the one
/// read. Any other alias is kept, and [`admit`] refuses it.
pub fn listed(device: u16, entry: Option<Option<u16>>) -> Option<Option<u16>> {
    entry.map(|alias| alias.filter(|&alias| alias != device))
}

/// Whether a virtio function is driven, and whether ACCESS_PLATFORM is
/// acked: `Ok(false)` without `iommu=on` (`asked`), `Ok(true)` once
/// `confine` wrote its entry, and an error when it must not be driven at
/// all. Under `iommu=on` every virtio device is confined or refused, also
/// when no unit was `kept` for the domain: the domain holds every virtio
/// allocation, so one device left on pass-through could be steered through
/// rings a confined device can rewrite.
///
/// `offered` is whether the device offers ACCESS_PLATFORM (one that does
/// not bypasses a QEMU vIOMMU whatever its entry says); `listed` is the
/// IVHD's entry for it, `None` when no entry lists it, with the alias its
/// DMA arrives as. An aliased device is refused: its entry is the alias's.
pub fn admit(
    asked: bool,
    kept: bool,
    offered: bool,
    listed: Option<Option<u16>>,
    confine: impl FnOnce() -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    if !asked {
        return Ok(false);
    }
    if !kept {
        return Err("iommu=on, but no IOMMU unit was kept for the virtio domain");
    }
    if !offered {
        return Err("it does not offer ACCESS_PLATFORM, so the IOMMU cannot confine it");
    }
    match listed {
        None => Err("the kept IOMMU's IVHD does not list it"),
        Some(Some(_)) => Err("its DMA arrives under an alias's requester ID"),
        Some(None) => confine().map(|()| true),
    }
}
