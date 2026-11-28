//! Spike S07-2's bad DMA (ADR 0007, "Spikes that settle it"): with the card
//! confined by `iommu=spike`, a frame to send is pointed at a canary page
//! that is in no mapping of its domain. Its read must log an IO_PAGE_FAULT
//! for that address and leave the canary as it was; the kernel then stops
//! the card and carries on.
//!
//! The canary lies in the direct map, so the HAL hands it to the card in
//! place, at its physical address, which is an IOVA the domain does not map.

use super::NET;
use crate::{log, memory, virtio};

/// The canary's every byte.
const CANARY: u8 = 0xc5;
/// Bytes of it sent: the 12-byte header and a minimum frame.
const SENT: usize = super::virtio_net::HEADER + 60;

/// `test=net-static` with `iommu=spike`, after its pings: the bad DMA.
pub fn probe() -> Result<(), &'static str> {
    let canary = memory::with(|m| m.allocate_contiguous(1)).ok_or("iommu-spike: no canary page")?;
    let virt = (memory::hhdm() + canary) as *mut u8;
    // SAFETY: the frame was just allocated and is in the direct map; it is
    // never freed, since the card is reset, not drained.
    let page = unsafe {
        core::ptr::write_bytes(virt, CANARY, 4096);
        core::slice::from_raw_parts(virt, 4096)
    };
    if virtio::iommu::mapped(canary) {
        return Err("iommu-spike: the canary is mapped in the card's domain");
    }
    // The driver stops first: no poll may reclaim the probe frame.
    let mut net = NET.lock().take().ok_or("iommu-spike: no network card")?;
    log!("iommu-spike: the driver is stopped; sending a frame from the canary at {canary:#x}");
    // SAFETY: the canary is never freed.
    unsafe { net.device.probe_transmit(&page[..SENT]) }?;
    let fault = virtio::iommu::fault_for(canary);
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
