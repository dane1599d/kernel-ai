//! Reading the HPET's 64-bit main counter so a torn read is never returned.
//!
//! A device may serve a 64-bit read as two 32-bit reads that each sample the
//! counter: QEMU before 10.0 does. If the low half wraps between the two samples,
//! the low half from before the wrap meets the high half from after it, and the
//! value is 2^32 ticks ahead (about 43 s at QEMU's 100 MHz). Such a value is never
//! returned: a 64-bit read is kept only if it lies within [`WINDOW`] ticks of an
//! earlier good value, and otherwise the halves are read high, low, high until the
//! two high halves agree.
//! A 32-bit main counter (CAPABILITIES bit 13 clear) cannot tear but wraps every
//! 2^32 ticks (300 s at 14.318 MHz): [`extend32`] carries it into 64 bits, and
//! [`extend24`] the ACPI PM timer's 24 bits (P6 G57).

/// How far a 64-bit read may lie from the last good value and still be kept:
/// half the distance of a torn read, and about 21 s at 100 MHz.
pub const WINDOW: u64 = 1 << 31;

/// Whether `ticks`, from one 64-bit read, lies within [`WINDOW`] of `last`, an
/// earlier good read (on any CPU, so possibly slightly later than `ticks`).
pub fn plausible(ticks: u64, last: u64) -> bool {
    ticks.wrapping_sub(last).wrapping_add(WINDOW) < 2 * WINDOW
}

/// The counter from its 32-bit halves: high, low, high, again while the two high
/// halves differ, so the low half belongs to the high half returned.
pub fn read_halves(mut low: impl FnMut() -> u32, mut high: impl FnMut() -> u32) -> u64 {
    loop {
        let first = high();
        let low = low();
        if high() == first {
            return u64::from(first) << 32 | u64::from(low);
        }
    }
}

/// The counter, given a 64-bit read, the two 32-bit halves and the last good
/// value. Returns the value and whether the halves had to be read.
pub fn read(
    whole: impl FnOnce() -> u64,
    low: impl FnMut() -> u32,
    high: impl FnMut() -> u32,
    last: u64,
) -> (u64, bool) {
    let ticks = whole();
    if plausible(ticks, last) {
        (ticks, false)
    } else {
        (read_halves(low, high), true)
    }
}

/// Whether the main counter is 64 bits wide: CAPABILITIES bit 13, COUNT_SIZE_CAP.
pub fn counter_is_64bit(capabilities: u64) -> bool {
    capabilities & (1 << 13) != 0
}

/// A 32-bit counter's 64-bit count: the value within 2^31 ticks of `last` (an
/// earlier count, maybe a little later from another CPU) whose low half is `low`.
/// Right while the counter is read at least every 2^31 ticks (150 s at 14.3 MHz).
pub fn extend32(low: u32, last: u64) -> u64 {
    let step = low.wrapping_sub(last as u32) as i32;
    last.wrapping_add_signed(i64::from(step))
}

/// [`extend32`] for a 24-bit counter, the ACPI PM timer's without
/// TMR_VAL_EXT, which wraps every 4.7 s: `low`'s top 8 bits are ignored.
pub fn extend24(low: u32, last: u64) -> u64 {
    let step = (low.wrapping_sub(last as u32) << 8) as i32 >> 8;
    last.wrapping_add_signed(i64::from(step))
}

/// How far a CPU's clock read from the boot CPU's TSC zero point may be from
/// its own HPET read for the CPU to share that zero point. Each zero point pairs
/// an HPET read with the TSC at about the moment the HPET was sampled, off by
/// part of a read's few microseconds under KVM, so the difference is that of two
/// such errors and either sign; a vCPU whose TSC started apart (VirtualBox
/// starts each when the vCPU first runs) is off by far more.
pub const SHARED_ZERO_NS: u64 = 50_000;

/// Whether a CPU shares the boot CPU's TSC zero point: `from_boot_zero`, its
/// clock read against that zero point at the TSC of its own zero pair, lies
/// within [`SHARED_ZERO_NS`] of `hpet`, that pair's HPET read, either side.
/// With one zero point every CPU reads the same time, so no CPU's clock sits
/// still behind another's.
pub fn shares_zero(from_boot_zero: u64, hpet: u64) -> bool {
    from_boot_zero.abs_diff(hpet) <= SHARED_ZERO_NS
}

/// The zero pair from samples of (TSC before, HPET, TSC after) one HPET read:
/// the sample whose read took the fewest TSC ticks, as (the TSC midway through
/// that read, the HPET value). An HPET read the host was slow to serve, or that
/// was preempted, would put a zero point microseconds off; the quickest of a few
/// is off by at most half of its own read. `None` with no samples.
pub fn best_pair(samples: impl IntoIterator<Item = (u64, u64, u64)>) -> Option<(u64, u64)> {
    samples
        .into_iter()
        .min_by_key(|&(before, _, after)| after.wrapping_sub(before))
        .map(|(before, hpet, after)| (before + after.wrapping_sub(before) / 2, hpet))
}

/// Calibration windows at most [`calibrated_rate`] looks at.
pub const MAX_WINDOWS: usize = 16;

/// The local APIC timer's counts per millisecond from calibration points of
/// (clock nanoseconds, counts so far), each a [`best_pair`]: the median of the
/// windows between consecutive points, then the lowest and the highest. A host
/// stall inside one window's reads makes that window's rate wrong, by 23% in
/// #1688's run 46167786869; the median of five ignores up to two such windows.
/// Windows past [`MAX_WINDOWS`], and any that took no time, are left out;
/// `None` with no window left.
pub fn calibrated_rate(points: &[(u64, u64)]) -> Option<(u64, u64, u64)> {
    let mut rates = [0u64; MAX_WINDOWS];
    let mut count = 0;
    for pair in points.windows(2) {
        let ((from_ns, from), (to_ns, to)) = (pair[0], pair[1]);
        let nanos = to_ns.saturating_sub(from_ns);
        if nanos == 0 || count == MAX_WINDOWS {
            continue;
        }
        let counted = u128::from(to.saturating_sub(from));
        rates[count] = (counted * 1_000_000 / u128::from(nanos)) as u64;
        count += 1;
    }
    let rates = &mut rates[..count];
    rates.sort_unstable();
    Some((*rates.get(count / 2)?, rates[0], rates[count - 1]))
}

/// The TSC's rate in Hz between two points of (TSC, reference nanoseconds),
/// each a [`best_pair`]; 0 for points that took no time.
pub fn rate_between(from: (u64, u64), to: (u64, u64)) -> u64 {
    let nanos = to.1.saturating_sub(from.1);
    if nanos == 0 {
        return 0;
    }
    let ticks = u128::from(to.0.saturating_sub(from.0));
    u64::try_from(ticks * 1_000_000_000 / u128::from(nanos)).unwrap_or(u64::MAX)
}

/// One try of the boot drift check from three points of (TSC, reference ns),
/// each a [`best_pair`], a window apart: the drift between the two windows'
/// rates in ppm of the first, and the second rate, which becomes the clock's.
/// A window with a rate of 0 (no reference time, or a TSC that stood still or
/// went back) is a miss of `u64::MAX` ppm, so the HPET stays the clock and the
/// kernel never divides by that rate (#1723's review).
pub fn drift_try(start: (u64, u64), middle: (u64, u64), end: (u64, u64)) -> (u64, u64) {
    let (base, check) = (rate_between(start, middle), rate_between(middle, end));
    if base == 0 || check == 0 {
        return (u64::MAX, check);
    }
    let ppm = u128::from(base.abs_diff(check)) * 1_000_000 / u128::from(base);
    (u64::try_from(ppm).unwrap_or(u64::MAX), check)
}

/// Tries at most of the boot drift check ([`steady_drift`]).
pub const DRIFT_TRIES: usize = 3;

/// The boot drift check: each item is one try's drift in ppm between two
/// windows measured afresh, taken lazily, at most [`DRIFT_TRIES`]. The first
/// within `limit` passes, as (its drift, the tries it took); with none, the
/// least drift any try showed is the refusal. A vCPU preempted between one
/// end's reads put one window of a steady TSC 129 ppm off (run 46196794030),
/// and another try is clean; a TSC whose rate really moves misses every try.
pub fn steady_drift(
    drifts: impl IntoIterator<Item = u64>,
    limit: u64,
) -> Result<(u64, usize), u64> {
    let mut least = u64::MAX;
    for (at, ppm) in drifts.into_iter().take(DRIFT_TRIES).enumerate() {
        if ppm <= limit {
            return Ok((ppm, at + 1));
        }
        least = least.min(ppm);
    }
    Err(least)
}

/// Whether a measured TSC rate is one to trust: within 1% of the rate the
/// hypervisor reports (CPUID 0x40000010), when it reports one, and within 0.5%
/// of `last`, the window before. With no reported rate, the second alone (and
/// the kernel's drift check after it) stands between a KVM boot and a wrong
/// rate, so it is tested here (#1628's review).
pub fn settled(rate: u64, last: u64, reported_hz: Option<u64>) -> bool {
    let steady = rate != 0 && rate.abs_diff(last) * 200 < last;
    steady && reported_hz.is_none_or(|hz| rate.abs_diff(hz) * 100 < hz)
}

/// How far the TSC clock moved from the HPET over one re-check, in parts per
/// million of the HPET's time: `tsc` and `hpet` are each clock's nanoseconds at
/// the start and the end of it. A TSC whose rate changed after boot (a host
/// without a constant TSC, a migration without TSC scaling) shows here.
pub fn recheck_ppm(tsc: (u64, u64), hpet: (u64, u64)) -> u64 {
    let tsc_span = tsc.1.saturating_sub(tsc.0);
    let hpet_span = hpet.1.saturating_sub(hpet.0).max(1);
    let ppm = u128::from(tsc_span.abs_diff(hpet_span)) * 1_000_000 / u128::from(hpet_span);
    u64::try_from(ppm).unwrap_or(u64::MAX)
}

/// What a re-check of the TSC clock against the HPET found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Within the limit: the TSC stays the clock.
    Keep,
    /// Past it once: measure again, from this sample, before acting.
    Confirm,
    /// Past it from that fresh start too.
    Switch,
}

/// The run-time re-check's state: the sample its window starts from, whether
/// the last window missed, and the largest drift any window showed. One sample
/// is a TSC clock and HPET pair taken as [`best_pair`] takes a zero pair, so a
/// slow HPET read costs little; a host stall of 10 ms between two samples is
/// still 1000 ppm over 10 s, so a miss counts only when the next window, from
/// a fresh start, misses too (#1680's review).
#[derive(Clone, Copy, Debug, Default)]
pub struct Recheck {
    start: (u64, u64),
    confirming: bool,
    /// The largest drift seen, in ppm.
    pub max_ppm: u64,
}

impl Recheck {
    /// A re-check whose first window starts at `sample`, (TSC clock, HPET) ns.
    pub const fn new(sample: (u64, u64)) -> Self {
        Recheck {
            start: sample,
            confirming: false,
            max_ppm: 0,
        }
    }

    /// Ends the window at `sample`, which starts the next one, and judges it
    /// against `limit` ppm.
    pub fn step(&mut self, sample: (u64, u64), limit: u64) -> Verdict {
        let ppm = recheck_ppm((self.start.0, sample.0), (self.start.1, sample.1));
        self.start = sample;
        self.max_ppm = self.max_ppm.max(ppm);
        let missed = ppm > limit;
        let verdict = match (missed, self.confirming) {
            (false, _) => Verdict::Keep,
            (true, false) => Verdict::Confirm,
            (true, true) => Verdict::Switch,
        };
        self.confirming = missed;
        verdict
    }

    /// Whether the next window is the confirming one.
    pub fn confirming(&self) -> bool {
        self.confirming
    }

    /// Starts the window from `sample` instead, keeping whether it is the
    /// confirming one. After a [`Verdict::Confirm`] the window must start from
    /// a fresh sample: one stalled sample ends one window and would start the
    /// next, so a healthy TSC would miss twice and switch (#1680's review).
    pub fn restart(&mut self, sample: (u64, u64)) {
        self.start = sample;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    /// A counter that advances `step` ticks at every 32-bit sample, as a device
    /// that splits 64-bit reads in two would, starting at `start`.
    struct Splitting {
        now: Cell<u64>,
        step: u64,
    }

    impl Splitting {
        fn new(start: u64, step: u64) -> Self {
            Self {
                now: Cell::new(start),
                step,
            }
        }

        fn sample(&self) -> u64 {
            let now = self.now.get();
            self.now.set(now + self.step);
            now
        }

        fn low(&self) -> u32 {
            self.sample() as u32
        }

        fn high(&self) -> u32 {
            (self.sample() >> 32) as u32
        }

        /// A 64-bit read served as the low half, then the high half.
        fn whole(&self) -> u64 {
            let low = u64::from(self.low());
            u64::from(self.high()) << 32 | low
        }
    }

    #[test]
    fn a_split_read_across_the_low_wrap_is_torn() {
        let device = Splitting::new(0x1_FFFF_FFFE, 4);
        // Low half sampled at ...FFFE, high half at 0x2_0000_0002: 2^32 ahead.
        assert_eq!(device.whole(), 0x2_FFFF_FFFE);
    }

    #[test]
    fn a_torn_read_is_replaced_by_a_consistent_one() {
        let device = Splitting::new(0x1_FFFF_FFFE, 4);
        let last = 0x1_FFFF_FF00;
        let (ticks, split) = read(|| device.whole(), || device.low(), || device.high(), last);
        assert!(split);
        // The 64-bit read took two samples; the halves are high, low, high.
        assert_eq!(ticks, 0x2_0000_000A);
    }

    #[test]
    fn every_read_across_a_wrap_stays_close_to_the_true_count() {
        for offset in 0..64 {
            let start = 0x7_FFFF_FFE0 + offset;
            let device = Splitting::new(start, 3);
            let (ticks, _) = read(
                || device.whole(),
                || device.low(),
                || device.high(),
                start - 100,
            );
            assert!(
                ticks >= start && ticks < start + 32,
                "offset {offset}: {ticks:#x}"
            );
        }
    }

    #[test]
    fn reads_near_the_last_good_value_are_kept_either_side() {
        assert!(plausible(1_000, 900));
        assert!(plausible(900, 1_000));
        assert!(plausible(WINDOW - 1, 0));
        assert!(!plausible(WINDOW, 0));
        // A read torn across the wrap from 0x1_FFFF_FFF0 is 2^32 ahead.
        assert!(!plausible(0x2_FFFF_FFF5, 0x1_FFFF_FFF0));
        // Across a wrap of the low half, a consistent read is kept.
        assert!(plausible(0x1_0000_0010, 0x0_FFFF_FFF0));
    }

    #[test]
    fn halves_are_read_again_while_the_high_half_changes() {
        let device = Splitting::new(0xFFFF_FFFF, 1);
        assert_eq!(
            read_halves(|| device.low(), || device.high()),
            0x1_0000_0003
        );
    }

    #[test]
    fn a_32_bit_counter_is_carried_across_its_wraps() {
        assert_eq!(extend32(0x10, 0xFFFF_FFF0), 0x1_0000_0010);
        assert_eq!(extend32(0x5, 0x7_FFFF_FFFE), 0x8_0000_0005);
        // Another CPU's count may be a little ahead: the read stays behind it.
        assert_eq!(extend32(0xFFFF_FFF0, 0x1_0000_0010), 0xFFFF_FFF0);
        // Read every 2^30 ticks across 16 wraps, it follows the true count.
        let mut last = 0x7;
        for n in 1..64u64 {
            last = extend32((n << 30 | 0x7) as u32, last);
            assert_eq!(last, n << 30 | 0x7, "read {n}");
        }
    }

    #[test]
    fn a_24_bit_counter_is_carried_across_its_wraps() {
        assert_eq!(extend24(0x10, 0xFF_FFF0), 0x100_0010);
        // The top byte of a 32-bit port read is ignored.
        assert_eq!(extend24(0xAB00_0010, 0xFF_FFF0), 0x100_0010);
        // A little behind another CPU's count stays behind it.
        assert_eq!(extend24(0xFF_FFF0, 0x100_0010), 0xFF_FFF0);
        // Read every 2^22 ticks (1.2 s at 3.58 MHz) across 16 wraps.
        let mut last = 0x7;
        for n in 1..64u64 {
            last = extend24((n << 22 | 0x7) as u32, last);
            assert_eq!(last, n << 22 | 0x7, "read {n}");
        }
    }

    /// Why a 32-bit counter needs [`extend32`]: its upper half reads 0, so after
    /// a wrap the 64-bit path drops 2^32 ticks the clock already counted.
    #[test]
    fn the_64_bit_path_drops_a_wrap_of_a_32_bit_counter() {
        let (low, last) = (0x10, 0xFFFF_FFF0);
        let got = read(|| u64::from(low), || low, || 0, last);
        assert_eq!(got, (0x10, true));
        assert_eq!(extend32(low, last), 0x1_0000_0010);
    }

    #[test]
    fn a_cpu_shares_the_boot_zero_only_when_its_tsc_agrees() {
        let hpet = 5_000_000_000;
        // Synced TSCs: two zero pairs' errors, either side (-22 ns to -16 us
        // in 49 of #1663's 51 own-zero KVM boots).
        assert!(shares_zero(hpet + 4_000, hpet));
        assert!(shares_zero(hpet, hpet));
        assert!(shares_zero(hpet - 1, hpet));
        assert!(shares_zero(hpet - 16_000, hpet));
        assert!(shares_zero(hpet + SHARED_ZERO_NS, hpet));
        assert!(shares_zero(hpet - SHARED_ZERO_NS, hpet));
        // A TSC that started later or earlier than the boot CPU's.
        assert!(!shares_zero(hpet + SHARED_ZERO_NS + 1, hpet));
        assert!(!shares_zero(hpet - SHARED_ZERO_NS - 1, hpet));
        assert!(!shares_zero(hpet - 3_000_000, hpet));
        assert!(!shares_zero(u64::MAX, hpet));
    }

    #[test]
    fn the_zero_pair_is_the_quickest_read_at_its_middle() {
        let samples = [
            (1_000, 70, 9_000),
            (20_000, 75, 21_000),
            (30_000, 80, 90_000),
        ];
        assert_eq!(best_pair(samples), Some((20_500, 75)));
        assert_eq!(best_pair([]), None);
        // The first of equally quick reads.
        assert_eq!(best_pair([(0, 1, 10), (100, 2, 110)]), Some((5, 1)));
    }

    #[test]
    fn the_capabilities_word_gives_the_counter_size() {
        // QEMU's HPET (64-bit), then a 14.318 MHz one with bit 13 clear.
        assert!(counter_is_64bit(0x0098_9680_8086_A201));
        assert!(!counter_is_64bit(0x0429_B17F_1022_8210));
    }

    #[test]
    fn a_window_a_stall_lengthened_does_not_move_the_calibrated_rate() {
        // 62,600 counts/ms over five 2 ms windows; the third's end point was
        // read 2.3 ms late, as a host stall would make it, so it and the
        // fourth window are off and the median is not.
        let points = [
            (0, 0),
            (2_000_000, 125_200),
            (4_000_000, 250_400),
            (6_000_000, 519_380),
            (8_000_000, 500_800),
            (10_000_000, 626_000),
        ];
        let (median, low, high) = calibrated_rate(&points).unwrap();
        assert_eq!(median, 62_600);
        assert_eq!((low, high), (0, 134_490));
        // Steady windows: no spread.
        let steady = [(0, 0), (1_000_000, 62_600), (2_000_000, 125_200)];
        assert_eq!(calibrated_rate(&steady), Some((62_600, 62_600, 62_600)));
        // No window, or none that took time.
        assert_eq!(calibrated_rate(&[(5, 0)]), None);
        assert_eq!(calibrated_rate(&[(5, 0), (5, 10)]), None);
    }

    #[test]
    fn a_rate_is_settled_only_when_steady_and_near_the_reported_one() {
        let ghz = 2_700_000_000;
        assert!(settled(ghz, ghz + 1_000, None), "steady, nothing reported");
        // A 0.6% step between windows is refused; 0.4% is taken.
        assert!(!settled(ghz + ghz / 1000 * 6, ghz, None));
        assert!(settled(ghz + ghz / 1000 * 4, ghz, None));
        assert!(!settled(0, 0, None), "a rate of 0");
        assert!(
            settled(ghz, ghz, Some(ghz + ghz / 200)),
            "0.5% from the report"
        );
        assert!(
            !settled(ghz, ghz, Some(ghz + ghz / 50)),
            "2% from the report"
        );
    }

    #[test]
    fn a_recheck_measures_the_tsc_clock_against_the_hpet() {
        let s = 1_000_000_000;
        assert_eq!(recheck_ppm((0, 10 * s), (0, 10 * s)), 0);
        // 10 ms fast or slow over 10 s.
        assert_eq!(
            recheck_ppm((5, 10 * s + 10_000_005), (7, 10 * s + 7)),
            1_000
        );
        assert_eq!(recheck_ppm((0, 10 * s - 10_000_000), (0, 10 * s)), 1_000);
        // A clock that went back, or an HPET that did not move, cannot panic.
        assert_eq!(recheck_ppm((9, 1), (0, s)), 1_000_000);
        assert!(recheck_ppm((0, s), (5, 5)) > 1_000);
    }

    #[test]
    fn one_stalled_window_is_confirmed_before_the_clock_switches() {
        let s = 1_000_000_000;
        let mut check = Recheck::new((0, 0));
        assert_eq!(check.step((10 * s + 50, 10 * s), 1_000), Verdict::Keep);
        // A 100 ms stall between one pair's TSC and HPET reads: a miss, and the
        // fresh 1 s window after it is healthy, so the TSC stays.
        assert_eq!(
            check.step((20 * s, 20 * s + 100_000_000), 1_000),
            Verdict::Confirm
        );
        assert!(check.confirming());
        assert_eq!(
            check.step((21 * s, 21 * s + 100_000_000), 1_000),
            Verdict::Keep
        );
        assert!(!check.confirming());
        assert_eq!(check.max_ppm, 9_900, "the stalled window: 100 ms in 10.1 s");
        // A TSC that runs 0.2% fast misses twice in a row.
        let (t, h) = (31 * s + 20_000_000, 31 * s + 100_000_000);
        assert_eq!(check.step((t, h), 1_000), Verdict::Confirm);
        assert_eq!(
            check.step((t + s + 2_000_000, h + s), 1_000),
            Verdict::Switch
        );
    }

    #[test]
    fn a_confirming_window_from_a_fresh_sample_clears_a_one_sample_stall() {
        let s = 1_000_000_000;
        let mut check = Recheck::new((10 * s, 10 * s));
        // One sample stalled 100 ms between its TSC and HPET reads; the next
        // is healthy. From the stalled sample the confirming window would miss
        // too, by the same 100 ms the other way, and switch.
        assert_eq!(
            check.step((20 * s, 20 * s + 100_000_000), 1_000),
            Verdict::Confirm
        );
        let mut unrestarted = check;
        assert_eq!(unrestarted.step((21 * s, 21 * s), 1_000), Verdict::Switch);
        // Restarted from a fresh sample, it is healthy and the TSC stays.
        check.restart((20 * s + 200_000_000, 20 * s + 200_000_000));
        assert!(check.confirming());
        assert_eq!(check.step((21 * s, 21 * s), 1_000), Verdict::Keep);
        assert!(!check.confirming());
    }

    #[test]
    fn one_stalled_try_passes_on_the_next_and_a_real_drift_never_does() {
        let s = 1_000_000_000;
        // 2.3 GHz over 100 ms: 230,000,000 ticks.
        assert_eq!(rate_between((0, 0), (230_000_000, s / 10)), 2_300_000_000);
        assert_eq!(rate_between((5, 7), (9, 7)), 0, "no time");
        assert_eq!(rate_between((9, 0), (5, s)), 0, "a TSC that went back");
        // A one-end stall of about 13 us: 129 ppm, then a clean try.
        let mut taken = 0;
        let tries = [129, 4, 3].into_iter().inspect(|_| taken += 1);
        assert_eq!(steady_drift(tries, 100), Ok((4, 2)));
        assert_eq!(taken, 2, "no third try once one passed");
        assert_eq!(steady_drift([0], 100), Ok((0, 1)));
        assert_eq!(steady_drift([100], 100), Ok((100, 1)), "at the limit");
        // A TSC whose rate moved misses every try; the least is reported.
        assert_eq!(steady_drift([450, 380, 520, 1], 100), Err(380));
        assert_eq!(steady_drift(core::iter::repeat(101), 100), Err(101));
        assert_eq!(steady_drift([], 100), Err(u64::MAX));
    }

    #[test]
    fn a_try_with_a_window_of_rate_0_is_a_miss() {
        let w = 100_000_000;
        // 2.3 GHz, then 0.01% faster: 100 ppm.
        let (a, b) = ((0, 0), (230_000_000, w));
        assert_eq!(drift_try(a, b, (460_023_000, 2 * w)), (100, 2_300_230_000));
        // No reference time in the second window.
        assert_eq!(drift_try(a, b, (460_000_000, w)), (u64::MAX, 0));
        // A TSC that stood still, in either window.
        assert_eq!(drift_try(a, b, (230_000_000, 2 * w)).0, u64::MAX);
        assert_eq!(drift_try(a, (0, w), (230_000_000, 2 * w)).0, u64::MAX);
        // A TSC that went back.
        assert_eq!(drift_try(a, b, (100, 2 * w)), (u64::MAX, 0));
        // Two windows of rate 0 never pass, however many tries.
        let zero = drift_try(a, (0, 0), (0, 0)).0;
        assert_eq!(steady_drift([zero; 3], 100), Err(u64::MAX));
    }
}
