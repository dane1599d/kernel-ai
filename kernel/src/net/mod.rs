//! Networking: a virtio-net card under smoltcp, set up by DHCP (or a static
//! address, see `setup`), with a DNS resolver (`resolve`), ICMP echo (`ping`), and
//! a one-request-per-connection HTTP exchange used by the LLM client.
//!
//! Every user of the interface polls it through [`Net::poll`], which also hands
//! the DHCP client's news to `setup`, so a lease is never missed whoever polled.
//! Between those, the `net` thread polls it on its own. With MSI-X, received
//! frames wake that thread and every waiter (`wake`); without it, waiters poll
//! at fixed gaps.

pub mod dest;
mod device;
pub mod iommu_spike;
pub mod ping;
pub mod resolve;
pub mod setup;
pub mod stream;
mod virtio_net;
mod wake;

pub use wake::on_interrupt;

use crate::virtio::hal::KernelHal;
use crate::virtio::split::SplitTransport;
use crate::{hpet, log, threads};
use alloc::vec;
use alloc::vec::Vec;
use core::net::Ipv4Addr;
use core::sync::atomic::{AtomicU16, AtomicU64, Ordering};
use device::NicDevice;
use smoltcp::iface::{Config, Interface, SocketSet, SocketStorage};
use smoltcp::socket::{Socket, tcp};
use smoltcp::time::{Duration, Instant};
use smoltcp::wire::{EthernetAddress, HardwareAddress, IpAddress};
use spin::Mutex;

const RX_BUFFER: usize = 64 * 1024;
const TX_BUFFER: usize = 16 * 1024;
/// Longest wait between polls: without interrupts this bounds how late a frame is seen.
const MAX_POLL_GAP_MS: u64 = 2;
/// The receive queue, the one given an interrupt.
pub const RECEIVE_QUEUE: u16 = 0;
const FIRST_EPHEMERAL_PORT: u16 = netcore::ephemeral::FIRST;
/// Receive and transmit queue depth: a power of two, at most QEMU's 256. A deep
/// receive queue, refilled in batches, lets the host deliver frames without a
/// kick for each one (spike P5-S2).
const QUEUE_SIZE: usize = 256;
/// Per-packet buffer: at least 1526 bytes and a multiple of 8.
const BUFFER_LEN: usize = 2048;
const _: () = assert!(BUFFER_LEN as u64 <= mm::bounce::SLOT_BYTES);

type Nic = virtio_net::VirtioNet<KernelHal, SplitTransport, QUEUE_SIZE>;

struct Net {
    device: NicDevice,
    iface: Interface,
    sockets: SocketSet<'static>,
    setup: setup::Setup,
}

// SAFETY: the network state is only ever used under the NET mutex, by one thread at
// a time; nothing in it is tied to a particular CPU.
unsafe impl Send for Net {}

impl Net {
    /// Moves frames both ways and applies whatever the DHCP client learned.
    fn poll(&mut self) {
        POLLS.fetch_add(1, Ordering::Relaxed);
        self.iface.poll(now(), &mut self.device, &mut self.sockets);
        self.device.refill();
        self.setup
            .after_poll(&mut self.iface, &mut self.sockets, hpet::nanos());
        stream::reap(self);
    }
}

static NET: Mutex<Option<Net>> = Mutex::new(None);
/// Interface polls since boot.
static POLLS: AtomicU64 = AtomicU64::new(0);
static NEXT_PORT: AtomicU16 = AtomicU16::new(FIRST_EPHEMERAL_PORT);

fn now() -> Instant {
    Instant::from_millis((hpet::nanos() / 1_000_000) as i64)
}

/// Brings up the network card the PCI probe found, polled, and starts setting up
/// its address the way the command line said (see [`setup::configure`]).
pub fn init(transport: SplitTransport) -> Result<(), &'static str> {
    // Every receive buffer and every frame in flight is bounced, one buffer to a
    // request: a slot for each descriptor of both queues (P6 G66).
    let slots =
        crate::virtio::hal::add_slots(2 * mm::bounce::queue_slots(QUEUE_SIZE as u64, 1, false))
            .map_err(|_| "net: no bounce slots for the card's queues")?;
    match start(transport) {
        Ok(()) => {
            slots.keep();
            Ok(())
        }
        Err(error) => {
            // Slots a receive buffer still holds stay (`give_back`).
            crate::virtio::hal::give_back(slots);
            Err(error)
        }
    }
}

/// [`init`], once the card's bounce slots are set aside.
fn start(mut transport: SplitTransport) -> Result<(), &'static str> {
    // Spike S07-2: with iommu=spike, the card's DMA goes through its own
    // IOMMU domain, ACCESS_PLATFORM negotiated.
    if transport.confine()? {
        log!("net: the card's DMA is confined by the IOMMU (ACCESS_PLATFORM)");
    }
    let mut nic = Nic::new(transport).map_err(|_| "net: virtio-net setup failed")?;
    let interrupts = nic.transport().routed();
    if interrupts {
        nic.receive_interrupts();
        wake::enable();
    } else {
        nic.disable_interrupts();
    }
    let mut device = NicDevice::new(nic);
    let mac = device.mac();
    let mut config = Config::new(HardwareAddress::Ethernet(EthernetAddress(mac)));
    // Initial TCP sequence numbers must differ between boots.
    config.random_seed = hpet::nanos()
        ^ u64::from_le_bytes([mac[0], mac[1], mac[2], mac[3], mac[4], mac[5], 0x4B, 0x41]);
    let mut iface = Interface::new(config, &mut device, now());
    // Ports start at a boot-dependent place, so a new boot does not reuse a flow
    // the host may still remember from the previous one.
    NEXT_PORT.store(
        FIRST_EPHEMERAL_PORT + (hpet::nanos() % 8192) as u16,
        Ordering::Relaxed,
    );
    let mut sockets = SocketSet::new(Vec::<SocketStorage<'static>>::new());
    let setup = setup::Setup::start(&mut iface, &mut sockets, hpet::nanos())?;
    log!(
        "net: card up, MAC {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}, {}; {}",
        mac[0],
        mac[1],
        mac[2],
        mac[3],
        mac[4],
        mac[5],
        if interrupts {
            "receive interrupts"
        } else {
            "polled"
        },
        setup.describe_start()
    );
    *NET.lock() = Some(Net {
        device,
        iface,
        sockets,
        setup,
    });
    threads::spawn("net", setup::run, 0)?;
    Ok(())
}

pub fn is_up() -> bool {
    NET.lock().is_some()
}

/// The next ephemeral port no socket in `sockets` holds (bug hunt 5's
/// H5-19, [`netcore::ephemeral`]): the counter comes round every 16384, and
/// a live stream's port would give a new connect to the same server that
/// stream's four-tuple. Taken with `NET` held, and the socket given it is in
/// the set before `NET` is let go, so no two take one port. None when every
/// port is held.
fn next_port(sockets: &SocketSet<'_>) -> Option<u16> {
    netcore::ephemeral::next_free(
        || NEXT_PORT.fetch_add(1, Ordering::Relaxed),
        |port| {
            sockets
                .iter()
                .any(|(_, socket)| held_port(socket) == Some(port))
        },
    )
}

/// The local port `socket` holds, if any: a TCP socket's from its connect
/// on, a close still going out included, and a bound UDP socket's.
fn held_port(socket: &Socket<'_>) -> Option<u16> {
    match socket {
        Socket::Tcp(socket) => socket.local_endpoint().map(|end| end.port),
        Socket::Udp(socket) => Some(socket.endpoint().port),
        _ => None,
    }
}

/// Polls until the interface has an address, the deadline passes, or `cancel()`
/// says the caller is gone. Must be called from a thread.
fn wait_for_address(deadline_ns: u64, cancel: &impl Fn() -> bool) -> Result<(), &'static str> {
    loop {
        {
            let mut guard = NET.lock();
            let net = guard.as_mut().ok_or("net: no network card")?;
            net.poll();
            if net.setup.status().address.is_some() {
                return Ok(());
            }
        }
        if cancel() {
            return Err("net: cancelled");
        }
        if hpet::nanos() > deadline_ns {
            return Err("net: no address yet");
        }
        threads::sleep_ms(setup::UNCONFIGURED_POLL_MS);
    }
}

/// Sends `request` to `server`, then reads until the server closes the connection,
/// `max_response` bytes have arrived, `timeout_ms` passes, or `cancel()` says the
/// caller is gone. Parsing what came back is the caller's business. Must be called
/// from a thread (it sleeps between polls). Waits for an address first, within the
/// same time.
pub fn exchange(
    server: (Ipv4Addr, u16),
    request: &[u8],
    timeout_ms: u64,
    max_response: usize,
    cancel: impl Fn() -> bool,
) -> Result<Vec<u8>, &'static str> {
    let deadline = hpet::nanos().saturating_add(timeout_ms.saturating_mul(1_000_000));
    wait_for_address(deadline, &cancel).map_err(|error| match error {
        "net: no address yet" => "net: request timed out",
        other => other,
    })?;
    let handle = {
        let mut guard = NET.lock();
        let net = guard.as_mut().ok_or("net: no network card")?;
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0u8; RX_BUFFER]),
            tcp::SocketBuffer::new(vec![0u8; TX_BUFFER]),
        );
        socket.set_timeout(Some(Duration::from_millis(timeout_ms)));
        socket.set_nagle_enabled(false);
        let local = next_port(&net.sockets).ok_or("net: no free port")?;
        socket
            .connect(
                net.iface.context(),
                (IpAddress::Ipv4(server.0), server.1),
                local,
            )
            .map_err(|_| "net: cannot start the connection")?;
        net.sockets.add(socket)
    };
    let mut sent = 0;
    let mut response = Vec::new();
    let mut connected = false;
    let mut chunk = [0u8; 2048];
    let result = loop {
        let ticket = wake::ticket();
        let mut guard = NET.lock();
        let net = guard.as_mut().ok_or("net: no network card")?;
        net.poll();
        let socket = net.sockets.get_mut::<tcp::Socket>(handle);
        if matches!(
            socket.state(),
            tcp::State::Established | tcp::State::CloseWait
        ) {
            connected = true;
        }
        let mut queued = false;
        if socket.can_send() && sent < request.len() {
            let taken = socket.send_slice(&request[sent..]).unwrap_or(0);
            sent += taken;
            queued = taken > 0;
        }
        let mut failed = None;
        while socket.can_recv() && response.len() < max_response {
            let room = (max_response - response.len()).min(chunk.len());
            match socket.recv_slice(&mut chunk[..room]) {
                Ok(n) if response.try_reserve(n).is_ok() => response.extend_from_slice(&chunk[..n]),
                Ok(_) => {
                    failed = Some("net: out of memory");
                    break;
                }
                Err(_) => break,
            }
        }
        if let Some(error) = failed {
            break Err(error);
        }
        // A close ends the exchange even with nothing received: no more data can come.
        let closed = connected && !socket.may_recv();
        if closed || response.len() >= max_response {
            break Ok(());
        }
        if matches!(socket.state(), tcp::State::Closed | tcp::State::TimeWait) {
            break if connected {
                Ok(())
            } else {
                Err("net: connection refused or timed out")
            };
        }
        if cancel() {
            break Err("net: cancelled");
        }
        if hpet::nanos() > deadline {
            break Err("net: request timed out");
        }
        if queued {
            // What was just queued leaves now: the wait below may be the
            // whole fallback when nothing comes back first.
            net.poll();
        }
        drop(guard);
        wake::wait(ticket, MAX_POLL_GAP_MS);
    };
    // Close politely if the exchange finished, abort otherwise, and flush that out.
    if let Some(net) = NET.lock().as_mut() {
        let socket = net.sockets.get_mut::<tcp::Socket>(handle);
        if result.is_ok() {
            socket.close();
        } else {
            socket.abort();
        }
        net.poll();
        net.sockets.remove(handle);
    }
    result.map(|()| response)
}

/// The error a system call reports for an [`exchange`] or a resolve that failed.
pub fn error_code(error: &str) -> kabi::Error {
    match error {
        "net: request timed out" | "dns: timed out" => kabi::Error::TimedOut,
        "net: out of memory" => kabi::Error::NoMemory,
        "dns: no such host" | "dns: the host has no IPv4 address" => kabi::Error::NotFound,
        "dns: no DNS server known" | "net: no network card" => kabi::Error::Unavailable,
        _ if error.starts_with("dns: host name") || error == "dns: empty host name" => {
            kabi::Error::Invalid
        }
        _ => kabi::Error::Network,
    }
}

/// `IPv4:PORT` from the kernel command line, such as `llm=` and `build=`.
pub fn parse_endpoint(text: &str) -> Option<(Ipv4Addr, u16)> {
    let (host, port) = text.rsplit_once(':')?;
    Some((host.parse().ok()?, port.parse().ok().filter(|&p| p > 0)?))
}

/// Frames the card received, and its kicks for receive buffers and for frames
/// to send, since boot.
pub fn card_counts() -> (u64, u64, u64) {
    let (rx, tx) = virtio_net::kicks();
    (device::received(), rx, tx)
}

/// Interface polls since boot, by every caller.
pub fn polls() -> u64 {
    POLLS.load(Ordering::Relaxed)
}

/// Stops (`true`) or starts again giving the card receive buffers back after
/// each poll: for `test=net-throughput`'s dry-ring check only
/// ([`device`]'s `WITHHOLD`).
pub(crate) fn withhold_receive_buffers(on: bool) {
    device::withhold(on);
}

/// How many receive buffers the card holds, and whether it took EVENT_IDX;
/// None before the card is up.
pub(crate) fn card_ring() -> Option<(usize, bool)> {
    let guard = NET.lock();
    let net = guard.as_ref()?;
    Some((net.device.held(), net.device.event_idx()))
}

/// Receive interrupts taken so far; None when the card is polled.
pub fn interrupts_taken() -> Option<u64> {
    wake::is_on().then(wake::taken)
}

/// Sleeps until frames may have come for a waiter holding `ticket`, or
/// `gap_ms` when the card is polled.
pub(crate) fn wait_for_frames(ticket: wake::Ticket, gap_ms: u64) {
    wake::wait(ticket, gap_ms);
}

pub(crate) fn frames_ticket() -> wake::Ticket {
    wake::ticket()
}

/// The network's current setup, for `:net` and the tests.
pub fn status() -> Option<setup::Status> {
    NET.lock().as_ref().map(|net| net.setup.status())
}

/// Moves the port counter so the next port drawn is `port`: `test=net-stream`
/// checks with it that a port in use is skipped (bug hunt 5's H5-19).
pub(crate) fn draw_next(port: u16) {
    NEXT_PORT.store(port, Ordering::Relaxed);
}
