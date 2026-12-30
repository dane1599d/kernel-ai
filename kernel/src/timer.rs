//! The tick from the local APIC timer in one-shot mode: 1 kHz, or the rate `hz=`
//! on the command line gives (100 to 1000).
//!
//! Each tick re-arms the timer for an absolute deadline measured on the kernel
//! clock (the TSC or the HPET, see `hpet`), so interrupt latency never
//! accumulates into drift. The same one-shot mechanism
//! will later allow tickless idle, but not as it stands: the hardware watchdog
//! is petted only once every online CPU has ticked ([`crate::watchdog`]), so
//! an idle CPU that stopped ticking would reset a healthy trial; tickless idle
//! must have `watchdog::on_tick` skip idle CPUs first. Under VirtualBox on Hyper-V every tick costs two
//! exits to VirtualBox's local APIC emulation, and 8 vCPUs ticking at 1 kHz leave
//! the guest a few percent of its CPU time; `cargo xtask vbox` boots with `hz=250`.

use crate::{apic, hpet, log, percpu};
use core::sync::atomic::{AtomicU64, Ordering};

/// The default tick rate, and the range `hz=` may pick from.
pub const HZ: u64 = 1000;
const MIN_HZ: u64 = 100;
static RATE_HZ: AtomicU64 = AtomicU64::new(HZ);

/// The tick rate in use.
pub fn rate_hz() -> u64 {
    RATE_HZ.load(Ordering::Relaxed)
}

fn period_ns() -> u64 {
    1_000_000_000 / rate_hz()
}
/// The calibration: [`CALIBRATION_WINDOWS`] windows of [`CALIBRATION_WINDOW_NS`]
/// (10 ms in all, as one window was before), whose median rate is kept
/// ([`acpitables::hpet_counter::calibrated_rate`]). Each window's ends are the
/// quickest of [`PAIR_SAMPLES`] APIC reads, each between two clock reads
/// ([`acpitables::hpet_counter::best_pair`]): one 10 ms window read its APIC
/// count 23% late under KVM once (#1688's run 46167786869), and every sleep
/// and deadline of that boot ran 23% off.
const CALIBRATION_WINDOWS: usize = 5;
const CALIBRATION_WINDOW_NS: u64 = 2_000_000;
const PAIR_SAMPLES: usize = 8;

/// CPU 0's tick count: the system-wide clock the tests measure.
static TICKS: AtomicU64 = AtomicU64::new(0);
/// Local APIC timer counts per millisecond at divide-by-16. Every local APIC timer
/// runs from the same clock, so the boot CPU's calibration serves all CPUs.
static APIC_PER_MS: AtomicU64 = AtomicU64::new(0);

/// Starts an application processor's 1 kHz tick using the boot CPU's calibration.
pub fn init_ap() {
    apic::timer_configure();
    let now = hpet::nanos();
    percpu::this().tick_start_ns.store(now, Ordering::Relaxed);
    arm(now + period_ns());
}

/// Calibrates the local APIC timer against the HPET (or the PM timer standing
/// in for it) and starts ticking.
/// Interrupts must still be disabled.
pub fn init() -> Result<(), &'static str> {
    let asked = crate::cmdline()
        .split_whitespace()
        .find_map(|word| word.strip_prefix("hz=")?.parse::<u64>().ok());
    if let Some(hz) = asked {
        RATE_HZ.store(hz.clamp(MIN_HZ, HZ), Ordering::Relaxed);
    }
    apic::timer_configure();
    apic::timer_start(u32::MAX);
    let mut points = [(0, 0); CALIBRATION_WINDOWS + 1];
    points[0] = counted_at();
    for at in 1..points.len() {
        let from = points[at - 1].0;
        while hpet::nanos().saturating_sub(from) < CALIBRATION_WINDOW_NS {
            core::hint::spin_loop();
        }
        points[at] = counted_at();
    }
    apic::timer_start(0);
    let (per_ms, low, high) =
        acpitables::hpet_counter::calibrated_rate(&points).unwrap_or_default();
    if per_ms == 0 {
        return Err("timer: local APIC timer did not count during calibration");
    }
    APIC_PER_MS.store(per_ms, Ordering::Relaxed);
    let now = hpet::nanos();
    percpu::this().tick_start_ns.store(now, Ordering::Relaxed);
    arm(now + period_ns());
    log!(
        "timer: APIC {} counts/ms, {} {} Hz, ticking at {} Hz",
        per_ms,
        hpet::reference(),
        hpet::frequency_hz(),
        rate_hz()
    );
    log!(
        "timer: calibrated over {CALIBRATION_WINDOWS} windows of {} ms: {low} to {high} counts/ms",
        CALIBRATION_WINDOW_NS / 1_000_000
    );
    Ok(())
}

/// The clock's nanoseconds and the APIC timer's counts since it started at
/// `u32::MAX`, at about the same moment: of [`PAIR_SAMPLES`] APIC reads, each
/// between two clock reads, the quickest, at its middle.
fn counted_at() -> (u64, u64) {
    let samples = (0..PAIR_SAMPLES).map(|_| {
        let before = hpet::nanos();
        let counted = u64::from(u32::MAX - apic::timer_remaining());
        (before, counted, hpet::nanos())
    });
    acpitables::hpet_counter::best_pair(samples).unwrap_or_default()
}

/// Called from the timer interrupt.
pub fn on_tick() {
    let cpu = percpu::this();
    let ticks = cpu.ticks.fetch_add(1, Ordering::Relaxed) + 1;
    if percpu::index() == 0 {
        hpet::on_tick(TICKS.fetch_add(1, Ordering::Relaxed) + 1);
    }
    crate::watchdog::on_tick(ticks);
    arm(cpu.tick_start_ns.load(Ordering::Relaxed) + (ticks + 1) * period_ns());
}

fn arm(deadline_ns: u64) {
    let remaining = deadline_ns.saturating_sub(hpet::nanos());
    let count = remaining * APIC_PER_MS.load(Ordering::Relaxed) / 1_000_000;
    apic::timer_start(count.clamp(1, u64::from(u32::MAX)) as u32);
}

pub fn ticks() -> u64 {
    TICKS.load(Ordering::Relaxed)
}

/// Halts until the next tick, so the caller goes on at the first instruction
/// after a timer interrupt. Under icount that puts what follows at the same place
/// against the ticks on every boot, however long the host-timed firmware and disk
/// reads before it took. Interrupts end as they began.
pub fn align_to_tick() {
    let enabled = x86_64::instructions::interrupts::are_enabled();
    let edge = ticks();
    while ticks() == edge {
        x86_64::instructions::interrupts::enable_and_hlt();
    }
    if !enabled {
        x86_64::instructions::interrupts::disable();
    }
}

/// Halts until the tick count reaches the next whole second, and returns that
/// tick. Like [`align_to_tick`], but every boot whose host-timed start-up ends
/// within the same second goes on at the same tick, so at the same absolute
/// virtual time too: aligning to the next tick alone let the M10 observe boots
/// start at tick 221 on one boot and 222 on another, and run apart from there.
pub fn align_to_second() -> u64 {
    let enabled = x86_64::instructions::interrupts::are_enabled();
    let edge = (ticks() / rate_hz() + 1) * rate_hz();
    while ticks() < edge {
        x86_64::instructions::interrupts::enable_and_hlt();
    }
    if !enabled {
        x86_64::instructions::interrupts::disable();
    }
    edge
}

/// Sleeps (halting between interrupts) until `ticks` more ticks have passed or
/// `timeout_ns` of kernel clock time has elapsed. Returns the clock time it took.
pub fn wait_ticks(ticks: u64, timeout_ns: u64) -> Result<u64, &'static str> {
    let (target, start) = (self::ticks() + ticks, hpet::nanos());
    while self::ticks() < target {
        if hpet::nanos() - start > timeout_ns {
            return Err("timer: ticks stopped arriving");
        }
        x86_64::instructions::interrupts::enable_and_hlt();
    }
    Ok(hpet::nanos() - start)
}

/// Boot check: 100 ms of ticks take 100 ms of kernel clock time, within 20%.
pub fn boot_check() -> Result<(), &'static str> {
    let ticks = rate_hz() / 10;
    let elapsed = wait_ticks(ticks, 2_000_000_000)?;
    if !(80_000_000..=120_000_000).contains(&elapsed) {
        return Err("timer: 100 ms of ticks did not take about 100 ms");
    }
    log!(
        "self-test: {ticks} ticks in {} us of kernel clock time",
        elapsed / 1000
    );
    Ok(())
}

/// M3 exit test, at 60 `seconds`: that many seconds of ticks must take as long
/// in kernel clock time, within 2%, and on the TSC that clock must keep within
/// 1000 ppm of the HPET's counter.
pub fn tick_check(seconds: u64) -> Result<(), &'static str> {
    let ticks = seconds * rate_hz();
    log!("timer: measure-start, counting {ticks} ticks");
    let counter = hpet::counter_nanos();
    let elapsed = wait_ticks(ticks, seconds * 1_500_000_000)?;
    let counted = hpet::counter_nanos().saturating_sub(counter);
    log!(
        "timer: measure-end, {} ms of kernel clock time",
        elapsed / 1_000_000
    );
    let error_ppm = elapsed.abs_diff(seconds * 1_000_000_000) / (seconds * 1_000);
    log!("timer: error {} ppm (limit 20000)", error_ppm);
    if error_ppm > 20_000 {
        return Err("timer: the tick drifted more than 2% from the kernel clock");
    }
    // On the TSC the ticks above measure the TSC against itself; this measures
    // it against the HPET's own counter (#1628's review).
    let clock_ppm = acpitables::hpet_counter::recheck_ppm((0, elapsed), (0, counted));
    log!(
        "timer: the clock is {clock_ppm} ppm from the HPET's counter (limit {}); the re-checks' largest {} ppm",
        hpet::RECHECK_PPM,
        hpet::recheck_max_ppm()
    );
    if hpet::tsc_clock() && clock_ppm > hpet::RECHECK_PPM {
        return Err("timer: the TSC clock drifted from the HPET");
    }
    Ok(())
}
