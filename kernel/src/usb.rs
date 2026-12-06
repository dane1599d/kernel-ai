//! USB keyboards, mice and tablets on xHCI controllers, through the host-tested
//! `xhci` crate. A controller with MSI-X polls its event ring when its interrupt
//! arrives (ADR 0007 section 4); one without is polled by the boot CPU from its
//! timer tick. Keys become PS/2 set 1
//! scancodes in the i8042 ring, so the keyboard path cannot tell them apart;
//! pointer reports go to `pointer`'s event queue.

use crate::devhost::KernelHost;
use crate::{hpet, i8042, keyboard, log, percpu, pointer};
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use devkit::Host;
use spin::Mutex;
use xhci::host::HostHal;
use xhci::{Controller, DeviceKind, Hal, Input, PortReport};

pub mod hotplug;

/// An xHCI controller the PCI probe found, with its BAR0 assigned by firmware.
pub struct Function {
    /// Where it sits on the bus, for log lines.
    pub name: String,
    pub bar: u64,
    pub bar_len: u64,
    /// Its MSI-X vector, delivered to the boot CPU; `None` to be polled.
    pub vector: Option<u8>,
}

/// BAR0 bytes mapped at most: registers, runtime and doorbells of every
/// controller seen so far fit in 64 KiB.
const BAR_MAP_BYTES: u64 = 64 * 1024;

/// The controller's driver, on the kernel's `devkit` host.
type KernelHal = HostHal<KernelHost>;

/// The running controllers, and whether each takes its MSI-X interrupt.
static CONTROLLERS: Mutex<Vec<(Controller<KernelHal>, bool)>> = Mutex::new(Vec::new());
/// Set once the controllers are running, so the tick polls them.
static READY: AtomicBool = AtomicBool::new(false);
/// What was attached at boot, and what came since, for the self-test.
static KEYBOARDS: AtomicU64 = AtomicU64::new(0);
static POINTERS: AtomicU64 = AtomicU64::new(0);
static KEYS: AtomicU64 = AtomicU64::new(0);
/// MSI-X interrupts taken, for the self-test.
static INTERRUPTS: AtomicU64 = AtomicU64::new(0);

/// Brings up each controller and the devices on its root ports. A controller
/// that fails is logged, and the kernel runs on without it.
pub fn init(functions: Vec<Function>) {
    let mut running = Vec::new();
    for function in functions {
        match start(&function) {
            Ok(controller) => running.push((controller, function.vector.is_some())),
            Err(message) => log!("usb: {} at {}", message, function.name),
        }
    }
    if running.is_empty() {
        return;
    }
    *CONTROLLERS.lock() = running;
    READY.store(true, Ordering::Release);
    // Only with a controller running: a boot without one keeps its threads.
    hotplug::start();
    // An interrupt that came while the controllers started found nothing to
    // poll and left IMAN.IP set, which holds back every later one: poll once.
    let waiter = x86_64::instructions::interrupts::without_interrupts(|| poll(true));
    if let Some(tid) = waiter {
        x86_64::instructions::interrupts::without_interrupts(|| crate::threads::wake(tid));
    }
}

fn start(function: &Function) -> Result<Controller<KernelHal>, &'static str> {
    let mapped = function.bar_len.min(BAR_MAP_BYTES);
    let mut host = KernelHost::new((function.bar, function.bar_len), function.vector);
    let regs = host
        .mmio(0, 0, mapped)
        .map_err(|_| "BAR0 cannot be mapped")?;
    let hal = KernelHal::new(host, regs, function.vector.is_some());
    let caps = xhci::regs::Capabilities::parse(|offset| hal.read32(offset));
    if caps.span() > hal.mapped() {
        return Err("the registers lie past BAR0");
    }
    let mut controller = Controller::start(hal).map_err(xhci::Error::text)?;
    log!(
        "usb: xHCI {}.{:02x} at {}, {} ports, {} slots, {}",
        caps.version >> 8,
        caps.version & 0xFF,
        function.name,
        caps.max_ports,
        caps.max_slots,
        match function.vector {
            Some(vector) => alloc::format!("interrupts on MSI-X vector {vector:#x}"),
            None => String::from("polled from the timer"),
        }
    );
    controller.enumerate(log_report);
    Ok(controller)
}

/// Logs what was set up on a port, at boot or plugged in later, and counts its
/// keyboards and pointers.
fn log_report(report: PortReport) {
    match report.outcome {
        Ok(device) => {
            if let Some(ports) = device.hub_ports {
                log!(
                    "usb: port {}: hub {:04x}:{:04x} of {ports} ports, {}",
                    report.place(),
                    device.vendor,
                    device.product,
                    xhci::regs::speed::name(device.speed)
                );
            }
            for kind in device.kinds.iter().flatten() {
                let count = match kind {
                    DeviceKind::Keyboard => &KEYBOARDS,
                    DeviceKind::Mouse | DeviceKind::Tablet => &POINTERS,
                };
                count.fetch_add(1, Ordering::Relaxed);
                log!(
                    "usb: port {}: {} {:04x}:{:04x}, {}",
                    report.place(),
                    kind.name(),
                    device.vendor,
                    device.product,
                    xhci::regs::speed::name(device.speed)
                );
            }
            if device.hub_ports.is_none() && device.kinds.iter().all(Option::is_none) {
                log!(
                    "usb: port {}: {:04x}:{:04x} has no keyboard or pointer",
                    report.place(),
                    device.vendor,
                    device.product
                );
            }
        }
        Err(error) => log!("usb: port {}: {}", report.place(), error.text()),
    }
}

/// Called from the timer interrupt: the boot CPU, which also takes IRQ1, polls
/// the controllers without MSI-X. Returns a thread to wake once the interrupt is
/// acknowledged.
pub fn on_tick() -> Option<usize> {
    if percpu::index() != 0 {
        return None;
    }
    poll(false)
}

/// The MSI-X handler (`irq`) of every controller that has one.
pub fn on_interrupt() -> Option<usize> {
    INTERRUPTS.fetch_add(1, Ordering::Relaxed);
    poll(true)
}

// A USB key with no set 1 code goes in as kabi's `UNMAPPED`, which decodes
// to nothing but still breaks a Super tap.
const _: () = assert!(xhci::hid::UNMAPPED == kabi::input::UNMAPPED);

/// Polls the controllers that take interrupts (`interrupts`) or the others.
fn poll(interrupts: bool) -> Option<usize> {
    if !READY.load(Ordering::Acquire) {
        return None;
    }
    let mut controllers = CONTROLLERS.try_lock()?;
    let mut bytes = [0u8; 64];
    let mut len = 0;
    let mut woke = None;
    let mut changed = false;
    let mine = controllers
        .iter_mut()
        .filter(|(_, on_irq)| *on_irq == interrupts);
    for (controller, _) in mine {
        controller.poll(|input| match input {
            Input::Key { usage, pressed } => {
                if let Some(code) = xhci::hid::set1(usage, pressed)
                    && len + code.bytes().len() <= bytes.len()
                {
                    bytes[len..len + code.bytes().len()].copy_from_slice(code.bytes());
                    len += code.bytes().len();
                    KEYS.fetch_add(1, Ordering::Relaxed);
                }
            }
            Input::Pointer { report, .. } => {
                // Keys read before the report go in first, in the order they
                // came: a click after a Super press breaks its tap
                // (`kabi::input::Set1::break_tap`), and not the reverse.
                if len > 0 {
                    woke = i8042::inject(&bytes[..len]).or(woke);
                    len = 0;
                }
                pointer::push(pointer_event(report));
            }
        });
        changed |= controller.ports_changed();
    }
    drop(controllers);
    if changed {
        hotplug::changed();
    }
    if len == 0 {
        return woke;
    }
    i8042::inject(&bytes[..len]).or(woke)
}

fn pointer_event(report: xhci::hid::Pointer) -> pointer::Event {
    let (source, motion) = match report.range {
        Some((x_max, y_max)) => (
            pointer::Source::UsbTablet,
            pointer::Motion::Absolute {
                x: report.x.max(0) as u32,
                y: report.y.max(0) as u32,
                x_max,
                y_max,
            },
        ),
        None => (
            pointer::Source::UsbMouse,
            pointer::Motion::Relative {
                dx: report.x,
                dy: report.y,
            },
        ),
    };
    pointer::Event {
        source,
        motion,
        buttons: report.buttons,
        // HID's wheel is positive away from the person; the event's, toward.
        wheel: report.wheel.saturating_neg(),
    }
}

/// P7 self-test: the harness types "kai" and Enter on the USB keyboard, then
/// moves the USB pointer and clicks. Each pointer event is logged; the test
/// passes once the line came over USB and the left button went down.
pub fn self_test() -> Result<(), &'static str> {
    const TIMEOUT_NS: u64 = 60_000_000_000;
    if KEYBOARDS.load(Ordering::Relaxed) == 0 {
        return Err("usb: no USB keyboard was set up");
    }
    if POINTERS.load(Ordering::Relaxed) == 0 {
        return Err("usb: no USB mouse or tablet was set up");
    }
    log!("usb: ready for keys (\"kai\" and Enter, then a pointer move and a click)");
    let start = hpet::nanos();
    let mut decoder = keyboard::Decoder::new();
    let mut line = String::new();
    let (mut typed, mut clicked) = (false, false);
    while !(typed && clicked) {
        while let Some(key) = decoder.next_key() {
            match key {
                termcore::keys::Key::Enter if line == "kai" => typed = true,
                termcore::keys::Key::Enter => line.clear(),
                termcore::keys::Key::Char(ch) => line.push(ch),
                _ => {}
            }
        }
        while let Some(event) = pointer::next_event() {
            if event.source == pointer::Source::Ps2 {
                continue;
            }
            let motion = match event.motion {
                pointer::Motion::Relative { dx, dy } => alloc::format!("moved {dx} {dy}"),
                pointer::Motion::Absolute { x, y, x_max, y_max } => {
                    alloc::format!("at {x} {y} of {x_max} {y_max}")
                }
            };
            let wheel = match event.wheel {
                0 => alloc::string::String::new(),
                detents => alloc::format!(", wheel {detents}"),
            };
            log!(
                "usb: {} {motion}, buttons {}{wheel}",
                event.source.name(),
                event.buttons
            );
            clicked |= event.buttons & 1 != 0;
        }
        if hpet::nanos() - start > TIMEOUT_NS {
            return Err("usb: the line and a click did not both arrive within 60 s");
        }
        x86_64::instructions::interrupts::enable_and_hlt();
    }
    let keys = KEYS.load(Ordering::Relaxed);
    // k, a, i and Enter, each down and up.
    if keys < 8 {
        return Err("usb: the line came from another keyboard, not over USB");
    }
    log!("usb: received \"kai\" over USB ({keys} key changes) and a left click");
    let taken = INTERRUPTS.load(Ordering::Relaxed);
    let on_irq = CONTROLLERS.lock().iter().any(|(_, on_irq)| *on_irq);
    if on_irq && taken == 0 {
        return Err("usb: the controller has MSI-X but took no interrupt");
    }
    log!(
        "usb: {taken} MSI-X interrupts, {} stray vectors",
        crate::irq::stray()
    );
    pointer::show();
    Ok(())
}
