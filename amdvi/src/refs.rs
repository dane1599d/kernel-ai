//! Pages mapped for a device by count: the kernel shares buffers in place,
//! and two of them may sit in one page, so a page is mapped on its first
//! share and unmapped on its last unshare. Only the counting is here; the
//! kernel maps and unmaps what these calls name.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// Bytes in a page.
const PAGE: u64 = 4096;

/// How many shares hold each page, by its physical address.
#[derive(Debug, Default)]
pub struct PageRefs {
    held: BTreeMap<u64, u32>,
}

/// The pages under `bytes` bytes from `phys`: at least one.
pub fn pages(phys: u64, bytes: u64) -> impl Iterator<Item = u64> {
    let first = phys / PAGE;
    let last = (phys + bytes.max(1) - 1) / PAGE;
    (first..=last).map(|page| page * PAGE)
}

impl PageRefs {
    pub const fn new() -> Self {
        Self {
            held: BTreeMap::new(),
        }
    }

    /// Holds each page under `bytes` bytes from `phys` once more: the pages
    /// no share held before, which the caller maps.
    pub fn hold(&mut self, phys: u64, bytes: u64) -> Vec<u64> {
        let mut first = Vec::new();
        for page in pages(phys, bytes) {
            let count = self.held.entry(page).or_insert(0);
            if *count == 0 {
                first.push(page);
            }
            *count += 1;
        }
        first
    }

    /// Gives back one hold on each of those pages: the pages no share holds
    /// now, which the caller unmaps. A page not held is skipped.
    pub fn release(&mut self, phys: u64, bytes: u64) -> Vec<u64> {
        let mut last = Vec::new();
        for page in pages(phys, bytes) {
            if let Some(count) = self.held.get_mut(&page) {
                *count -= 1;
                if *count == 0 {
                    self.held.remove(&page);
                    last.push(page);
                }
            }
        }
        last
    }

    /// Whether some share holds `page`.
    pub fn holds(&self, page: u64) -> bool {
        self.held.contains_key(&(page & !(PAGE - 1)))
    }
}
