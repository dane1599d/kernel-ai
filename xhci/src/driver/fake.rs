//! A fake xHCI controller with USB devices on its root ports, behind the
//! driver's `Hal`: it keeps the registers, runs the command ring and each slot's
//! control endpoint when a doorbell is rung, and writes the completion events,
//! so `Controller::start` and `enumerate` run over it as over hardware. The
//! devices are keyboards, mice, USB 2 hubs, with the ports and requests a hub
//! has (USB 2.0 11.24), and mass storage sticks, whose bulk rings it runs
//! (`bulk`). It checks little itself: it records what the driver put in each
//! slot context, for the tests to read.

mod bulk;
mod devices;
mod stick;

pub use bulk::State;
pub use devices::Device;
pub use stick::{BULK_IN, BULK_OUT, Fault, Phase, Stick};

use crate::hal::{Dma, Hal};
use crate::regs::{self, port};
use crate::trb;
use std::boxed::Box;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::vec::Vec;

const OPERATIONAL: usize = 0x20;
const DOORBELLS: usize = 0x800;
const RUNTIME: usize = 0x600;
const SLOTS: u8 = 16;
/// Where the port registers start in the operational registers (xHCI 5.4).
const PORTS: usize = 0x400;

#[repr(C, align(4096))]
struct Page([u8; 4096]);

/// What the driver put in a slot's contexts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotRecord {
    pub speed: u8,
    pub route: u32,
    pub root_port: u8,
    pub hub: bool,
    pub hub_ports: u8,
    pub think_time: u8,
    pub parent_slot: u8,
    pub parent_port: u8,
    /// Whether Address Device has run, and Configure Endpoint after it.
    pub addressed: bool,
    pub configures: u32,
    /// The slot context's first four dwords, as Address Device read them.
    pub raw: [u32; 4],
}

struct Slot {
    record: SlotRecord,
    ep0: u64,
    cycle: bool,
    /// Between Enable Slot and Disable Slot.
    enabled: bool,
    /// Interrupt endpoints' transfer rings, by DCI: where the next TRB is.
    rings: BTreeMap<u8, (u64, bool)>,
    /// Bulk endpoints' rings and states, by DCI.
    bulk: BTreeMap<u8, bulk::BulkRing>,
    /// The first five dwords of each bulk endpoint's context, as configured.
    contexts: BTreeMap<u8, [u32; 5]>,
}

impl Slot {
    fn new() -> Self {
        Self {
            record: SlotRecord::default(),
            ep0: 0,
            cycle: true,
            enabled: true,
            rings: BTreeMap::new(),
            bulk: BTreeMap::new(),
            contexts: BTreeMap::new(),
        }
    }
}

struct Xhc {
    ports: Vec<Option<Device>>,
    root: Vec<PortRegs>,
    pages: BTreeMap<u64, *mut u8>,
    next_page: u64,
    usbcmd: u32,
    dcbaap: u64,
    crcr: u64,
    command_cycle: bool,
    erstba: u64,
    event_index: u64,
    event_cycle: bool,
    slots: Vec<Slot>,
    /// Each command the controller ran, by its TRB type.
    commands: Vec<u8>,
    /// Each bulk TD run: its TRBs' buffers and lengths.
    tds: Vec<Vec<(u64, u32)>>,
    /// Bulk TDs that went on past a ring's Link TRB.
    across_links: u32,
    /// What a real controller would take amiss in the TRBs it was given.
    violations: Vec<&'static str>,
    /// The next command of this TRB type fails with this code.
    fail: Option<(u8, u8)>,
}

#[derive(Clone, Copy, Default)]
struct PortRegs {
    powered: bool,
    enabled: bool,
    change: u32,
}

/// The fake controller; cloned, one handle goes to the driver and the test keeps
/// the other.
#[derive(Clone)]
pub struct Fake {
    state: Rc<RefCell<Xhc>>,
    clock: Rc<Cell<u64>>,
}

impl Fake {
    /// A controller whose root ports 1, 2, ... have `ports` plugged in.
    pub fn new(ports: Vec<Option<Device>>) -> Self {
        // As QEMU's are at start: a connected port has its connect change set.
        let root = ports
            .iter()
            .map(|device| PortRegs {
                change: u32::from(device.is_some()) * port::CONNECT_CHANGE,
                ..PortRegs::default()
            })
            .collect();
        Self {
            state: Rc::new(RefCell::new(Xhc {
                ports,
                root,
                pages: BTreeMap::new(),
                next_page: 0x1_0000_0000,
                usbcmd: 0,
                dcbaap: 0,
                crcr: 0,
                command_cycle: true,
                erstba: 0,
                event_index: 0,
                event_cycle: true,
                slots: Vec::new(),
                commands: Vec::new(),
                tds: Vec::new(),
                across_links: 0,
                violations: Vec::new(),
                fail: None,
            })),
            clock: Rc::new(Cell::new(0)),
        }
    }

    /// What the driver put in slot `slot`'s contexts.
    pub fn slot(&self, slot: u8) -> SlotRecord {
        self.state.borrow().slots[usize::from(slot) - 1].record
    }

    pub fn slots(&self) -> u8 {
        self.state.borrow().slots.len() as u8
    }

    /// The virtual time, in ns.
    pub fn now(&self) -> u64 {
        self.clock.get()
    }

    /// The commands the controller ran, by TRB type.
    pub fn commands(&self) -> Vec<u8> {
        self.state.borrow().commands.clone()
    }

    /// Whether slot `slot` is enabled (Enable Slot and no Disable Slot since).
    pub fn enabled(&self, slot: u8) -> bool {
        self.state.borrow().slots[usize::from(slot) - 1].enabled
    }

    /// DMA pages the driver was given.
    pub fn pages(&self) -> usize {
        self.state.borrow().pages.len()
    }

    /// Takes the device off root port `port`: it is no longer connected or
    /// enabled, the connect change is set, and a Port Status Change event
    /// written.
    pub fn unplug(&self, port: u8) {
        self.state.borrow_mut().unplug_port(port);
    }

    /// The stick on root port `port`, to script or read.
    pub fn stick<T>(&self, port: u8, look: impl FnOnce(&mut Stick) -> T) -> T {
        let mut state = self.state.borrow_mut();
        let number = usize::from(port) - 1;
        let device = state.ports[number].as_mut().expect("a device there");
        look(device.stick_mut().expect("a stick there"))
    }

    /// Each bulk TD run so far: its TRBs' buffers and lengths.
    pub fn tds(&self) -> Vec<Vec<(u64, u32)>> {
        self.state.borrow().tds.clone()
    }

    /// What a real controller would take amiss in the TRBs it was given.
    pub fn violations(&self) -> Vec<&'static str> {
        self.state.borrow().violations.clone()
    }

    /// Fails the next command of TRB type `kind` with completion `code`.
    pub fn fail_next(&self, kind: u8, code: u8) {
        self.state.borrow_mut().fail = Some((kind, code));
    }

    /// Bulk TDs that went on past a ring's Link TRB.
    pub fn across_links(&self) -> u32 {
        self.state.borrow().across_links
    }

    /// The first five dwords of `slot`'s bulk endpoint `dci`'s context.
    pub fn endpoint(&self, slot: u8, dci: u8) -> Option<[u32; 5]> {
        let state = self.state.borrow();
        state.slots[usize::from(slot) - 1]
            .contexts
            .get(&dci)
            .copied()
    }

    /// The state of `slot`'s bulk endpoint `dci`.
    pub fn bulk_state(&self, slot: u8, dci: u8) -> Option<State> {
        let state = self.state.borrow();
        let ring = state.slots[usize::from(slot) - 1].bulk.get(&dci)?;
        Some(ring.state)
    }

    /// Puts `device` on root port `port`, which is then connected but not
    /// enabled until reset, with the connect change set and an event written.
    pub fn plug(&self, port: u8, device: Device) {
        let mut state = self.state.borrow_mut();
        let number = usize::from(port) - 1;
        state.ports[number] = Some(device);
        state.root[number].enabled = false;
        state.root[number].change |= port::CONNECT_CHANGE;
        state.port_event(port);
    }

    /// The hub at `root_port` and `route` (enabled all the way), to plug or
    /// unplug on its ports.
    pub fn hub(&self, root_port: u8, route: u32, change: impl FnOnce(&mut Device)) {
        let mut state = self.state.borrow_mut();
        change(state.device_at(root_port, route).expect("a hub there"));
    }

    /// Completes the hub in `slot`'s queued status-change transfer with its
    /// bitmap. False when nothing is queued, or no port has a change.
    pub fn hub_changes(&self, slot: u8) -> bool {
        let record = self.slot(slot);
        let bitmap = {
            let mut state = self.state.borrow_mut();
            match state.device_at(record.root_port, record.route) {
                Some(hub) => hub.changes(),
                None => return false,
            }
        };
        bitmap.iter().any(|b| *b != 0) && self.report(slot, 3, &bitmap)
    }

    /// Completes the transfer queued on `slot`'s interrupt endpoint `dci` with
    /// `bytes` as the report. False when nothing is queued there.
    pub fn report(&self, slot: u8, dci: u8, bytes: &[u8]) -> bool {
        let mut state = self.state.borrow_mut();
        let Some(&(at, cycle)) = state.slots[usize::from(slot) - 1].rings.get(&dci) else {
            return false;
        };
        let entry = state.trb(at);
        if entry.cycle() != cycle || entry.kind() != trb::NORMAL {
            return false;
        }
        let buffer = entry.parameter();
        for (offset, byte) in bytes.iter().enumerate() {
            // SAFETY: the driver's report buffer, at least a report long.
            unsafe { state.page_of(buffer + offset as u64).write_volatile(*byte) };
        }
        let len = entry.0[2] & 0x1_FFFF;
        let residue = len.saturating_sub(bytes.len() as u32);
        state.slots[usize::from(slot) - 1]
            .rings
            .insert(dci, (at + 16, cycle));
        let control = (u32::from(trb::TRANSFER_EVENT) << 10)
            | (u32::from(dci) << 16)
            | (u32::from(slot) << 24);
        let code = if residue > 0 {
            trb::SHORT_PACKET
        } else {
            trb::SUCCESS
        };
        state.event(at, (u32::from(code) << 24) | residue, control);
        true
    }
}

impl Xhc {
    fn unplug_port(&mut self, port: u8) {
        let number = usize::from(port) - 1;
        self.ports[number] = None;
        self.root[number].enabled = false;
        self.root[number].change |= port::CONNECT_CHANGE;
        self.port_event(port);
    }

    /// The device at `root_port` and `route`, if its root port is enabled.
    fn device_at(&mut self, root_port: u8, route: u32) -> Option<&mut Device> {
        let number = usize::from(root_port).checked_sub(1)?;
        if !self.root.get(number)?.enabled {
            return None;
        }
        self.ports.get_mut(number)?.as_mut()?.at(route)
    }

    fn page_of(&self, phys: u64) -> *mut u8 {
        let base = phys & !0xFFF;
        let page = self
            .pages
            .get(&base)
            .expect("a DMA address nobody was given");
        page.wrapping_add((phys & 0xFFF) as usize)
    }

    fn read32(&self, phys: u64) -> u32 {
        // SAFETY: inside a leaked page, which is 4-aligned and zeroed.
        unsafe { self.page_of(phys).cast::<u32>().read_volatile() }
    }

    fn write32(&self, phys: u64, value: u32) {
        // SAFETY: as in read32.
        unsafe { self.page_of(phys).cast::<u32>().write_volatile(value) }
    }

    fn trb(&self, phys: u64) -> trb::Trb {
        trb::Trb([
            self.read32(phys),
            self.read32(phys + 4),
            self.read32(phys + 8),
            self.read32(phys + 12),
        ])
    }

    /// Writes an event into the event ring.
    fn event(&mut self, parameter: u64, status: u32, control: u32) {
        let segment =
            u64::from(self.read32(self.erstba)) | (u64::from(self.read32(self.erstba + 4)) << 32);
        let size = u64::from(self.read32(self.erstba + 8));
        let at = segment + self.event_index * 16;
        self.write32(at, parameter as u32);
        self.write32(at + 4, (parameter >> 32) as u32);
        self.write32(at + 8, status);
        self.write32(at + 12, control | u32::from(self.event_cycle));
        self.event_index += 1;
        if self.event_index == size {
            self.event_index = 0;
            self.event_cycle = !self.event_cycle;
        }
    }

    fn port_event(&mut self, port: u8) {
        let control = u32::from(trb::PORT_STATUS_CHANGE) << 10;
        self.event(
            u64::from(port) << 24,
            u32::from(trb::SUCCESS) << 24,
            control,
        );
    }

    fn complete(&mut self, command: u64, code: u8, slot: u8) {
        let control = (u32::from(trb::COMMAND_COMPLETION) << 10) | (u32::from(slot) << 24);
        self.event(command, u32::from(code) << 24, control);
    }

    fn run_commands(&mut self) {
        loop {
            let at = self.crcr;
            let command = self.trb(at);
            if command.cycle() != self.command_cycle {
                return;
            }
            if command.kind() == trb::LINK {
                self.crcr = command.parameter();
                self.command_cycle = !self.command_cycle;
                continue;
            }
            self.crcr += 16;
            self.commands.push(command.kind());
            let slot = (command.0[3] >> 24) as u8;
            if let Some((_, code)) = self.fail.take_if(|(kind, _)| *kind == command.kind()) {
                self.complete(at, code, slot);
                continue;
            }
            if let Some(code) = self.bulk_command(&command) {
                self.complete(at, code, slot);
                continue;
            }
            let (code, slot) = match command.kind() {
                trb::ENABLE_SLOT => {
                    // A disabled slot is given out again first, as hardware may.
                    match self.slots.iter().position(|s| !s.enabled) {
                        Some(at) => {
                            self.slots[at] = Slot::new();
                            (trb::SUCCESS, at as u8 + 1)
                        }
                        None => {
                            self.slots.push(Slot::new());
                            (trb::SUCCESS, self.slots.len() as u8)
                        }
                    }
                }
                trb::DISABLE_SLOT => match self.slots.get_mut(usize::from(slot).wrapping_sub(1)) {
                    Some(entry) if entry.enabled => {
                        entry.enabled = false;
                        entry.rings.clear();
                        (trb::SUCCESS, slot)
                    }
                    // Slot Not Enabled.
                    _ => (11, slot),
                },
                trb::ADDRESS_DEVICE => (self.address(command.parameter(), slot), slot),
                trb::CONFIGURE_ENDPOINT => (self.configure(command.parameter(), slot), slot),
                trb::SET_DEQUEUE => {
                    let pointer = command.parameter();
                    let dci = ((command.0[3] >> 16) & 0x1F) as u8;
                    if let Some(entry) = self.slots.get_mut(usize::from(slot) - 1) {
                        let to = (pointer & !0xF, pointer & 1 != 0);
                        match dci {
                            1 => (entry.ep0, entry.cycle) = to,
                            dci => {
                                entry.rings.insert(dci, to);
                            }
                        }
                    }
                    (trb::SUCCESS, slot)
                }
                _ => (trb::SUCCESS, slot),
            };
            self.complete(at, code, slot);
        }
    }

    /// Reads the slot context of the input context at `input`.
    fn slot_context(&self, input: u64) -> SlotRecord {
        // 32-byte contexts: the input control context, then the slot's.
        let at = input + 32;
        let (d0, d1, d2) = (self.read32(at), self.read32(at + 4), self.read32(at + 8));
        SlotRecord {
            speed: ((d0 >> 20) & 0xF) as u8,
            route: d0 & 0xF_FFFF,
            root_port: (d1 >> 16) as u8,
            hub: d0 & (1 << 26) != 0,
            hub_ports: (d1 >> 24) as u8,
            think_time: ((d2 >> 16) & 3) as u8,
            parent_slot: d2 as u8,
            parent_port: (d2 >> 8) as u8,
            addressed: false,
            configures: 0,
            raw: [d0, d1, d2, self.read32(at + 12)],
        }
    }

    fn address(&mut self, input: u64, slot: u8) -> u8 {
        let mut record = self.slot_context(input);
        record.addressed = true;
        // The control endpoint's context follows the slot's.
        let ep0 = input + 64;
        let pointer = u64::from(self.read32(ep0 + 8)) | (u64::from(self.read32(ep0 + 12)) << 32);
        let found = self.device_at(record.root_port, record.route).is_some();
        let entry = &mut self.slots[usize::from(slot) - 1];
        entry.record = record;
        entry.ep0 = pointer & !0xF;
        entry.cycle = pointer & 1 != 0;
        match found {
            true => trb::SUCCESS,
            false => trb::TRANSACTION_ERROR,
        }
    }

    fn configure(&mut self, input: u64, slot: u8) -> u8 {
        let (drop, add) = (self.read32(input), self.read32(input + 4));
        let record = self.slot_context(input);
        for dci in 2..32u8 {
            if drop & (1 << dci) != 0 {
                let entry = &mut self.slots[usize::from(slot) - 1];
                entry.rings.remove(&dci);
                entry.bulk.remove(&dci);
                entry.contexts.remove(&dci);
            }
        }
        // Each interrupt endpoint added: its context's TR Dequeue Pointer.
        let mut rings = Vec::new();
        for dci in 2..32u8 {
            if add & (1 << dci) != 0 && !self.configure_bulk(input, slot, dci) {
                let at = input + 32 * (u64::from(dci) + 1) + 8;
                let pointer = u64::from(self.read32(at)) | (u64::from(self.read32(at + 4)) << 32);
                rings.push((dci, (pointer & !0xF, pointer & 1 != 0)));
            }
        }
        let entry = &mut self.slots[usize::from(slot) - 1];
        entry.rings.extend(rings);
        entry.record.configures += 1;
        if add & 1 != 0 {
            // The hub fields are what a Configure Endpoint may change.
            entry.record.hub = record.hub;
            entry.record.hub_ports = record.hub_ports;
            entry.record.think_time = record.think_time;
        }
        trb::SUCCESS
    }

    /// A transfer event for `trb` on the control endpoint of `slot`.
    fn transfer(&mut self, trb: u64, code: u8, residue: u32, slot: u8) {
        let control = (u32::from(trb::TRANSFER_EVENT) << 10) | (1 << 16) | (u32::from(slot) << 24);
        self.event(trb, (u32::from(code) << 24) | residue, control);
    }

    /// Runs what is queued on `slot`'s control endpoint.
    fn run_control(&mut self, slot: u8) {
        let index = usize::from(slot) - 1;
        let (mut setup, mut data) = ([0u8; 8], None::<(u64, u32, u64)>);
        loop {
            let at = self.slots[index].ep0;
            let entry = self.trb(at);
            if entry.cycle() != self.slots[index].cycle {
                return;
            }
            if entry.kind() == trb::LINK {
                self.slots[index].ep0 = entry.parameter();
                self.slots[index].cycle = !self.slots[index].cycle;
                continue;
            }
            self.slots[index].ep0 += 16;
            match entry.kind() {
                trb::SETUP => {
                    setup[..4].copy_from_slice(&entry.0[0].to_le_bytes());
                    setup[4..].copy_from_slice(&entry.0[1].to_le_bytes());
                    data = None;
                }
                trb::DATA => data = Some((entry.parameter(), entry.0[2] & 0xFFFF, at)),
                trb::STATUS => {
                    let record = self.slots[index].record;
                    let hangs = self
                        .device_at(record.root_port, record.route)
                        .is_some_and(|device| device.hangs(setup));
                    if hangs {
                        // Stuck at the status stage, which stays queued.
                        self.slots[index].ep0 = at;
                        return;
                    }
                    let answer = self
                        .device_at(record.root_port, record.route)
                        .and_then(|device| device.control(setup));
                    let Some(bytes) = answer else {
                        self.transfer(at, trb::STALL, 0, slot);
                        return;
                    };
                    if let Some((buffer, len, trb_at)) = data.take() {
                        for (offset, byte) in bytes.iter().enumerate() {
                            // SAFETY: the driver's data page holds a request's data.
                            unsafe { self.page_of(buffer + offset as u64).write_volatile(*byte) };
                        }
                        let moved = bytes.len() as u32;
                        if moved < len {
                            self.transfer(trb_at, trb::SHORT_PACKET, len - moved, slot);
                        }
                    }
                    self.transfer(at, trb::SUCCESS, 0, slot);
                }
                _ => {}
            }
        }
    }
}

impl Hal for Fake {
    fn dma(&mut self, pages: usize, _below_4g: bool) -> Option<Dma> {
        let block: &mut [Page] = Box::leak(
            (0..pages)
                .map(|_| Page([0; 4096]))
                .collect::<Vec<_>>()
                .into_boxed_slice(),
        );
        let mut state = self.state.borrow_mut();
        let phys = state.next_page;
        state.next_page += 4096 * pages as u64;
        for (at, page) in block.iter_mut().enumerate() {
            state
                .pages
                .insert(phys + 4096 * at as u64, page.0.as_mut_ptr());
        }
        let virt = block.first_mut()?.0.as_mut_ptr();
        // SAFETY: zeroed pages, contiguous, leaked so they outlive the
        // controller, used by nothing else but the fake, which reads them
        // between the driver's calls.
        Some(unsafe { Dma::new(phys, core::ptr::NonNull::new(virt)?, 4096 * pages) })
    }

    fn read32(&self, offset: usize) -> u32 {
        let state = self.state.borrow();
        let ports = state.ports.len();
        match offset {
            regs::CAPLENGTH => (0x0100 << 16) | OPERATIONAL as u32,
            regs::HCSPARAMS1 => u32::from(SLOTS) | ((ports as u32) << 24),
            regs::HCSPARAMS2 => 0,
            // AC64 and port power control; 32-byte contexts, no extended caps.
            regs::HCCPARAMS1 => 1 | (1 << 3),
            regs::DBOFF => DOORBELLS as u32,
            regs::RTSOFF => RUNTIME as u32,
            o if o == OPERATIONAL + regs::USBCMD => state.usbcmd,
            o if o == OPERATIONAL + regs::USBSTS => u32::from(state.usbcmd & regs::CMD_RUN == 0),
            o if o == OPERATIONAL + regs::PAGESIZE => 1,
            o if o >= OPERATIONAL + PORTS => {
                let number = (o - OPERATIONAL - PORTS) / 16;
                match (state.ports.get(number), state.root.get(number)) {
                    (Some(None), Some(regs)) if (o - OPERATIONAL - PORTS).is_multiple_of(16) => {
                        regs.change | (u32::from(regs.powered) * port::POWER)
                    }
                    (Some(Some(device)), Some(regs))
                        if (o - OPERATIONAL - PORTS).is_multiple_of(16) =>
                    {
                        let mut portsc = port::CONNECTED | regs.change;
                        portsc |= u32::from(regs.powered) * port::POWER;
                        portsc |= u32::from(regs.enabled) * (1 << 1);
                        if regs.enabled {
                            portsc |= u32::from(device.speed) << 10;
                        }
                        portsc
                    }
                    _ => 0,
                }
            }
            _ => 0,
        }
    }

    fn write32(&self, offset: usize, value: u32) {
        let mut state = self.state.borrow_mut();
        match offset {
            o if o == OPERATIONAL + regs::USBCMD => {
                state.usbcmd = value & !regs::CMD_RESET;
                if value & regs::CMD_RESET != 0 {
                    state.usbcmd = 0;
                }
            }
            o if o == OPERATIONAL + regs::CRCR => {
                state.crcr = (state.crcr & !0xFFFF_FFFF) | u64::from(value & !0x3F);
                state.command_cycle = value & 1 != 0;
            }
            o if o == OPERATIONAL + regs::CRCR + 4 => {
                state.crcr = (state.crcr & 0xFFFF_FFFF) | (u64::from(value) << 32);
            }
            o if o == OPERATIONAL + regs::DCBAAP => {
                state.dcbaap = (state.dcbaap & !0xFFFF_FFFF) | u64::from(value);
            }
            o if o == OPERATIONAL + regs::DCBAAP + 4 => {
                state.dcbaap = (state.dcbaap & 0xFFFF_FFFF) | (u64::from(value) << 32);
            }
            o if o == RUNTIME + regs::ERSTBA => {
                state.erstba = (state.erstba & !0xFFFF_FFFF) | u64::from(value);
            }
            o if o == RUNTIME + regs::ERSTBA + 4 => {
                state.erstba = (state.erstba & 0xFFFF_FFFF) | (u64::from(value) << 32);
            }
            o if (OPERATIONAL + PORTS..DOORBELLS).contains(&o) => {
                let number = (o - OPERATIONAL - PORTS) / 16;
                if !(o - OPERATIONAL - PORTS).is_multiple_of(16) || number >= state.root.len() {
                    return;
                }
                let attached = state.ports[number].is_some();
                let regs = &mut state.root[number];
                regs.change &= !(value & port::CHANGES);
                if value & port::POWER != 0 {
                    regs.powered = true;
                }
                if value & port::RESET != 0 && attached {
                    regs.enabled = true;
                    regs.change |= port::RESET_CHANGE;
                    state.port_event(number as u8 + 1);
                }
            }
            o if (DOORBELLS..DOORBELLS + 4 * 256).contains(&o) => {
                let slot = ((o - DOORBELLS) / 4) as u8;
                match slot {
                    0 => state.run_commands(),
                    slot if value == 1 => state.run_control(slot),
                    slot => state.run_bulk(slot, value as u8),
                }
            }
            _ => {}
        }
    }

    fn now_ns(&self) -> u64 {
        // Every read of the clock is a microsecond on.
        self.clock.set(self.clock.get() + 1000);
        self.clock.get()
    }

    fn delay(&self, ns: u64) {
        self.clock.set(self.clock.get() + ns);
    }
}
