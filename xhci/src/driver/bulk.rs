//! Bulk endpoints and transfers for a Bulk-Only mass storage stick (plan 6.4
//! H-3). [`Controller::bind_storage`] gives the stick's interface its bulk IN
//! and OUT endpoint contexts and rings; [`Stick`] moves its bytes, one
//! transfer at a time, waiting for each as the driver waits for a control
//! transfer. Data goes through one bounce buffer, taken on the first transfer
//! and kept: a transfer longer than it is cut into TDs, and each TD into
//! Normal TRBs that never cross 64 KiB.
//!
//! A stall halts the endpoint on the host. Recovery goes by the state the
//! endpoint is really in: a halted one is reset (Reset Endpoint) and pointed
//! past the TD (Set TR Dequeue), as `poll`'s `clear_halt` does for an
//! interrupt endpoint; one that is not halted (Reset Endpoint answers Context
//! State Error), or one a Set TR Dequeue failed for, is stopped and its
//! context dropped and added again. Then the device is told to clear its halt
//! (CLEAR_FEATURE(ENDPOINT_HALT)). Each step is waited for, and a recovery
//! that fails is owed: the pipe's next transfer runs it first. Babble and
//! transaction errors halt it the same way and are recovered the same way,
//! then named, with their own code even when the recovery fails. A TD that
//! does not end within the bulk timeout is stopped and stepped over; so is an
//! EP0 request (a class request, CLEAR_FEATURE) that does not finish. An event that names a
//! TRB the TD does not have, or a length past what a TRB asked, ends the
//! transfer the same way. Nothing a device or the controller does here
//! panics or waits for ever.

use super::{Controller, Device};
use crate::context::{self, Endpoint as EndpointContext, Path};
use crate::descriptor;
use crate::hal::{Dma, Hal};
use crate::regs::{self, port};
use crate::ring::{self, Producer};
use crate::storage::{self, BulkOnly, Interface, Moved, Pipe};
use crate::trb::{self, Event, Trb};
use crate::{Error, PAGE};

/// Sticks the driver keeps.
pub(super) const MAX_STICKS: usize = 2;
/// The bounce buffer: 64 pages, 256 KiB, so a 1 MiB read is four TDs.
pub(super) const BUFFER_PAGES: usize = 64;
const BUFFER_BYTES: usize = BUFFER_PAGES * PAGE;
/// TRBs in one TD: the buffer's 64 KiB pieces, one more when it does not
/// start on a 64 KiB boundary.
const MAX_TRBS: usize = BUFFER_BYTES / storage::TRB_SPAN as usize + 1;
/// How long one bulk transfer may take before it is abandoned, unless the
/// host sets another with [`Controller::set_bulk_timeout`].
pub(super) const BULK_TIMEOUT_NS: u64 = 10_000_000_000;

/// A bound stick, as the driver names it to its host. It stays valid until
/// the stick is detached; a handle to a stick that is gone, or to a slot a
/// later stick took, gets [`Error::Detached`]. The serial that tells them
/// apart counts this controller's sticks: an id names a stick of the
/// controller that gave it, and means nothing to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StorageId {
    at: u8,
    serial: u32,
}

/// One bulk endpoint of a bound stick.
struct BulkPipe {
    dci: u8,
    address: u8,
    ring: Producer,
    ring_mem: Dma,
    max_packet: u16,
    burst: u8,
    /// A recovery or an abandon failed: the pipe is reset
    /// ([`Controller::reset_pipe`]) before its next transfer.
    needs_reset: bool,
    /// The last TRB of the TD before, which ended short: a controller may
    /// still report that TRB's interrupt-on-completion, which is let pass
    /// until the next TD's own event comes or the ring reuses the TRB.
    stale: Option<u64>,
}

/// A bound stick: its device, interface and two pipes.
pub(super) struct Bound {
    pub(super) device: usize,
    slot: u8,
    root_port: u8,
    interface: u8,
    serial: u32,
    /// In, then Out.
    pipes: [BulkPipe; 2],
    /// Its root port went away under a transfer.
    gone: bool,
}

impl Bound {
    pub(super) fn into_pages(self) -> [Dma; 2] {
        let [bulk_in, bulk_out] = self.pipes;
        [bulk_in.ring_mem, bulk_out.ring_mem]
    }
}

fn side(pipe: Pipe) -> usize {
    match pipe {
        Pipe::In => 0,
        Pipe::Out => 1,
    }
}

/// One queued TD: each TRB's address and length.
struct Td {
    trbs: [(u64, u32); MAX_TRBS],
    count: usize,
}

impl Td {
    /// The bytes the TRBs before `index` asked for.
    fn before(&self, index: usize) -> usize {
        self.trbs[..index].iter().map(|t| t.1 as usize).sum()
    }
}

impl<H: Hal> Controller<H> {
    /// Gives device `index`'s Bulk-Only interface its bulk endpoints, at
    /// `speed` and `path`. None when its endpoints cannot be used at that
    /// speed (a low-speed device has no bulk), and for a stick behind a hub:
    /// a transfer watches its root port for the unplug, and behind a hub that
    /// port stays connected, so such a stick is not bound yet.
    pub(super) fn bind_storage(
        &mut self,
        index: usize,
        speed: u8,
        path: &Path,
        found: &Interface,
    ) -> Result<Option<StorageId>, Error> {
        if path.route != 0 {
            return Ok(None);
        }
        let (Some(in_packet), Some(out_packet)) = (
            storage::packet_size(speed, found.bulk_in.max_packet),
            storage::packet_size(speed, found.bulk_out.max_packet),
        ) else {
            return Ok(None);
        };
        let at = self
            .sticks
            .iter()
            .position(Option::is_none)
            .ok_or(Error::TooMany)?;
        let device = self.devices[index].as_ref().ok_or(Error::TooMany)?;
        let slot = device.slot;
        let super_speed = speed >= crate::regs::speed::SUPER;
        let in_mem = self.page()?;
        let out_mem = match self.page() {
            Ok(page) => page,
            Err(error) => {
                self.give_back(in_mem);
                return Err(error);
            }
        };
        let pipe = |endpoint: &storage::BulkEndpoint, packet, mem: Dma| BulkPipe {
            dci: context::dci(endpoint.address),
            address: endpoint.address,
            ring: Producer::new(mem.phys(), ring::ENTRIES),
            ring_mem: mem,
            max_packet: packet,
            burst: if super_speed { endpoint.burst } else { 0 },
            needs_reset: false,
            stale: None,
        };
        let pipes = [
            pipe(&found.bulk_in, in_packet, in_mem),
            pipe(&found.bulk_out, out_packet, out_mem),
        ];
        let add = (1 << pipes[0].dci) | (1 << pipes[1].dci);
        if let Err(error) = self.configure_pipes(index, path, speed, &pipes, 0, add) {
            // The controller took no ring for endpoints it was not given.
            let [a, b] = pipes;
            self.give_back(a.ring_mem);
            self.give_back(b.ring_mem);
            return Err(error);
        }
        self.serial = self.serial.wrapping_add(1);
        let serial = self.serial;
        self.sticks[at] = Some(Bound {
            device: index,
            slot,
            root_port: path.root_port,
            interface: found.number,
            serial,
            pipes,
            gone: false,
        });
        Ok(Some(StorageId {
            at: at as u8,
            serial,
        }))
    }

    /// Runs Configure Endpoint on device `index` dropping the endpoints in
    /// `drop` and adding those in `add`, from the pipes' contexts: each
    /// pipe's ring as it stands now, so its next TRB is where it starts.
    fn configure_pipes(
        &mut self,
        index: usize,
        path: &Path,
        speed: u8,
        pipes: &[BulkPipe; 2],
        drop: u32,
        add: u32,
    ) -> Result<(), Error> {
        let bytes = self.caps.context_bytes;
        let device = self.devices[index].as_mut().ok_or(Error::TooMany)?;
        let last = pipes[0].dci.max(pipes[1].dci);
        device.input.zero(0, PAGE);
        let mut control = context::input_control(add | 1);
        control[0] = drop;
        device.input.write_dwords(0, &control);
        device.input.write_dwords(
            context::input_offset(0, bytes),
            &context::slot_at(speed, path, last, None),
        );
        for (number, pipe) in pipes.iter().enumerate() {
            if add & (1 << pipe.dci) == 0 {
                continue;
            }
            let (dequeue, cycle) = pipe.ring.dequeue();
            let mut endpoint =
                EndpointContext::bulk(number == 0, pipe.max_packet, pipe.burst, dequeue);
            endpoint.cycle = cycle;
            device
                .input
                .write_dwords(context::input_offset(pipe.dci, bytes), &endpoint.dwords());
        }
        let (input, slot) = (device.input.phys(), device.slot);
        self.command(Trb::configure_endpoint(input, slot))
            .map(drop_slot)
    }

    /// The bound sticks.
    pub fn sticks(&self) -> impl Iterator<Item = StorageId> + '_ {
        self.sticks.iter().enumerate().filter_map(|(at, bound)| {
            bound.as_ref().map(|bound| StorageId {
                at: at as u8,
                serial: bound.serial,
            })
        })
    }

    /// The stick `id` names, to move its bytes.
    pub fn stick(&mut self, id: StorageId) -> Stick<'_, H> {
        Stick {
            controller: self,
            id,
        }
    }

    /// How long one bulk transfer may take from here on.
    pub fn set_bulk_timeout(&mut self, ns: u64) {
        self.bulk_timeout_ns = ns;
    }

    /// Where `id`'s stick is kept, if it is still there and its port still
    /// connected.
    fn bound(&mut self, id: StorageId) -> Result<usize, Error> {
        let at = usize::from(id.at);
        let bound = self
            .sticks
            .get(at)
            .and_then(Option::as_ref)
            .filter(|b| b.serial == id.serial && !b.gone)
            .ok_or(Error::Detached)?;
        let portsc = self.hal.read32(self.caps.portsc(bound.root_port));
        if portsc & port::CONNECTED == 0 {
            self.gone(at);
            return Err(Error::Detached);
        }
        Ok(at)
    }

    fn gone(&mut self, at: usize) {
        if let Some(bound) = self.sticks[at].as_mut() {
            bound.gone = true;
        }
    }

    /// The bounce buffer's address, taking it on first use.
    fn bounce(&mut self) -> Result<u64, Error> {
        if self.bulk_buffer.is_none() {
            self.bulk_buffer = Some(
                self.hal
                    .dma(BUFFER_PAGES, !self.caps.addr64)
                    .ok_or(Error::NoMemory)?,
            );
        }
        Ok(self.bulk_buffer.as_ref().map_or(0, Dma::phys))
    }

    fn send(&mut self, id: StorageId, data: &[u8]) -> Result<Moved, Error> {
        let at = self.bound(id)?;
        self.bounce()?;
        let mut sent = 0;
        for chunk in data.chunks(BUFFER_BYTES) {
            if let Some(buffer) = self.bulk_buffer.as_mut() {
                buffer.write_bytes(0, chunk);
            }
            let moved = self.transfer(at, Pipe::Out, chunk.len())?;
            sent += moved.bytes;
            if moved.stalled || moved.bytes < chunk.len() {
                return Ok(Moved {
                    bytes: sent,
                    stalled: moved.stalled,
                });
            }
        }
        Ok(Moved {
            bytes: sent,
            stalled: false,
        })
    }

    fn receive(&mut self, id: StorageId, out: &mut [u8]) -> Result<Moved, Error> {
        let at = self.bound(id)?;
        self.bounce()?;
        let mut came = 0;
        for chunk in out.chunks_mut(BUFFER_BYTES) {
            let moved = self.transfer(at, Pipe::In, chunk.len())?;
            if let Some(buffer) = self.bulk_buffer.as_ref() {
                buffer.read_bytes(0, &mut chunk[..moved.bytes]);
            }
            came += moved.bytes;
            if moved.stalled || moved.bytes < chunk.len() {
                return Ok(Moved {
                    bytes: came,
                    stalled: moved.stalled,
                });
            }
        }
        Ok(Moved {
            bytes: came,
            stalled: false,
        })
    }

    /// Queues one TD of `len` bytes (at most the bounce buffer) on stick
    /// `at`'s `pipe`, rings it and waits for it.
    fn transfer(&mut self, at: usize, pipe: Pipe, len: usize) -> Result<Moved, Error> {
        let phys = self.bounce()?;
        let owed = self.sticks[at]
            .as_ref()
            .is_some_and(|b| b.pipes[side(pipe)].needs_reset);
        if owed {
            // A recovery or an abandon that failed before: tried again first.
            self.recover_bulk(at, pipe)?;
        }
        let bound = self.sticks[at].as_mut().ok_or(Error::Detached)?;
        let (slot, root_port) = (bound.slot, bound.root_port);
        let bulk = &mut bound.pipes[side(pipe)];
        let mut td = Td {
            trbs: [(0, 0); MAX_TRBS],
            count: 0,
        };
        let pieces = storage::pieces(phys, len.min(BUFFER_BYTES));
        let total = len.min(BUFFER_BYTES);
        let mut queued = 0;
        let mut pieces = pieces.peekable();
        while let Some((address, length)) = pieces.next() {
            queued += length as usize;
            let last = pieces.peek().is_none();
            let size = storage::td_size(total - queued, bulk.max_packet);
            let entry = Self::queue_chained(
                &mut bulk.ring,
                &mut bulk.ring_mem,
                Trb::bulk(address, length, size, last),
            );
            td.trbs[td.count] = (entry, length);
            td.count += 1;
            // The ring came round to the stale TRB: its event cannot come now.
            if bulk.stale == Some(entry) {
                bulk.stale = None;
            }
        }
        if td.count == 0 {
            return Ok(Moved {
                bytes: 0,
                stalled: false,
            });
        }
        let dci = bulk.dci;
        // One deadline for the TD, however many events come before it ends.
        let deadline = self.hal.now_ns().saturating_add(self.bulk_timeout_ns);
        self.ring_doorbell(slot, dci);
        loop {
            let (trb, residue, code) = match self.wait_bulk(slot, dci, root_port, deadline) {
                Ok(waited) => waited,
                Err(Error::Detached) => {
                    self.gone(at);
                    return Err(Error::Detached);
                }
                Err(error) => {
                    self.abandon(at, pipe);
                    return Err(error);
                }
            };
            let bulk = &mut self.sticks[at].as_mut().ok_or(Error::Detached)?.pipes[side(pipe)];
            if bulk.stale.take_if(|stale| *stale == trb).is_some() {
                continue;
            }
            let Some(index) = td.trbs[..td.count].iter().position(|t| t.0 == trb) else {
                self.errors += 1;
                self.abandon(at, pipe);
                return Err(Error::BadEvent);
            };
            // Events come in order: once this TD's is here, the TD before
            // has no more to come.
            bulk.stale = None;
            let asked = td.trbs[index].1;
            if residue > asked {
                self.errors += 1;
                self.abandon(at, pipe);
                return Err(Error::BadEvent);
            }
            let bytes = td.before(index) + (asked - residue) as usize;
            let last = index + 1 == td.count;
            match code {
                // Success on a TRB inside the TD ends it there too: the
                // controller moved on, and the last TRB's event, if it
                // comes, is let pass.
                trb::SUCCESS | trb::SHORT_PACKET => {
                    bulk.stale = (!last).then_some(td.trbs[td.count - 1].0);
                    return Ok(Moved {
                        bytes,
                        stalled: false,
                    });
                }
                // A stall is the device's word, once its halt is cleared; a
                // recovery that fails leaves the stall's code, and the pipe
                // owing a reset.
                trb::STALL => {
                    return match self.recover_bulk(at, pipe) {
                        Ok(()) => Ok(Moved {
                            bytes,
                            stalled: true,
                        }),
                        Err(_) => Err(Error::Completion(trb::STALL)),
                    };
                }
                code => {
                    self.errors += 1;
                    let _ = self.recover_bulk(at, pipe);
                    return Err(Error::Completion(code));
                }
            }
        }
    }

    /// Queues `trb` and returns its address. A ring's Link TRB in the middle
    /// of a TD carries the chain bit, so the TD goes on past it (xHCI
    /// 4.11.5.1).
    fn queue_chained(ring: &mut Producer, mem: &mut Dma, trb: Trb) -> u64 {
        let (write, link) = ring.push(trb);
        Self::write_trb(mem, write);
        if let Some(mut link) = link {
            if trb.chained() {
                link.trb = link.trb.with_chain();
            }
            Self::write_trb(mem, link);
        }
        ring.address(write.index)
    }

    /// Waits for the next event of `slot`'s endpoint `dci`, keeping others
    /// for the next poll. A change on `root_port` that leaves it with
    /// nothing connected ends the wait with [`Error::Detached`].
    /// Returns the event's TRB, residue and completion code.
    fn wait_bulk(
        &mut self,
        slot: u8,
        dci: u8,
        root_port: u8,
        deadline: u64,
    ) -> Result<(u64, u32, u8), Error> {
        loop {
            if let Some(event) = self.next_event() {
                self.update_dequeue();
                match event {
                    Event::Transfer {
                        trb,
                        residue,
                        code,
                        slot: s,
                        dci: d,
                    } if s == slot && d == dci => return Ok((trb, residue, code)),
                    Event::PortStatus { port } if port == root_port => {
                        self.keep(event);
                        let portsc = self.hal.read32(self.caps.portsc(root_port));
                        if portsc & port::CONNECTED == 0 {
                            return Err(Error::Detached);
                        }
                    }
                    other => self.keep(other),
                }
                continue;
            }
            if self.op_read(regs::USBSTS) & (regs::STS_HOST_ERROR | regs::STS_CONTROLLER_ERROR) != 0
            {
                return Err(Error::Halted);
            }
            if self.hal.now_ns() > deadline {
                return Err(Error::Timeout);
            }
            core::hint::spin_loop();
        }
    }

    /// Runs `command`: true when it completed, false on a Context State
    /// Error (the endpoint was not in a state the command takes), any other
    /// failure as itself.
    fn state_command(&mut self, command: Trb) -> Result<bool, Error> {
        match self.command(command) {
            Ok(_) => Ok(true),
            Err(Error::Completion(trb::CONTEXT_STATE_ERROR)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Gives up on what is queued on `slot`'s endpoint `dci`: stops it (or
    /// resets it, if it halted meanwhile) and points it past the TD. True
    /// when that is all it needs: false when a command failed, or when the
    /// endpoint had halted, since then the device's halt is still to clear.
    fn abandon_endpoint(&mut self, slot: u8, dci: u8, dequeue: (u64, bool)) -> bool {
        let (stopped, halted) = match self.state_command(Trb::stop_endpoint(slot, dci)) {
            Ok(false) => (
                self.command(Trb::reset_endpoint(slot, dci)).map(drop_slot),
                true,
            ),
            Ok(true) => (Ok(()), false),
            Err(error) => (Err(error), false),
        };
        let moved =
            stopped.and_then(|_| self.command(Trb::set_dequeue(slot, dci, dequeue.0, dequeue.1)));
        if moved.is_err() {
            self.errors += 1;
        }
        moved.is_ok() && !halted
    }

    /// Gives up on stick `at`'s TD on `pipe`. If that fails, the pipe owes a
    /// reset, which its next transfer runs first.
    fn abandon(&mut self, at: usize, pipe: Pipe) {
        let Some(bound) = self.sticks[at].as_mut() else {
            return;
        };
        let slot = bound.slot;
        let bulk = &mut bound.pipes[side(pipe)];
        let (dci, dequeue) = (bulk.dci, bulk.ring.dequeue());
        bulk.stale = None;
        let done = self.abandon_endpoint(slot, dci, dequeue);
        if let Some(bound) = self.sticks[at].as_mut() {
            bound.pipes[side(pipe)].needs_reset |= !done;
        }
    }

    /// Gets stick `at`'s `pipe` going again on the host, from whatever state
    /// it is in, with its next TRB at the ring's enqueue and its data toggle
    /// at DATA0. Halted: Reset Endpoint, then Set TR Dequeue. Not halted
    /// (Reset Endpoint answers Context State Error), or a Set TR Dequeue that
    /// failed: Stop Endpoint (a Context State Error there says it is stopped
    /// already), then its context dropped and added again.
    fn reset_pipe(&mut self, at: usize, pipe: Pipe) -> Result<(), Error> {
        let bound = self.sticks[at].as_mut().ok_or(Error::Detached)?;
        let slot = bound.slot;
        let bulk = &mut bound.pipes[side(pipe)];
        bulk.stale = None;
        let (dci, dequeue) = (bulk.dci, bulk.ring.dequeue());
        let mut done = false;
        if self.state_command(Trb::reset_endpoint(slot, dci))? {
            done = self
                .command(Trb::set_dequeue(slot, dci, dequeue.0, dequeue.1))
                .is_ok();
        }
        if !done {
            self.state_command(Trb::stop_endpoint(slot, dci))?;
            self.renew_pipe(at, pipe)?;
        }
        Ok(())
    }

    /// Drops stick `at`'s `pipe`'s endpoint context and adds it again, its
    /// ring as it stands: a fresh context, its toggle at DATA0.
    fn renew_pipe(&mut self, at: usize, pipe: Pipe) -> Result<(), Error> {
        let bound = self.sticks[at].as_ref().ok_or(Error::Detached)?;
        let (index, dci) = (bound.device, bound.pipes[side(pipe)].dci);
        let device = self.devices[index].as_ref().ok_or(Error::Detached)?;
        let (speed, path) = (device.speed, path_of(device));
        // The pipes are taken out of the bound stick for the command and put
        // back after it, whatever came of it.
        let bound = self.sticks[at].take().ok_or(Error::Detached)?;
        let done = self.configure_pipes(index, &path, speed, &bound.pipes, 1 << dci, 1 << dci);
        self.sticks[at] = Some(bound);
        done
    }

    /// A request on stick `at`'s device's EP0; one that does not finish in
    /// time is stopped and stepped over, so EP0 takes the next.
    fn ep0_request(&mut self, at: usize, setup: [u8; 8]) -> Result<usize, Error> {
        let bound = self.sticks[at].as_ref().ok_or(Error::Detached)?;
        let (index, slot) = (bound.device, bound.slot);
        let result = self.control(index, setup);
        if result == Err(Error::Timeout) {
            let dequeue = self.devices[index]
                .as_ref()
                .ok_or(Error::Detached)?
                .ep0
                .dequeue();
            self.abandon_endpoint(slot, 1, dequeue);
        }
        result
    }

    /// The host side ([`Self::reset_pipe`]), then the device's:
    /// CLEAR_FEATURE(ENDPOINT_HALT), which ends a stall and puts its toggle
    /// at DATA0 too. The whole of it is owed until it all works: the pipe's
    /// next transfer runs it first.
    fn recover_bulk(&mut self, at: usize, pipe: Pipe) -> Result<(), Error> {
        let bound = self.sticks[at].as_mut().ok_or(Error::Detached)?;
        bound.pipes[side(pipe)].needs_reset = true;
        let address = bound.pipes[side(pipe)].address;
        self.reset_pipe(at, pipe)?;
        self.ep0_request(at, descriptor::clear_endpoint_halt(address))?;
        if let Some(bound) = self.sticks[at].as_mut() {
            bound.pipes[side(pipe)].needs_reset = false;
        }
        Ok(())
    }

    /// Forgets stick `id`, whose device was not configured after all. Its
    /// rings stay the controller's, in the slot's contexts, until the slot
    /// is disabled, so they are not given back.
    pub(super) fn forget_stick(&mut self, id: StorageId) {
        let at = usize::from(id.at);
        if self.sticks[at]
            .as_ref()
            .is_some_and(|b| b.serial == id.serial)
        {
            self.sticks[at] = None;
        }
    }

    /// Clears `pipe`'s halt for a protocol's reset recovery, on the host and
    /// on the device ([`Self::recover_bulk`]).
    fn clear_pipe(&mut self, id: StorageId, pipe: Pipe) -> Result<(), Error> {
        let at = self.bound(id)?;
        self.recover_bulk(at, pipe)
    }

    /// A class request to stick `id`'s interface on its control endpoint. A
    /// stall comes back as one, the endpoint already reset; a request that
    /// does not finish in time is stopped and stepped over. An OUT request
    /// with data is refused: nothing here sends the caller's bytes.
    fn class(&mut self, id: StorageId, setup: [u8; 8], data: &mut [u8]) -> Result<Moved, Error> {
        let at = self.bound(id)?;
        let bound = self.sticks[at].as_ref().ok_or(Error::Detached)?;
        let class_to_interface = setup[0] & 0x7F == 0x21;
        let out_data = !descriptor::reads(&setup) && descriptor::length(&setup) > 0;
        if !class_to_interface
            || out_data
            || u16::from_le_bytes([setup[4], setup[5]]) != bound.interface.into()
        {
            return Err(Error::Unsupported);
        }
        let index = bound.device;
        match self.ep0_request(at, setup) {
            Ok(moved) => {
                let moved = moved.min(data.len());
                if let Some(device) = self.devices[index].as_ref() {
                    device.data.read_bytes(0, &mut data[..moved]);
                }
                Ok(Moved {
                    bytes: moved,
                    stalled: false,
                })
            }
            Err(Error::Completion(trb::STALL)) => Ok(Moved {
                bytes: 0,
                stalled: true,
            }),
            Err(error) => Err(error),
        }
    }

    /// Whether `slot`'s endpoint `dci` is a bound stick's pipe: its events
    /// are its transfer's, and one no transfer waits for is not kept.
    pub(super) fn is_stick_pipe(&self, slot: u8, dci: u8) -> bool {
        self.sticks
            .iter()
            .flatten()
            .any(|b| b.slot == slot && b.pipes.iter().any(|p| p.dci == dci))
    }
}

/// Where device `device` sits, as its slot context says it.
fn path_of(device: &Device) -> Path {
    Path {
        root_port: device.root_port,
        route: device.route,
        translator: device.translator,
    }
}

fn drop_slot(_: u8) {}

/// A bound stick, borrowed from its controller to move bytes. See
/// [`BulkOnly`] for what each call does and how it fails.
pub struct Stick<'a, H: Hal> {
    controller: &'a mut Controller<H>,
    id: StorageId,
}

impl<H: Hal> Stick<'_, H> {
    pub fn id(&self) -> StorageId {
        self.id
    }
}

impl<H: Hal> BulkOnly for Stick<'_, H> {
    fn interface(&self) -> u8 {
        let at = usize::from(self.id.at);
        self.controller.sticks[at]
            .as_ref()
            .filter(|b| b.serial == self.id.serial)
            .map_or(0, |b| b.interface)
    }

    fn send(&mut self, data: &[u8]) -> Result<Moved, Error> {
        self.controller.send(self.id, data)
    }

    fn receive(&mut self, buffer: &mut [u8]) -> Result<Moved, Error> {
        self.controller.receive(self.id, buffer)
    }

    fn class(&mut self, setup: [u8; 8], data: &mut [u8]) -> Result<Moved, Error> {
        self.controller.class(self.id, setup, data)
    }

    fn clear_halt(&mut self, pipe: Pipe) -> Result<(), Error> {
        self.controller.clear_pipe(self.id, pipe)
    }
}
