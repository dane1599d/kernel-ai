//! The regions of memory the virtio domain holds for their whole lifetime
//! (the kernel's `dma_alloc` memory), in a fixed table of atomics, so a
//! buffer shared in place inside one is found without a lock and needs no
//! hold of its own. The kernel's log path shares such a buffer with
//! interrupts off, where it must reach neither the domain's lock nor the
//! frame allocator.

use core::sync::atomic::{AtomicU64, Ordering};

const PAGE: u64 = 4096;
/// Bits of an entry that hold the region's pages; the frame number is above.
const PAGE_BITS: u32 = 24;

/// A region of whole pages: its first frame and how many, as one word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region(u64);

impl Region {
    /// The most pages one region holds.
    pub const MAX_PAGES: u64 = (1 << PAGE_BITS) - 1;

    /// `pages` pages from `phys`; `None` for frame 0, an address not page
    /// aligned or above 52 bits, or a size of 0 or over [`Self::MAX_PAGES`].
    pub fn new(phys: u64, pages: u64) -> Option<Self> {
        let frame = phys / PAGE;
        let fits = phys.is_multiple_of(PAGE) && frame != 0 && frame < 1 << 40;
        (fits && (1..=Self::MAX_PAGES).contains(&pages)).then_some(Self(frame << PAGE_BITS | pages))
    }

    fn start(self) -> u64 {
        (self.0 >> PAGE_BITS) * PAGE
    }

    fn end(self) -> u64 {
        self.start() + (self.0 & Self::MAX_PAGES) * PAGE
    }
}

/// Up to `N` regions; an empty entry is 0.
pub struct Regions<const N: usize> {
    entries: [AtomicU64; N],
}

impl<const N: usize> Regions<N> {
    pub const fn new() -> Self {
        Self {
            entries: [const { AtomicU64::new(0) }; N],
        }
    }

    /// Notes `region`, once the domain holds it: false when the table is full
    /// (its shares then take holds of their own).
    pub fn add(&self, region: Region) -> bool {
        self.entries.iter().any(|entry| {
            entry
                .compare_exchange(0, region.0, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        })
    }

    /// Drops `region`, before the domain lets it go: whether it was noted.
    pub fn remove(&self, region: Region) -> bool {
        self.entries.iter().any(|entry| {
            entry
                .compare_exchange(region.0, 0, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        })
    }

    /// Whether the `len` bytes from `phys` (one byte when 0) lie wholly in
    /// one noted region.
    pub fn covers(&self, phys: u64, len: u64) -> bool {
        let Some(end) = phys.checked_add(len.max(1)) else {
            return false;
        };
        self.entries.iter().any(|entry| {
            let region = Region(entry.load(Ordering::Acquire));
            region.0 != 0 && region.start() <= phys && end <= region.end()
        })
    }
}

impl<const N: usize> Default for Regions<N> {
    fn default() -> Self {
        Self::new()
    }
}
