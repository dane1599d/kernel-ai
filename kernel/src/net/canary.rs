//! `iommu=on`'s canary (spike S07-2's bad DMA, ported; `iommu-canary` on
//! the command line, `test=net-static` only). The virtio domain is
//! identity-mapped, so pings and DNS through it pass just as well when the
//! card was never confined at all (dma-remap lost, an entry not taken):
//! only DMA the domain does not map tells the two apart.
//!
//! The next receive descriptor the card will fill is pointed at a canary
//! page the domain does not map, in the descriptor table the card reads
//! only, and a ping brings a frame in. The card's write must log an
//! IO_PAGE_FAULT from the card's requester ID and leave the canary as it
//! was. QEMU logs the fault's address and domain as 0, so the event is
//! matched on the device alone. The card is then dropped: reset, its bus
//! mastering off ([`crate::virtio::split::SplitTransport`]'s drop), and
//! every event logged meanwhile must be the card's fault; after that the
//! IOMMU must log nothing more.

use super::{NET, ping};
use crate::iommu::domain;
use crate::{hpet, log, memory, threads};
use alloc::vec::Vec;
use amdvi::event::Event;
use core::net::Ipv4Addr;

/// The canary's every byte.
const CANARY: u8 = 0xc5;
/// The gateway, whose echo reply is a frame the card writes.
const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);
/// How long the fault's event is waited for.
const FAULT_NS: u64 = 1_000_000_000;
/// How long the log is left after the card is dropped, before the last drain.
const SETTLE_MS: u64 = 100;

/// Whether the command line asks for the canary.
pub fn asked() -> bool {
    crate::cmdline()
        .split_whitespace()
        .any(|word| word == "iommu-canary")
}

/// The canary, after `net-static`'s checks: the card is gone after it.
pub fn run() -> Result<(), &'static str> {
    if !domain::on() {
        return Err("iommu-canary: no unit kept for the virtio domain");
    }
    let canary =
        memory::with(|m| m.allocate_contiguous(1)).ok_or("iommu-canary: no canary page")?;
    let virt = (memory::hhdm() + canary) as *mut u8;
    // SAFETY: the frame was just allocated and is in the direct map; it is
    // never freed, so the card's write, had it gone through, hits nothing.
    unsafe { core::ptr::write_bytes(virt, CANARY, 4096) };
    // How many bytes differ from the canary's: read volatile, as the card
    // may have written them behind the compiler's back.
    let changed = || {
        (0..4096)
            // SAFETY: inside the canary's frame, as above.
            .filter(|&at| unsafe { virt.add(at).read_volatile() } != CANARY)
            .count()
    };
    if domain::mapped(canary) {
        return Err("iommu-canary: the canary is mapped in the virtio domain");
    }
    let (requester, head) = {
        let mut guard = NET.lock();
        let net = guard.as_mut().ok_or("iommu-canary: no network card")?;
        (
            net.device.requester(),
            net.device.redirect_next_receive(canary),
        )
    };
    let head = head.ok_or("iommu-canary: no receive descriptor to point at the canary")?;
    let card = bdf(requester);
    log!(
        "iommu-canary: {card}'s receive descriptor {head} points at the unmapped canary at {canary:#x}"
    );
    // The reply is never read: the card's write of it faults.
    if let Err(why) = ping::ping(GATEWAY, 1, |_, _| {}, || false) {
        log!("iommu-canary: the ping did not go out: {why}");
    }
    let mut seen = Vec::new();
    let started = hpet::nanos();
    while !seen.iter().any(|e| faulted(e, requester)) {
        if hpet::nanos() - started > FAULT_NS {
            log!(
                "iommu-canary: events while waiting for the fault: {seen:?}; {} canary byte(s) changed",
                changed()
            );
            return Err("iommu-canary: no IO_PAGE_FAULT from the card within 1 s");
        }
        threads::sleep_ms(5);
        seen.extend(domain::events()?);
    }
    // The card goes: its transport's drop resets it and turns its bus
    // mastering off before its rings are released.
    let net = NET.lock().take();
    drop(net);
    threads::sleep_ms(SETTLE_MS);
    seen.extend(domain::events()?);
    if !seen.iter().all(|e| faulted(e, requester)) {
        log!("iommu-canary: the IOMMU logged {seen:?}");
        return Err("iommu-canary: an event other than the card's IO_PAGE_FAULT");
    }
    log!(
        "iommu-canary: IO_PAGE_FAULT from {card} at the canary ({} event(s), all the card's)",
        seen.len()
    );
    let bytes = changed();
    if bytes != 0 {
        log!("iommu-canary: {bytes} canary byte(s) changed");
        return Err("iommu-canary: the canary page changed");
    }
    log!("iommu-canary: the canary page is intact");
    threads::sleep_ms(SETTLE_MS);
    let more = domain::events()?;
    if !more.is_empty() {
        log!("iommu-canary: after the card was dropped, the IOMMU logged {more:?}");
        return Err("iommu-canary: the IOMMU logged events after the card was dropped");
    }
    log!("iommu-canary: with the card dropped, the IOMMU logged no event more");
    Ok(())
}

/// Whether `event` is an IO_PAGE_FAULT from `requester`: on the device ID
/// alone, as QEMU logs the address and the domain as 0.
fn faulted(event: &Event, requester: u16) -> bool {
    matches!(event, Event::IoPageFault { device, .. } if *device == requester)
}

/// `requester` as bus:device.function.
fn bdf(requester: u16) -> alloc::string::String {
    alloc::format!(
        "{:02x}:{:02x}.{}",
        requester >> 8,
        requester >> 3 & 0x1f,
        requester & 7
    )
}
