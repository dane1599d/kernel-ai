//! Which cases each CI shard boots. They are dealt out longest first, each to
//! the shard with the least to do so far, so the shards end at about the same
//! time. Every shard deals the same cases the same way, so each case is in
//! exactly one.

use super::TestCase;
use crate::options::Accel;

/// Seconds a case takes on CI under KVM and under TCG, for those of half a
/// minute or more under either, read from a run's logs. Only the balance hangs
/// on them: a case not listed here still boots, dealt out as [`OTHER`].
const SECONDS: &[(&str, u32, u32)] = &[
    ("fs-powercut", 118, 263),
    ("watchdog-hang-up", 61, 97),
    ("slot-rebase", 80, 93),
    ("tune-local", 65, 83),
    ("update-online", 42, 79),
    ("goal-set", 72, 75),
    ("watchdog-hang", 68, 73),
    ("app-settings", 70, 71),
    ("goal-checkin", 67, 68),
    ("maint-propose", 68, 68),
    ("slot-ab", 62, 67),
    ("agent-pkg-install", 54, 61),
    ("tune", 56, 61),
    ("agent-classes", 55, 60),
    ("update-online-resume", 21, 59),
    ("stage-4k-nvme", 40, 56),
    ("agent-mirror-install", 44, 55),
    ("update-rollback", 44, 53),
    ("update-tampered", 42, 52),
    ("app-build-deny", 21, 50),
    ("founder-walk", 42, 49),
    ("founder-walk-1080", 43, 49),
    ("update-online-flipped", 24, 49),
    ("desk-nap-busy", 45, 48),
    ("update-stage", 40, 48),
    ("model-download", 11, 47),
    ("update-online-rollback", 21, 47),
    ("desk-perf-1440", 46, 0),
    ("app-editor", 29, 45),
    ("agent-net-fetch", 43, 44),
    ("net-grant", 43, 0),
    ("agent-net-wide", 37, 41),
    ("keep-running", 39, 40),
    ("slot-idle", 34, 40),
    ("update-online-retry", 17, 40),
    ("update-window", 18, 40),
    ("update-disk", 25, 39),
    ("agent-preempt", 35, 38),
    ("part", 8, 37),
    ("os-4k", 16, 36),
    ("async-call", 34, 35),
    ("desk-taskbar", 34, 34),
    ("desk-term", 31, 34),
    ("app-editor-build", 17, 33),
    ("desk-perf", 33, 0),
    ("app-editor-files", 28, 32),
    ("net-download", 21, 32),
    ("net-hold", 32, 0),
    ("agent-spill", 30, 31),
    ("desk-reopen", 30, 31),
    ("app-build", 12, 30),
    ("pane-states", 22, 30),
];

/// What the rest take on average, under KVM and under TCG.
const OTHER: (u32, u32) = (8, 14);

/// Shard 1's head start: ci.yml's host smokes, which it runs too.
const SMOKES: u32 = 50;

fn seconds(name: &str, accel: Accel) -> u32 {
    let listed = SECONDS.iter().find(|(listed, ..)| *listed == name);
    let (kvm, tcg) = listed.map_or(OTHER, |&(_, kvm, tcg)| (kvm, tcg));
    match accel {
        Accel::Tcg => tcg,
        _ => kvm,
    }
}

/// The cases of `shard` (K of N, from 1) in the order given; all of them
/// without one.
pub(crate) fn deal(
    cases: Vec<&'static TestCase>,
    shard: Option<(usize, usize)>,
    accel: Accel,
) -> Vec<&'static TestCase> {
    let Some((k, n)) = shard else {
        return cases;
    };
    let mut longest: Vec<usize> = (0..cases.len()).collect();
    longest.sort_by_key(|&at| std::cmp::Reverse(seconds(cases[at].name, accel)));
    let mut load = vec![0; n];
    load[0] = SMOKES;
    let mut mine = vec![false; cases.len()];
    for at in longest {
        let least = (0..n).min_by_key(|&s| load[s]).unwrap_or(0);
        load[least] += seconds(cases[at].name, accel);
        mine[at] = least == k - 1;
    }
    let mut mine = mine.into_iter();
    cases
        .into_iter()
        .filter(|_| mine.next().unwrap_or(false))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cases::{case, test_cases};

    fn names(cases: &[&TestCase]) -> Vec<&'static str> {
        cases.iter().map(|case| case.name).collect()
    }

    /// Whatever the table says, and for a case it does not know.
    #[test]
    fn every_case_is_in_exactly_one_shard() {
        static NEW: TestCase = case("not in the table", "test");
        let mut all = test_cases();
        all.push(&NEW);
        assert!(!SECONDS.iter().any(|(name, ..)| *name == NEW.name));
        for (accel, n) in [(Accel::Kvm, 3), (Accel::Tcg, 4), (Accel::Kvm, 1)] {
            let mut dealt: Vec<&str> = (1..=n)
                .flat_map(|k| names(&deal(all.clone(), Some((k, n)), accel)))
                .collect();
            let mut want = names(&all);
            dealt.sort_unstable();
            want.sort_unstable();
            assert_eq!(dealt, want, "{accel:?} in {n}");
        }
        assert_eq!(names(&deal(all.clone(), None, Accel::Kvm)), names(&all));
    }

    /// The longest shard is within a minute of the shortest, by the table.
    #[test]
    fn the_shards_take_about_as_long() {
        for (accel, n) in [(Accel::Kvm, 3), (Accel::Tcg, 4)] {
            let load = |k: usize| -> u32 {
                let cases = deal(test_cases(), Some((k, n)), accel);
                let smokes = [0, SMOKES][usize::from(k == 1)];
                smokes + cases.iter().map(|c| seconds(c.name, accel)).sum::<u32>()
            };
            let loads: Vec<u32> = (1..=n).map(load).collect();
            let (least, most) = (loads.iter().min().unwrap(), loads.iter().max().unwrap());
            assert!(most - least < 60, "{accel:?}: {loads:?}");
        }
    }

    /// A renamed case's old line would be left behind.
    #[test]
    fn the_table_names_cases_that_exist() {
        let all = names(&test_cases());
        for (name, ..) in SECONDS {
            assert!(all.contains(name), "{name}");
        }
    }
}
