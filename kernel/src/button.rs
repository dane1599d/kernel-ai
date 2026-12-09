//! The ACPI fixed power button (plan 6 H-2), from the FADT's PM1 event blocks
//! and SCI ([`acpitables::fadt::FixedButton`]). The SCI goes through the I/O
//! APIC as the MADT routes it (level and active low unless an override says
//! otherwise), and of the PM1 events only PWRBTN_EN is enabled. A press
//! starts the power-off POWER_OFF takes ([`crate::slots::power_off_when_set`],
//! the NVMe controllers shut down first), once nothing is half written.
//!
//! The handler only reads the registers, writes back PWRBTN_STS and decides
//! ([`acpitables::pm1::Sci`]); a thread logs and turns the machine off. An
//! SCI that keeps coming with nothing to clear is masked at the I/O APIC and
//! reported once. A hardware-reduced machine or a control-method button has no
//! fixed button: that one needs AML, which comes later. ACPI mode (SCI_EN) is
//! not entered here: where the firmware still owns the PM1 events, it handles
//! a press itself.

use crate::port::{inw, outw};
use crate::{apic, hpet, irq, log, threads};
use acpitables::Platform;
use acpitables::fadt::{Button, FixedButton, NoButton};
use acpitables::pm1::{self, Events, STORM_LIMIT, Sci};
use core::sync::atomic::{AtomicBool, Ordering};
use spin::{Mutex, Once};

/// How long a press waits for a boot record write or an `fs` call to finish
/// before the machine goes off regardless.
const SETTLE_WAIT_NS: u64 = 10_000_000_000;

/// The handler's state; only the handler takes it, with interrupts off.
static SCI: Mutex<Sci> = Mutex::new(Sci::new());
static EVENTS: Once<Events> = Once::new();
static PIN: Once<apic::Pin> = Once::new();
/// The thread that turns the machine off.
static WAITER: Once<usize> = Once::new();
static PRESSED: AtomicBool = AtomicBool::new(false);
static STORMED: AtomicBool = AtomicBool::new(false);

/// Sets the button up if the FADT has a fixed one, else says why not; once,
/// at boot, after the threads start.
pub fn init(platform: &Platform) {
    let button = match platform.power_button {
        Button::Fixed(button) => button,
        Button::None(why) => {
            log!("acpi: no fixed power button: {}", reason(why));
            return;
        }
        Button::NoFadt => {
            log!("acpi: no FADT, so no fixed power button");
            return;
        }
    };
    if let Err(why) = start(platform, button) {
        log!(
            "acpi: the power button on SCI {} is not used: {why}",
            button.sci
        );
    }
}

fn reason(why: NoButton) -> &'static str {
    match why {
        NoButton::HardwareReduced => "the machine is hardware-reduced ACPI",
        NoButton::ControlMethod => "it is a control-method device (AML)",
        NoButton::NoEventBlock => "the FADT names no PM1 event block",
        NoButton::NotIo => "a PM1 event block is outside I/O space",
        NoButton::BadLength(_) => "PM1_EVT_LEN is under 4 or odd",
        NoButton::NoSci => "SCI_INT is 0",
    }
}

fn start(platform: &Platform, button: FixedButton) -> Result<(), &'static str> {
    let events = *EVENTS.call_once(|| button.events);
    // Nothing of PM1's raises the SCI while it is routed, and a press from
    // before the boot is not one now.
    for block in events.blocks() {
        let enable = read(events.enable(block));
        write(events.enable(block), enable & pm1::PCIEXP_WAKE_DIS);
        write(Events::status(block), pm1::PWRBTN_STS);
    }
    let vector = irq::allocate(on_sci).ok_or("no free interrupt vector")?;
    let route = platform.sci_route(button.sci);
    let pin = apic::route_checked(platform, route, vector, apic::local_id())?;
    PIN.call_once(|| pin);
    let tid = threads::spawn("power-button", wait, 0)?;
    WAITER.call_once(|| tid);
    for block in events.blocks() {
        let enable = read(events.enable(block));
        write(events.enable(block), pm1::button_only(enable));
    }
    let pm1b = match events.b {
        Some(b) => alloc::format!(" and PM1b at {b:#x}"),
        None => alloc::string::String::new(),
    };
    log!(
        "acpi: power button on SCI {} (GSI {}, {}, active {}), PM1a at {:#x}{pm1b}",
        button.sci,
        route.gsi,
        if route.level_triggered {
            "level"
        } else {
            "edge"
        },
        if route.active_low { "low" } else { "high" },
        events.a,
    );
    Ok(())
}

fn read(port: u16) -> u16 {
    // SAFETY: a PM1 status or enable register the FADT names; reading has no
    // side effect.
    unsafe { inw(port) }
}

fn write(port: u16, value: u16) {
    // SAFETY: a PM1 status register takes write-1-to-clear bits, an enable
    // register its enables; the callers write only the button's.
    unsafe { outw(port, value) }
}

/// The SCI: one read of each register, PWRBTN_STS written back, and the
/// thread woken for a press or a storm.
fn on_sci() -> Option<usize> {
    let events = EVENTS.get()?;
    let (mut status, mut enable) = (0, 0);
    for block in events.blocks() {
        status |= read(Events::status(block));
        enable |= read(events.enable(block));
    }
    let step = SCI.lock().on_sci(status, enable, hpet::nanos());
    if step.clear != 0 {
        for block in events.blocks() {
            write(Events::status(block), step.clear);
        }
    }
    if step.mask {
        if let Some(&pin) = PIN.get() {
            apic::mask(pin);
        }
        STORMED.store(true, Ordering::Release);
    }
    if step.press {
        PRESSED.store(true, Ordering::Release);
    }
    (step.press || step.mask)
        .then(|| WAITER.get().copied())
        .flatten()
}

/// Waits for a press, reporting a storm on the way, then turns the machine
/// off as POWER_OFF does once [`settled`](crate::process::syscall::power::settled).
fn wait(_: usize) {
    let mut reported = false;
    while !PRESSED.load(Ordering::Acquire) {
        threads::block_unless(|| {
            PRESSED.load(Ordering::Acquire) || (STORMED.load(Ordering::Acquire) && !reported)
        });
        if STORMED.load(Ordering::Acquire) && !reported {
            reported = true;
            log!(
                "acpi: the SCI came {STORM_LIMIT} times in a second with no press to clear; \
                 it is masked, and the power button with it"
            );
        }
    }
    log!("power: the power button was pressed; turning the computer off");
    let start = hpet::nanos();
    while !crate::process::syscall::power::settled() {
        if hpet::nanos().saturating_sub(start) > SETTLE_WAIT_NS {
            log!("power: still writing the boot record or serving fs after 10 s; off regardless");
            break;
        }
        threads::sleep_ms(10);
    }
    crate::slots::power_off_when_set()
}
