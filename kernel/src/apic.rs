//! Local APIC and I/O APIC.
//!
//! The local APIC runs in one of two modes, the same on every CPU:
//! - xAPIC, its registers in a memory-mapped page: the default;
//! - x2APIC (P6 G48), its registers as MSRs 0x800 + offset / 16, with 32-bit
//!   IDs and a 64-bit ICR: used when firmware hands over in it (it can go back
//!   to xAPIC only through disabled), or when `apic=x2apic` asks and CPUID
//!   offers it. Each application processor switches to the boot CPU's mode.
//!
//! The I/O APIC's destination field stays 8 bits (no interrupt remapping), so
//! its interrupts go to an APIC ID of at most 254.

use crate::memory;
use acpitables::Platform;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use x86_64::registers::model_specific::Msr;
use x86_64::structures::paging::PageTableFlags;

pub const TIMER_VECTOR: u8 = 0x20;
pub const KEYBOARD_VECTOR: u8 = 0x21;
pub const RESCHEDULE_VECTOR: u8 = 0x22;
pub const TLB_VECTOR: u8 = 0x23;
pub const HALT_VECTOR: u8 = 0x24;
pub const MOUSE_VECTOR: u8 = 0x25;
pub const SPURIOUS_VECTOR: u8 = 0xFF;

const IA32_APIC_BASE: u32 = 0x1B;
const APIC_GLOBAL_ENABLE: u64 = 1 << 11;
const X2APIC_ENABLE: u64 = 1 << 10;
/// x2APIC MSRs start here: register `offset` is MSR `X2APIC_MSRS + offset / 16`.
const X2APIC_MSRS: u32 = 0x800;

// Local APIC register offsets.
const ID: u64 = 0x20;
const TASK_PRIORITY: u64 = 0x80;
const EOI: u64 = 0xB0;
const SPURIOUS: u64 = 0xF0;
const LVT_TIMER: u64 = 0x320;
const TIMER_INITIAL: u64 = 0x380;
const TIMER_CURRENT: u64 = 0x390;
const TIMER_DIVIDE: u64 = 0x3E0;
const DIVIDE_BY_16: u32 = 0b0011;
const ICR_LOW: u64 = 0x300;
const ICR_HIGH: u64 = 0x310;
const ICR_PENDING: u32 = 1 << 12;
const ICR_ASSERT: u32 = 1 << 14;

/// Uncached, writable, non-executable: the flags every register block needs.
const DEVICE: PageTableFlags = PageTableFlags::PRESENT
    .union(PageTableFlags::WRITABLE)
    .union(PageTableFlags::NO_CACHE)
    .union(PageTableFlags::WRITE_THROUGH)
    .union(PageTableFlags::NO_EXECUTE);

static LAPIC: AtomicU64 = AtomicU64::new(0);
/// Every CPU's local APIC is in x2APIC mode.
static X2APIC: AtomicBool = AtomicBool::new(false);

fn x2apic() -> bool {
    X2APIC.load(Ordering::Relaxed)
}

fn x2apic_msr(offset: u64) -> Msr {
    Msr::new(X2APIC_MSRS + (offset >> 4) as u32)
}

fn lapic_read(offset: u64) -> u32 {
    if x2apic() {
        // SAFETY: in x2APIC mode every register below is an MSR at its offset / 16.
        return unsafe { x2apic_msr(offset).read() } as u32;
    }
    let base = LAPIC.load(Ordering::Relaxed);
    // SAFETY: base maps the local APIC register page uncached; offset is a register.
    unsafe { ((base + offset) as *const u32).read_volatile() }
}

fn lapic_write(offset: u64, value: u32) {
    if x2apic() {
        // SAFETY: as in lapic_read.
        return unsafe { x2apic_msr(offset).write(u64::from(value)) };
    }
    let base = LAPIC.load(Ordering::Relaxed);
    // SAFETY: as in lapic_read.
    unsafe { ((base + offset) as *mut u32).write_volatile(value) }
}

/// This CPU's local APIC ID: 32 bits in x2APIC mode, the top byte of the
/// register in xAPIC mode.
pub fn local_id() -> u32 {
    match x2apic() {
        true => lapic_read(ID),
        false => lapic_read(ID) >> 24,
    }
}

/// Enables the boot CPU's local APIC, in the mode [`cpufeat::apic::mode`]
/// picks, and returns its APIC ID.
pub fn init_local(platform: &Platform) -> Result<u32, &'static str> {
    let mut msr = Msr::new(IA32_APIC_BASE);
    // SAFETY: IA32_APIC_BASE exists on every x86_64 CPU.
    let value = unsafe { msr.read() };
    let asked = crate::cmdline()
        .split_whitespace()
        .any(|w| w == "apic=x2apic");
    let (x2, why) =
        match cpufeat::apic::mode(value & X2APIC_ENABLE != 0, cpufeat::apic::offered(), asked) {
            cpufeat::apic::Mode::X2Apic(why) => (true, why),
            cpufeat::apic::Mode::XApic(why) => (false, why),
        };
    enable(&mut msr, value, x2);
    if x2 {
        X2APIC.store(true, Ordering::Relaxed);
    } else {
        let base = memory::map_physical(platform.local_apic, 0x1000, DEVICE)?;
        LAPIC.store(base, Ordering::Relaxed);
    }
    lapic_write(TASK_PRIORITY, 0);
    lapic_write(SPURIOUS, 0x100 | u32::from(SPURIOUS_VECTOR));
    crate::log!("apic: {why}");
    Ok(local_id())
}

/// Enables the local APIC whose IA32_APIC_BASE reads `value`, keeping its base,
/// and with `x2` puts it in x2APIC mode. EN goes first, then EN|EXTD: a disabled
/// APIC may move only to xAPIC, so both bits from disabled would #GP (SDM vol. 3
/// §11.12.5; #1637's review). From xAPIC or x2APIC either write is a valid move.
fn enable(msr: &mut Msr, value: u64, x2: bool) {
    // SAFETY: setting the global enable bit keeps the current base address,
    // and the mode: xAPIC, or x2APIC if firmware handed over in it.
    unsafe { msr.write(value | APIC_GLOBAL_ENABLE) };
    if x2 {
        // SAFETY: from xAPIC (or x2APIC) mode, setting EXTD with EN enters (or
        // keeps) x2APIC mode with the same base.
        unsafe { msr.write(value | APIC_GLOBAL_ENABLE | X2APIC_ENABLE) };
    }
}

pub fn end_of_interrupt() {
    lapic_write(EOI, 0);
}

/// One-shot mode on `TIMER_VECTOR`, input clock divided by 16.
pub fn timer_configure() {
    lapic_write(TIMER_DIVIDE, DIVIDE_BY_16);
    lapic_write(LVT_TIMER, u32::from(TIMER_VECTOR));
}

/// Starts a one-shot countdown; 0 stops the timer.
pub fn timer_start(count: u32) {
    lapic_write(TIMER_INITIAL, count);
}

pub fn timer_remaining() -> u32 {
    lapic_read(TIMER_CURRENT)
}

/// Routes an ISA IRQ through the I/O APIC to `vector` on the CPU with `apic_id`.
pub fn route_isa_irq(
    platform: &Platform,
    irq: u8,
    vector: u8,
    apic_id: u32,
) -> Result<(), &'static str> {
    let apic_id = destination(apic_id)?;
    let route = platform.isa_route(irq);
    let io_apic = platform
        .io_apic_for(route.gsi)
        .ok_or("APIC: no I/O APIC handles this interrupt")?;
    let base = memory::map_physical(io_apic.address, 0x20, DEVICE)?;
    let pin = Pin {
        base,
        register: 0x10 + 2 * (route.gsi - io_apic.gsi_base),
        route,
        apic_id,
    };
    io_write(base, pin.register + 1, u32::from(apic_id) << 24);
    io_write(base, pin.register, pin.low(vector));
    Ok(())
}

/// One I/O APIC input, claimed by [`claim`]: its mapped registers, its
/// redirection entry's low register, and where it is to go.
#[derive(Clone, Copy)]
pub struct Pin {
    base: u64,
    register: u32,
    route: acpitables::Route,
    apic_id: u8,
}

impl Pin {
    fn low(&self, vector: u8) -> u32 {
        u32::from(vector)
            | (u32::from(self.route.active_low) << 13)
            | (u32::from(self.route.level_triggered) << 15)
    }
}

/// Checks that `route`'s GSI can be taken for the CPU with `apic_id`, and
/// writes nothing: an I/O APIC owns it, has that pin (its version register's
/// highest redirection entry), and the entry is masked (an unmasked one is
/// another vector's: this pin's vector is not allocated yet).
pub fn claim(
    platform: &Platform,
    route: acpitables::Route,
    apic_id: u32,
) -> Result<Pin, &'static str> {
    let apic_id = destination(apic_id)?;
    let io_apic = platform
        .io_apic_for(route.gsi)
        .ok_or("no I/O APIC handles its GSI")?;
    let base = memory::map_physical(io_apic.address, 0x20, DEVICE)?;
    let highest = (io_read(base, IOAPIC_VERSION) >> 16) & 0xFF;
    if route.gsi - io_apic.gsi_base > highest {
        return Err("its GSI is past the I/O APIC's pins");
    }
    let register = 0x10 + 2 * (route.gsi - io_apic.gsi_base);
    if io_read(base, register) & REDIRECT_MASKED == 0 {
        return Err("its I/O APIC entry is already in use");
    }
    Ok(Pin {
        base,
        register,
        route,
        apic_id,
    })
}

/// Writes `pin`'s redirection entry for `vector`, masked: [`unmask`] lets
/// it through once its handler can [`mask`] it.
pub fn program_masked(pin: Pin, vector: u8) {
    io_write(pin.base, pin.register + 1, u32::from(pin.apic_id) << 24);
    io_write(pin.base, pin.register, pin.low(vector) | REDIRECT_MASKED);
}

/// Clears `pin`'s mask bit, keeping the rest of its entry.
pub fn unmask(pin: Pin) {
    let low = io_read(pin.base, pin.register);
    io_write(pin.base, pin.register, low & !REDIRECT_MASKED);
}

/// Masks `pin`'s redirection entry, keeping the rest of it. From an interrupt
/// handler: no lock, no mapping.
pub fn mask(pin: Pin) {
    let low = io_read(pin.base, pin.register);
    io_write(pin.base, pin.register, low | REDIRECT_MASKED);
}

const IOAPIC_VERSION: u32 = 1;
const REDIRECT_MASKED: u32 = 1 << 16;

/// The I/O APIC's 8-bit destination for `apic_id`.
fn destination(apic_id: u32) -> Result<u8, &'static str> {
    u8::try_from(apic_id)
        .ok()
        .filter(|&id| id != 0xff)
        .ok_or("APIC: the I/O APIC cannot reach an APIC ID above 254")
}

/// IOREGSEL then IOWIN, with interrupts off so a handler on this CPU cannot
/// select another register in between.
fn io_write(base: u64, register: u32, value: u32) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: IOREGSEL at base and IOWIN at base + 0x10 of a mapped I/O APIC.
        unsafe {
            (base as *mut u32).write_volatile(register);
            ((base + 0x10) as *mut u32).write_volatile(value);
        }
    })
}

fn io_read(base: u64, register: u32) -> u32 {
    x86_64::instructions::interrupts::without_interrupts(|| {
        // SAFETY: as in io_write.
        unsafe {
            (base as *mut u32).write_volatile(register);
            ((base + 0x10) as *const u32).read_volatile()
        }
    })
}

/// Enables an application processor's local APIC in the boot CPU's mode. In
/// xAPIC mode the register page is already mapped: every CPU sees its own
/// local APIC at the same address.
pub fn init_ap() -> u32 {
    let mut msr = Msr::new(IA32_APIC_BASE);
    // SAFETY: IA32_APIC_BASE exists on every x86_64 CPU.
    let value = unsafe { msr.read() };
    // In x2APIC mode the boot CPU found CPUID offers it, and every CPU of the
    // machine has the same local APIC.
    enable(&mut msr, value, x2apic());
    lapic_write(TASK_PRIORITY, 0);
    lapic_write(SPURIOUS, 0x100 | u32::from(SPURIOUS_VECTOR));
    local_id()
}

/// Sends a fixed interrupt with `vector` to the CPU whose local APIC has `lapic_id`.
pub fn send_ipi(lapic_id: u32, vector: u8) {
    x86_64::instructions::interrupts::without_interrupts(|| {
        if x2apic() {
            // One 64-bit write, the destination in its top half; x2APIC has no
            // delivery status to wait on. A WRMSR to the x2APIC MSRs is not
            // serializing (SDM vol. 3, 11.12.3), so mfence; lfence first: a
            // shootdown's stores must be seen before its IPI lands.
            let icr = (u64::from(lapic_id) << 32) | u64::from(u32::from(vector) | ICR_ASSERT);
            // SAFETY: fences only; then the ICR's MSR, in x2APIC mode.
            unsafe {
                core::arch::asm!("mfence", "lfence", options(nostack, preserves_flags));
                x2apic_msr(ICR_LOW).write(icr);
            }
            return;
        }
        while lapic_read(ICR_LOW) & ICR_PENDING != 0 {
            core::hint::spin_loop();
        }
        lapic_write(ICR_HIGH, lapic_id << 24);
        lapic_write(ICR_LOW, u32::from(vector) | ICR_ASSERT);
    });
}
