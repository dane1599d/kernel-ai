//! The reader: sector 0, then the EBR chain, one sector at a time.

use alloc::vec;
use alloc::vec::Vec;

use crate::kind::{is_extended, kind_of};
use crate::{Error, GptReason, MAX_LOGICALS, Outcome, Partition, Problem, Table, Where, Why};

/// What the reader wants next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Read this sector and pass it to [`Reader::feed`].
    Read(u64),
    Done(Outcome),
}

#[derive(Clone, Copy)]
enum State {
    Mbr,
    Ebr(u64),
    Done,
}

#[derive(Clone, Copy)]
struct Raw {
    flag: u8,
    ptype: u8,
    start: u32,
    len: u32,
}

impl Raw {
    fn at(s: &[u8], i: usize) -> Raw {
        let o = 446 + 16 * i;
        let u32_at = |p: usize| u32::from_le_bytes([s[p], s[p + 1], s[p + 2], s[p + 3]]);
        Raw {
            flag: s[o],
            ptype: s[o + 4],
            start: u32_at(o + 8),
            len: u32_at(o + 12),
        }
    }

    fn is_empty(&self) -> bool {
        self.ptype == 0 && self.start == 0 && self.len == 0 && self.flag == 0
    }
}

/// A partition table being read.
pub struct Reader {
    ss: usize,
    cap: u64,
    state: State,
    disk_signature: u32,
    prim: Vec<Partition>,
    ext: Option<Partition>,
    ebrs: Vec<u64>,
    /// Each logical with the sector of the EBR that names it.
    logs: Vec<(Partition, u64)>,
    problems: Vec<Problem>,
    next_index: u8,
}

fn signed(s: &[u8]) -> bool {
    s[510] == 0x55 && s[511] == 0xAA
}

impl Reader {
    /// A reader for a disk of `capacity` sectors of `sector_size` octets (512
    /// or 4096). It wants sector 0 first.
    pub fn new(sector_size: usize, capacity: u64) -> Result<Reader, Error> {
        if sector_size != 512 && sector_size != 4096 {
            return Err(Error::SectorSize);
        }
        if capacity == 0 {
            return Err(Error::NoCapacity);
        }
        Ok(Reader {
            ss: sector_size,
            cap: capacity,
            state: State::Mbr,
            disk_signature: 0,
            prim: Vec::new(),
            ext: None,
            ebrs: Vec::new(),
            logs: Vec::new(),
            problems: Vec::new(),
            next_index: 5,
        })
    }

    /// The sector wanted now, or `None` when the reader is done.
    pub fn want(&self) -> Option<u64> {
        match self.state {
            State::Mbr => Some(0),
            State::Ebr(l) => Some(l),
            State::Done => None,
        }
    }

    /// Passes in the sector that [`want`](Reader::want) named: one logical
    /// sector, all of it.
    pub fn feed(&mut self, sector: &[u8]) -> Result<Step, Error> {
        if sector.len() != self.ss {
            return Err(Error::SectorLen);
        }
        match self.state {
            State::Mbr => self.mbr(sector),
            State::Ebr(at) => Ok(self.ebr(at, sector)),
            State::Done => Err(Error::Finished),
        }
    }

    fn problem(&mut self, at: Where, why: Why) {
        self.problems.push(Problem { at, why });
    }

    /// Where an entry with `base` added to its start lies, or why it cannot.
    fn place(&self, r: &Raw, base: u64) -> Result<(u64, u64, bool), Why> {
        if r.flag != 0 && r.flag != 0x80 {
            return Err(Why::BadFlag);
        }
        if r.len == 0 {
            return Err(Why::ZeroLength);
        }
        let start = base.checked_add(u64::from(r.start)).ok_or(Why::Overflow)?;
        let end = start.checked_add(u64::from(r.len)).ok_or(Why::Overflow)?;
        if start >= self.cap || end > self.cap {
            return Err(Why::PastCapacity);
        }
        Ok((start, u64::from(r.len), r.flag == 0x80))
    }

    fn mbr(&mut self, s: &[u8]) -> Result<Step, Error> {
        if !signed(s) {
            return Err(Error::NoSignature);
        }
        self.disk_signature = u32::from_le_bytes([s[440], s[441], s[442], s[443]]);
        let raws: [Raw; 4] = [0, 1, 2, 3].map(|i| Raw::at(s, i));
        if raws.iter().any(|r| r.ptype == 0xEE) {
            if raws
                .iter()
                .any(|r| r.ptype == 0xEE && (r.start != 1 || r.len == 0))
            {
                return Err(Error::OddProtective);
            }
            self.state = State::Done;
            let others = raws
                .iter()
                .filter(|r| r.ptype != 0 && r.ptype != 0xEE)
                .count();
            let one = raws.iter().filter(|r| r.ptype != 0).count() == 1;
            let why = if others == 0 && one {
                GptReason::Protective
            } else {
                GptReason::Hybrid
            };
            return Ok(Step::Done(Outcome::Gpt(why)));
        }
        // Place each entry; an extended one is a primary for overlap's sake.
        let mut cands: Vec<(Partition, bool)> = Vec::new();
        let mut seen_ext = false;
        for (i, r) in raws.iter().enumerate() {
            if r.ptype == 0 {
                continue;
            }
            let slot = i as u8 + 1;
            let ext = is_extended(r.ptype);
            let second = ext && core::mem::replace(&mut seen_ext, true);
            let placed = if second {
                Err(Why::SecondExtended)
            } else {
                self.place(r, 0)
            };
            match placed {
                Ok((start, sectors, active)) => {
                    if start == 0 {
                        self.problem(Where::Mbr(slot), Why::OverlapsMetadata);
                        continue;
                    }
                    cands.push((
                        Partition {
                            index: slot,
                            start,
                            sectors,
                            ptype: r.ptype,
                            kind: kind_of(r.ptype),
                            active,
                            logical: false,
                        },
                        ext,
                    ));
                }
                Err(why) => self.problem(Where::Mbr(slot), why),
            }
        }
        cands.sort_by_key(|(p, _)| (p.start, p.index));
        let mut last_end = 0;
        for (p, ext) in cands {
            if p.start < last_end {
                self.problem(Where::Mbr(p.index), Why::Overlap);
                continue;
            }
            last_end = p.end();
            if ext {
                self.ext = Some(p);
            } else {
                self.prim.push(p);
            }
        }
        self.prim.sort_by_key(|p| p.index);
        match self.ext {
            Some(e) => {
                self.state = State::Ebr(e.start);
                Ok(Step::Read(e.start))
            }
            None => Ok(self.finish()),
        }
    }

    fn ebr(&mut self, at: u64, s: &[u8]) -> Step {
        self.ebrs.push(at);
        let here = Where::Ebr(at);
        if !signed(s) {
            self.problem(here, Why::EbrSignature);
            return self.finish();
        }
        let Some(ext) = self.ext else {
            return self.finish();
        };
        if (2..4).any(|i| !Raw::at(s, i).is_empty()) {
            self.problem(here, Why::UnusedNotEmpty);
        }
        let (r0, r1) = (Raw::at(s, 0), Raw::at(s, 1));
        if r0.ptype != 0 {
            if is_extended(r0.ptype) {
                self.problem(here, Why::NestedExtended);
                return self.finish();
            }
            let index = self.next_index;
            self.next_index = self.next_index.saturating_add(1);
            match self.place(&r0, at) {
                Err(why) => self.problem(here, why),
                Ok((start, sectors, active)) => {
                    if start <= at {
                        self.problem(here, Why::OverlapsMetadata);
                    } else if start < ext.start || start + sectors > ext.end() {
                        self.problem(here, Why::LogicalOutside);
                    } else {
                        let p = Partition {
                            index,
                            start,
                            sectors,
                            ptype: r0.ptype,
                            kind: kind_of(r0.ptype),
                            active,
                            logical: true,
                        };
                        self.logs.push((p, at));
                    }
                }
            }
        }
        if r1.ptype == 0 {
            return self.finish();
        }
        if !is_extended(r1.ptype) {
            self.problem(here, Why::BadLink);
            return self.finish();
        }
        let Some(next) = ext.start.checked_add(u64::from(r1.start)) else {
            self.problem(here, Why::Overflow);
            return self.finish();
        };
        let why = if self.ebrs.contains(&next) {
            Why::EbrLoop
        } else if next < at {
            Why::EbrBackwards
        } else if next >= ext.end() {
            Why::EbrOutside
        } else if self.ebrs.len() >= MAX_LOGICALS {
            Why::EbrTooLong
        } else {
            self.state = State::Ebr(next);
            return Step::Read(next);
        };
        self.problem(here, why);
        self.finish()
    }

    fn finish(&mut self) -> Step {
        self.state = State::Done;
        let mut logs = core::mem::take(&mut self.logs);
        logs.sort_by_key(|(p, _)| (p.start, p.index));
        let mut keep: Vec<Partition> = Vec::new();
        let mut last_end = 0;
        for (p, at) in logs {
            if self.ebrs.iter().any(|&e| e >= p.start && e < p.end()) {
                self.problem(Where::Ebr(at), Why::OverlapsMetadata);
            } else if p.start < last_end {
                self.problem(Where::Ebr(at), Why::Overlap);
            } else {
                last_end = p.end();
                keep.push(p);
            }
        }
        keep.sort_by_key(|p| p.index);
        let mut partitions = core::mem::take(&mut self.prim);
        partitions.extend(keep);
        Step::Done(Outcome::Mbr(Table {
            disk_signature: self.disk_signature,
            partitions,
            extended: self.ext,
            problems: core::mem::take(&mut self.problems),
        }))
    }
}

/// Reads the table of a disk with `read`, which fills a buffer with the sector
/// at an LBA and says whether it could.
pub fn read_table(
    sector_size: usize,
    capacity: u64,
    mut read: impl FnMut(u64, &mut [u8]) -> bool,
) -> Result<Outcome, Error> {
    let mut r = Reader::new(sector_size, capacity)?;
    let mut buf = vec![0u8; sector_size];
    let mut lba = 0;
    loop {
        if !read(lba, &mut buf) {
            return Err(Error::ReadFailed(lba));
        }
        match r.feed(&buf)? {
            Step::Read(next) => lba = next,
            Step::Done(o) => return Ok(o),
        }
    }
}
