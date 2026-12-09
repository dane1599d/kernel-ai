//! A model of the editor kept apart from its code: who holds each usable
//! sector, one slot per LBA, and each partition's entry. Free extents, places,
//! grows and refusals are worked out sector by sector from that map, so a
//! slip in the editor's range arithmetic (an end off by one, a run started
//! from the wrong LBA) shows up as a disagreement.

use diskmap::{Add, EditError, Extent, Guid, Place, TYPES};

use crate::common::DISK;

#[derive(Clone, Debug)]
pub struct Part {
    pub index: u32,
    pub kind: Guid,
    pub guid: Guid,
    pub first: u64,
    pub last: u64,
}

pub struct Oracle {
    /// LBAs in 1 MiB.
    mib: u64,
    first: u64,
    last: u64,
    /// The unique GUID holding each LBA from `first` to `last`.
    owner: Vec<Option<Guid>>,
    pub parts: Vec<Part>,
}

impl Oracle {
    /// An empty table with usable LBAs `first..=last`.
    pub fn new(mib: u64, first: u64, last: u64) -> Oracle {
        Oracle {
            mib,
            first,
            last,
            owner: vec![None; (last - first + 1) as usize],
            parts: Vec::new(),
        }
    }

    fn held(&self, lba: u64) -> bool {
        self.owner[(lba - self.first) as usize].is_some()
    }

    fn hold(&mut self, first: u64, last: u64, who: Option<Guid>) {
        for lba in first..=last {
            self.owner[(lba - self.first) as usize] = who;
        }
    }

    /// Any LBA from `first` to `last` (cut at the last usable one) held.
    fn any_held(&self, first: u64, last: u64) -> bool {
        (first..=last.min(self.last)).any(|lba| self.held(lba))
    }

    /// Each run of free sectors, from its first 1 MiB boundary.
    pub fn free(&self) -> Vec<Extent> {
        let mut out = Vec::new();
        let mut lba = self.first;
        while lba <= self.last {
            if self.held(lba) {
                lba += 1;
                continue;
            }
            let start = lba;
            while lba < self.last && !self.held(lba + 1) {
                lba += 1;
            }
            let aligned = start.div_ceil(self.mib) * self.mib;
            if aligned <= lba {
                out.push(Extent {
                    first: aligned,
                    last: lba,
                });
            }
            lba += 1;
        }
        out
    }

    /// What `add` should give: its entry, first and last LBA.
    pub fn add(&mut self, a: &Add<'_>) -> Result<(u32, u64, u64), EditError> {
        let zero = Guid::default();
        if self.parts.len() >= 128 {
            return Err(EditError::Full);
        }
        if a.kind == zero {
            return Err(EditError::ZeroType);
        }
        let unique = |x: Guid| x == DISK || self.parts.iter().any(|p| p.guid == x);
        let a_type = |x: Guid| self.parts.iter().any(|p| p.kind == x);
        if a.guid == zero
            || TYPES.contains(&a.guid)
            || a.guid == a.kind
            || unique(a.guid)
            || a_type(a.guid)
            || unique(a.kind)
        {
            return Err(EditError::NotUnique);
        }
        if a.name.len() > 36 {
            return Err(EditError::NameTooLong);
        }
        let units = char::decode_utf16(a.name.iter().copied());
        if units.into_iter().any(|c| matches!(c, Err(_) | Ok('\0'))) {
            return Err(EditError::BadName);
        }
        let (lo, hi) = match a.place {
            Place::Largest => {
                // Each extent's length worked out here, not by `Extent`'s
                // own `sectors` (review rc290, LOW 3).
                let len = |e: &Extent| e.last - e.first + 1;
                let mut best: Option<Extent> = None;
                for e in self.free() {
                    if best.is_none_or(|b| len(&e) > len(&b)) {
                        best = Some(e);
                    }
                }
                let e = best.ok_or(EditError::NoSpace)?;
                (e.first, e.last)
            }
            Place::In(e) => {
                if e.first > e.last || e.first < self.first {
                    return Err(EditError::OutsideUsable);
                }
                if self.any_held(e.first, e.last) {
                    return Err(EditError::Overlap);
                }
                if e.last > self.last {
                    return Err(EditError::OutsideUsable);
                }
                (e.first, e.last)
            }
        };
        let start = lo.div_ceil(self.mib) * self.mib;
        let end = match a.sectors {
            None => hi,
            Some(0) => return Err(EditError::NoSpace),
            Some(n) => start.checked_add(n - 1).ok_or(EditError::NoSpace)?,
        };
        if start > hi || end > hi {
            return Err(EditError::NoSpace);
        }
        let index = (0..)
            .find(|i| !self.parts.iter().any(|p| p.index == *i))
            .unwrap();
        self.hold(start, end, Some(a.guid));
        self.parts.push(Part {
            index,
            kind: a.kind,
            guid: a.guid,
            first: start,
            last: end,
        });
        self.parts.sort_by_key(|p| p.index);
        Ok((index, start, end))
    }

    /// What `delete` should give: the partition's entry, first and last LBA.
    pub fn delete(&mut self, guid: Guid) -> Result<(u32, u64, u64), EditError> {
        let at = self.parts.iter().position(|p| p.guid == guid);
        let p = self.parts.remove(at.ok_or(EditError::NoPartition)?);
        self.hold(p.first, p.last, None);
        Ok((p.index, p.first, p.last))
    }

    /// What `grow` should give: the partition's new last LBA.
    pub fn grow(&mut self, guid: Guid, sectors: Option<u64>) -> Result<u64, EditError> {
        let at = self.parts.iter().position(|p| p.guid == guid);
        let at = at.ok_or(EditError::NoPartition)?;
        let (first, last) = (self.parts[at].first, self.parts[at].last);
        let new_last = match sectors {
            Some(n) if n < last - first + 1 => return Err(EditError::Shrink),
            Some(n) => first.checked_add(n - 1).ok_or(EditError::OutsideUsable)?,
            None => {
                let mut end = last;
                while end < self.last && !self.held(end + 1) {
                    end += 1;
                }
                if end == last {
                    return Err(EditError::NoSpace);
                }
                end
            }
        };
        if new_last > last {
            if self.any_held(last + 1, new_last) {
                return Err(EditError::Overlap);
            }
            if new_last > self.last {
                return Err(EditError::OutsideUsable);
            }
            self.hold(last + 1, new_last, Some(guid));
        }
        self.parts[at].last = new_last;
        Ok(new_last)
    }
}
