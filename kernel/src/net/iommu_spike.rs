//! Spike S07-2's bad DMA (ADR 0007, "Spikes that settle it"): with the card
//! confined by `iommu=spike`, the next receive descriptor it will fill is
//! pointed at a canary page, whose physical address is an IOVA its domain
//! does not map, and a ping to the gateway brings a frame in. The card's
//! write must log an IO_PAGE_FAULT for that address and leave the canary
//! as it was; the kernel then stops the card and carries on.
//!
//! Only the descriptor table the card reads is changed: the driver keeps its
//! own copy of each descriptor, so nothing it frees or copies back moves.

use super::{NET, ping};
use crate::{log, memory, virtio};
use core::net::Ipv4Addr;

/// The canary's every byte.
const CANARY: u8 = 0xc5;
/// The gateway, whose echo reply is the frame the card writes.
const GATEWAY: Ipv4Addr = Ipv4Addr::new(10, 0, 2, 2);

/// `test=net-static` with `iommu=spike`, after its pings: the bad DMA.
pub fn probe() -> Result<(), &'static str> {
    let canary = memory::with(|m| m.allocate_contiguous(1)).ok_or("iommu-spike: no canary page")?;
    let virt = (memory::hhdm() + canary) as *mut u8;
    // SAFETY: the frame was just allocated and is in the direct map; it is
    // never freed.
    let page = unsafe {
        core::ptr::write_bytes(virt, CANARY, 4096);
        core::slice::from_raw_parts(virt, 4096)
    };
    if virtio::iommu::mapped(canary) {
        return Err("iommu-spike: the canary is mapped in the card's domain");
    }
    let (head, before) = {
        let mut guard = NET.lock();
        let net = guard.as_mut().ok_or("iommu-spike: no network card")?;
        let before = net.device.receive_used();
        (net.device.redirect_next_receive(canary), before)
    };
    let head = head.ok_or("iommu-spike: no receive descriptor to point at the canary")?;
    log!("iommu-spike: receive descriptor {head} points at the canary at {canary:#x}; pinging in");
    // The reply never comes back: the card's write to the canary faults.
    let _ = ping::ping(GATEWAY, 1, |_, _| {}, || false);
    let fault = virtio::iommu::fault_for(canary);
    let mut net = NET.lock().take().ok_or("iommu-spike: no network card")?;
    // Which of the three it was, if no fault came: the card never used the
    // descriptor (the used index stayed), the IOMMU dropped the write
    // silently (it moved, the canary held), or the write went through (the
    // canary changed: the card is not confined).
    let after = net.device.receive_used();
    let changed = page.iter().filter(|&&b| b != CANARY).count();
    log!(
        "iommu-spike: receive used index {before:?} before the ping, {after:?} after; {changed} canary byte(s) changed; {}",
        virtio::iommu::spike_state()
    );
    net.device.reset();
    // The rings and buffers stay allocated: the card is reset, and the spike
    // does not unmap and invalidate before freeing them.
    core::mem::forget(net);
    let events = fault?;
    log!(
        "iommu-spike: IO_PAGE_FAULT at the canary logged ({} event(s): {events:?})",
        events.len()
    );
    if page.iter().any(|&b| b != CANARY) {
        return Err("iommu-spike: the canary page changed");
    }
    log!("iommu-spike: the canary page is intact");
    log!("iommu-spike: the card is reset and its driver gone; the kernel carries on");
    Ok(())
}
