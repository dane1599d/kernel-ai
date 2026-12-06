//! How long agents' jobs hold off after the person (S13-1): llm runs no job
//! while the person's last request came, or was answered, less than
//! [`HOLD_NS`] ago, so the shell's calls that follow a request (its script
//! stage, its history) find llm free and never wait for an agent's quantum.
//! The rule is here, not in llm, so the host tests below can run it on a clock
//! of their own and show what the hold costs agents between typed requests.

/// The hold after the person's last request or answer, in ns of llm's clock:
/// just above the longest gap the shell's follow-ups were measured at. In
/// #1982's boots (run 47632220422, three KVM shards, `hold:` lines), every
/// `script` stage came within 3 ms of the answer, `remember` within 129 ms
/// (22 ms at the 90th percentile), and an `act` that chains a step within
/// 283 ms. Every later call came from 330 ms on: a test's next line,
/// typed or sent at about 1 s, or a `remember` after an action that took
/// 1.5 to 2 s, which the 1 s hold this replaces missed too.
pub const HOLD_NS: u64 = 300_000_000;
/// The hold before it was measured (S13-1's run): what [`HOLD_NS`] saves.
#[cfg(test)]
const FLAT_HOLD_NS: u64 = 1_000_000_000;

/// Whether an agent's job may run at `now_ns`, the person's last request
/// having come or been answered at `person_ns`, with `hold_ns` of hold.
pub fn may_run(now_ns: u64, person_ns: u64, hold_ns: u64) -> bool {
    now_ns.saturating_sub(person_ns) >= hold_ns
}

#[cfg(test)]
mod tests {
    use super::{FLAT_HOLD_NS, HOLD_NS, may_run};

    const MS: u64 = 1_000_000;

    #[test]
    fn a_job_runs_from_the_holds_end_on() {
        assert!(!may_run(10 * MS, 10 * MS, 250 * MS));
        assert!(!may_run(259 * MS, 10 * MS, 250 * MS));
        assert!(may_run(260 * MS, 10 * MS, 250 * MS));
        assert!(may_run(5_000 * MS, 10 * MS, 250 * MS));
        // A clock read before the person's time (another CPU's) holds.
        assert!(!may_run(5 * MS, 10 * MS, 250 * MS));
        // No hold at all: a job may run at once.
        assert!(may_run(10 * MS, 10 * MS, 0));
    }

    /// One typed window, `window_ns` from the person's answer to their next
    /// request, with the shell's follow-up calls `follow_ups` ns after the
    /// answer (each answered at once, and each restarting the hold), run on a
    /// 1 ms clock: how long agents may run in it, and whether any follow-up
    /// came while agents ran (so would wait for a quantum in flight).
    fn window(window_ns: u64, follow_ups: &[u64], hold_ns: u64) -> (u64, bool) {
        let (mut person, mut ran, mut waited) = (0, 0, false);
        let mut t = 0;
        while t < window_ns {
            if follow_ups.contains(&t) {
                waited |= may_run(t, person, hold_ns);
                person = t;
            }
            if may_run(t, person, hold_ns) {
                ran += MS;
            }
            t += MS;
        }
        (ran, waited)
    }

    /// S13-1's windows (agents boot 2, run 46796693673): 3.4, 3.7, 3.5 and
    /// 4.9 s from each answer to the next typed request.
    const WINDOWS_MS: [u64; 4] = [3_400, 3_700, 3_500, 4_900];

    #[test]
    fn the_hold_costs_agents_its_length_once_a_window_and_no_follow_up_waits() {
        // A follow-up 120 ms after the answer, then none: within every hold
        // here, so none waits; agents lose the hold, counted from it.
        let follow_ups = [120 * MS];
        for hold in [250 * MS, HOLD_NS, FLAT_HOLD_NS] {
            for w in WINDOWS_MS {
                let (ran, waited) = window(w * MS, &follow_ups, hold);
                assert!(!waited, "hold {hold}, window {w} ms");
                assert_eq!(ran, w * MS - 120 * MS - hold, "hold {hold}, window {w} ms");
            }
        }
        // Over S13-1's four windows the measured hold leaves agents 2.8 s
        // more than the flat 1 s did: about 18% more of the 15.5 s typed.
        let total = |hold| -> u64 {
            WINDOWS_MS
                .iter()
                .map(|&w| window(w * MS, &follow_ups, hold).0)
                .sum()
        };
        assert_eq!(total(HOLD_NS) - total(FLAT_HOLD_NS), 2_800 * MS);
    }

    #[test]
    fn the_measured_hold_covers_every_follow_up_measured() {
        // The longest of each kind in #1982's boots, each the only follow-up
        // of its window: none waits for an agent.
        for gap in [3, 22, 129, 283] {
            let (_, waited) = window(3_400 * MS, &[gap * MS], HOLD_NS);
            assert!(!waited, "a follow-up {gap} ms after the answer");
        }
        // A stage, then its `remember`, each restarting the hold.
        let (_, waited) = window(3_400 * MS, &[3 * MS, 129 * MS], HOLD_NS);
        assert!(!waited);
    }

    #[test]
    fn a_hold_shorter_than_the_follow_ups_gap_lets_it_wait_for_an_agent() {
        let (_, waited) = window(3_400 * MS, &[300 * MS], 250 * MS);
        assert!(waited);
        let (_, waited) = window(3_400 * MS, &[300 * MS], 400 * MS);
        assert!(!waited);
    }
}
