//! The fake controller's bulk endpoints: their states (running, halted,
//! stopped) and the commands that move them, and running a bulk ring when
//! its doorbell rings. Each TD (Normal TRBs chained, across the ring's Link)
//! is handed to the stick on the slot's device whole, and its event written
//! as a controller would: success on the last TRB, or a short packet, stall
//! or error on the TRB where the data stopped.

use super::stick::Answer;
use super::{Slot, Xhc};
use crate::trb::{self, Trb};
use std::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Running,
    Halted,
    Stopped,
}

/// A bulk endpoint's ring: where the next TRB is, and its state.
#[derive(Clone, Copy, Debug)]
pub(super) struct BulkRing {
    pub(super) at: u64,
    pub(super) cycle: bool,
    pub(super) state: State,
    pub(super) input: bool,
}

/// A TRB address no ring has.
const STRAY: u64 = 0xDEAD_BEE0;
/// The completion code of a TD a Stop Endpoint stopped.
const STOPPED: u8 = 26;
// Normal and Link TRB control bits the fake checks.
const TOGGLE_CYCLE: u32 = 1 << 1;
const SHORT_PACKET_EVENT: u32 = 1 << 2;
const CHAIN: u32 = 1 << 4;
const INTERRUPT_ON_COMPLETION: u32 = 1 << 5;

impl Xhc {
    /// A Reset Endpoint, Stop Endpoint or Set TR Dequeue Pointer that names a
    /// bulk endpoint: its completion code, or None when it names none. A
    /// command the endpoint's state does not take is a Context State Error.
    pub(super) fn bulk_command(&mut self, command: &Trb) -> Option<u8> {
        let slot = (command.0[3] >> 24) as u8;
        let dci = ((command.0[3] >> 16) & 0x1F) as u8;
        let entry = self.slots.get(usize::from(slot).checked_sub(1)?)?;
        let ring = *entry.bulk.get(&dci)?;
        // Stopped with a TD queued: the controller reports where it stopped
        // (xHCI 4.6.9), with the Stopped code.
        if command.kind() == trb::STOP_ENDPOINT && ring.state == State::Running {
            let pending = self.trb(ring.at);
            if pending.cycle() == ring.cycle && pending.kind() == trb::NORMAL {
                self.bulk_event(ring.at, STOPPED, pending.0[2] & 0x1_FFFF, slot, dci);
            }
        }
        let entry = self.slots.get_mut(usize::from(slot) - 1)?;
        let ring = entry.bulk.get_mut(&dci)?;
        Some(match (command.kind(), ring.state) {
            (trb::RESET_ENDPOINT, State::Halted) | (trb::STOP_ENDPOINT, State::Running) => {
                ring.state = State::Stopped;
                trb::SUCCESS
            }
            (trb::SET_DEQUEUE, State::Stopped) => {
                let pointer = command.parameter();
                ring.at = pointer & !0xF;
                ring.cycle = pointer & 1 != 0;
                trb::SUCCESS
            }
            (trb::RESET_ENDPOINT | trb::STOP_ENDPOINT | trb::SET_DEQUEUE, _) => {
                trb::CONTEXT_STATE_ERROR
            }
            _ => return None,
        })
    }

    /// Records each bulk endpoint a Configure Endpoint at `input` adds, and
    /// forgets each it drops. True for a DCI that is bulk.
    pub(super) fn configure_bulk(&mut self, input: u64, slot: u8, dci: u8) -> bool {
        let at = input + 32 * (u64::from(dci) + 1);
        let dwords: [u32; 5] = core::array::from_fn(|i| self.read32(at + 4 * i as u64));
        let kind = (dwords[1] >> 3) & 0x7;
        if kind != 2 && kind != 6 {
            return false;
        }
        let pointer = u64::from(dwords[2]) | (u64::from(dwords[3]) << 32);
        let entry: &mut Slot = &mut self.slots[usize::from(slot) - 1];
        entry.contexts.insert(dci, dwords);
        entry.bulk.insert(
            dci,
            BulkRing {
                at: pointer & !0xF,
                cycle: pointer & 1 != 0,
                state: State::Running,
                input: kind == 6,
            },
        );
        true
    }

    fn bulk_event(&mut self, trb: u64, code: u8, residue: u32, slot: u8, dci: u8) {
        let control = (u32::from(trb::TRANSFER_EVENT) << 10)
            | (u32::from(dci) << 16)
            | (u32::from(slot) << 24);
        self.event(trb, (u32::from(code) << 24) | residue, control);
    }

    fn copy_in(&self, trbs: &[(u64, u64, u32)], bytes: &[u8]) {
        let mut at = 0;
        for &(_, buffer, len) in trbs {
            for offset in 0..len as usize {
                let Some(&byte) = bytes.get(at) else {
                    return;
                };
                // SAFETY: the driver's buffer, as long as the TRB says.
                unsafe { self.page_of(buffer + offset as u64).write_volatile(byte) };
                at += 1;
            }
        }
    }

    fn copy_out(&self, trbs: &[(u64, u64, u32)]) -> Vec<u8> {
        let mut bytes = Vec::new();
        for &(_, buffer, len) in trbs {
            for offset in 0..u64::from(len) {
                // SAFETY: as in copy_in.
                bytes.push(unsafe { self.page_of(buffer + offset).read_volatile() });
            }
        }
        bytes
    }

    /// The TRB `moved` bytes into the TD end in, and what it left over.
    fn stopped_at(trbs: &[(u64, u64, u32)], moved: usize) -> (u64, u32) {
        let mut before = 0;
        for &(address, _, len) in trbs {
            let len = len as usize;
            if moved < before + len {
                return (address, (len - (moved - before)) as u32);
            }
            before += len;
        }
        (trbs[trbs.len() - 1].0, 0)
    }

    /// Runs what is queued on `slot`'s bulk endpoint `dci`, TD by TD.
    pub(super) fn run_bulk(&mut self, slot: u8, dci: u8) {
        let index = usize::from(slot) - 1;
        loop {
            let Some(ring) = self.slots[index].bulk.get_mut(&dci) else {
                return;
            };
            if ring.state == State::Halted {
                return;
            }
            ring.state = State::Running;
            let ring = *ring;
            // The TD: TRBs up to one that does not chain, across Links.
            let (mut at, mut cycle) = (ring.at, ring.cycle);
            let mut trbs = Vec::new();
            let mut controls = Vec::new();
            loop {
                let entry = self.trb(at);
                if entry.cycle() != cycle {
                    return;
                }
                if entry.kind() == trb::LINK {
                    if !trbs.is_empty() && entry.0[3] & CHAIN == 0 {
                        self.violations
                            .push("a Link inside a TD without its chain bit");
                    }
                    at = entry.parameter();
                    match entry.0[3] & TOGGLE_CYCLE != 0 {
                        true => cycle = !cycle,
                        false => self.violations.push("a Link without toggle cycle"),
                    }
                    self.across_links += u32::from(!trbs.is_empty());
                    continue;
                }
                trbs.push((at, entry.parameter(), entry.0[2] & 0x1_FFFF));
                controls.push(entry);
                at += 16;
                if !entry.chained() {
                    break;
                }
            }
            let total: usize = trbs.iter().map(|t| t.2 as usize).sum();
            self.check_td(index, dci, &controls, total);
            self.tds.push(trbs.iter().map(|t| (t.1, t.2)).collect());
            let record = self.slots[index].record;
            let out = (!ring.input).then(|| self.copy_out(&trbs));
            let Some(stick) = self
                .device_at(record.root_port, record.route)
                .and_then(|device| device.stick_mut())
            else {
                // Nothing there answers: the TD never ends.
                return;
            };
            let answer = match &out {
                Some(bytes) => stick.bulk_out(bytes),
                None => stick.bulk_in(total),
            };
            let last = trbs[trbs.len() - 1];
            let advance = |xhc: &mut Xhc| {
                if let Some(ring) = xhc.slots[index].bulk.get_mut(&dci) {
                    ring.at = at;
                    ring.cycle = cycle;
                }
            };
            match answer {
                Answer::Nak => return,
                Answer::Stray => {
                    self.bulk_event(STRAY, trb::SUCCESS, 0, slot, dci);
                    return;
                }
                Answer::Vanish => {
                    self.unplug_port(record.root_port);
                    return;
                }
                Answer::Data(bytes) => {
                    self.copy_in(&trbs, &bytes);
                    self.finish(&trbs, bytes.len(), slot, dci);
                    advance(self);
                }
                Answer::Took(taken) => {
                    self.finish(&trbs, taken, slot, dci);
                    advance(self);
                }
                Answer::Stall(bytes, moved) => {
                    self.copy_in(&trbs, &bytes);
                    self.halt(&trbs, moved, trb::STALL, slot, dci);
                    return;
                }
                Answer::Fail(code) => {
                    self.halt(&trbs, 0, code, slot, dci);
                    return;
                }
                Answer::BigResidue(bytes) => {
                    self.copy_in(&trbs, &bytes);
                    self.bulk_event(last.0, trb::SHORT_PACKET, last.2 + 16, slot, dci);
                    advance(self);
                }
                Answer::DoubleShort(bytes) => {
                    self.copy_in(&trbs, &bytes);
                    self.finish(&trbs, bytes.len(), slot, dci);
                    // The last TRB's interrupt-on-completion as well, when
                    // the data stopped in another TRB.
                    let (short, _) = Self::stopped_at(&trbs, bytes.len());
                    if bytes.len() < total && short != last.0 {
                        self.bulk_event(last.0, trb::SHORT_PACKET, last.2, slot, dci);
                    }
                    advance(self);
                }
            }
        }
    }

    /// Notes what a controller would take amiss in a TD's TRBs: each a
    /// Normal TRB with ISP, IOC on the last only, and a TD Size of the
    /// packets left after it (at most 31).
    fn check_td(&mut self, index: usize, dci: u8, trbs: &[Trb], total: usize) {
        let packet = self.slots[index]
            .contexts
            .get(&dci)
            .map_or(512, |c| (c[1] >> 16) as usize)
            .max(1);
        let mut moved = 0;
        for (at, entry) in trbs.iter().enumerate() {
            let last = at + 1 == trbs.len();
            let control = entry.0[3];
            if entry.kind() != trb::NORMAL {
                self.violations
                    .push("a TRB in a bulk TD that is not Normal");
            }
            if control & SHORT_PACKET_EVENT == 0 {
                self.violations.push("a bulk TRB without ISP");
            }
            if (control & INTERRUPT_ON_COMPLETION != 0) != last {
                self.violations
                    .push("IOC on a TRB that is not the TD's last, or none on it");
            }
            moved += (entry.0[2] & 0x1_FFFF) as usize;
            let left = (total - moved).div_ceil(packet).min(31) as u32;
            if (entry.0[2] >> 17) & 0x1F != left {
                self.violations
                    .push("a TD Size that is not the packets left");
            }
        }
    }

    /// The event of a TD that moved `moved` bytes: success on its last TRB,
    /// or a short packet where the data stopped.
    fn finish(&mut self, trbs: &[(u64, u64, u32)], moved: usize, slot: u8, dci: u8) {
        let total: usize = trbs.iter().map(|t| t.2 as usize).sum();
        if moved >= total {
            let last = trbs[trbs.len() - 1].0;
            self.bulk_event(last, trb::SUCCESS, 0, slot, dci);
            return;
        }
        let (address, residue) = Self::stopped_at(trbs, moved);
        self.bulk_event(address, trb::SHORT_PACKET, residue, slot, dci);
    }

    /// The TD stopped after `moved` bytes with `code`, and the endpoint
    /// halted there.
    fn halt(&mut self, trbs: &[(u64, u64, u32)], moved: usize, code: u8, slot: u8, dci: u8) {
        let (address, residue) = Self::stopped_at(trbs, moved);
        if let Some(ring) = self.slots[usize::from(slot) - 1].bulk.get_mut(&dci) {
            ring.state = State::Halted;
        }
        self.bulk_event(address, code, residue, slot, dci);
    }
}
