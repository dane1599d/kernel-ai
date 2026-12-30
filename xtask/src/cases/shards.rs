//! Which cases each CI shard boots. They are dealt out longest first, each to
//! the shard with the least to do so far, so the shards end at about the same
//! time. Every shard deals the same cases the same way, so each case is in
//! exactly one.

use super::TestCase;
use crate::options::Accel;

/// Seconds a case took on CI under KVM and under TCG (0 where it does not boot),
/// for every case of half a minute or more under either. Both are read from the
/// shards' logs of one green run; the same case can take half as long again on
/// another runner. Only the balance hangs on them: a case not listed here still
/// boots, dealt out as [`OTHER`].
const SECONDS: &[(&str, u32, u32)] = &[
    ("fs-powercut", 117, 281),
    ("watchdog-hang", 77, 124),
    ("update-rollback", 44, 118),
    ("slot-ab", 85, 104),
    ("slot-rebase", 81, 92),
    ("tune-local", 67, 79),
    ("update-online-retry", 23, 78),
    ("update-online-rollback", 21, 77),
    ("goal-set", 72, 76),
    ("update-tampered", 46, 76),
    ("app-build", 25, 73),
    ("goal-checkin", 65, 67),
    ("maint-propose", 63, 67),
    ("tune", 56, 67),
    ("update-disk", 32, 67),
    ("update-stage", 44, 67),
    ("watchdog-hang-up", 66, 67),
    ("stage-4k-nvme", 40, 66),
    ("agent-classes", 55, 61),
    ("agent-pkg-install", 55, 61),
    ("app-settings", 52, 58),
    ("update-online-resume", 26, 58),
    ("agent-mirror-install", 44, 54),
    ("founder-walk", 43, 54),
    ("update-root-rotate", 17, 54),
    ("model-download", 12, 53),
    ("desk-nap-busy", 45, 51),
    ("founder-walk-1080", 43, 51),
    ("update-4k", 15, 51),
    ("update-online", 26, 49),
    ("update-online-flipped", 20, 49),
    ("agent-net-fetch", 45, 48),
    ("desk-perf-1440", 48, 0),
    ("keep-running", 40, 48),
    ("update-window", 17, 48),
    ("update-root-old", 22, 47),
    ("os-4k", 28, 45),
    ("agent-net-wide", 37, 44),
    ("app-build-deny", 20, 44),
    ("net-grant", 43, 0),
    ("os-4k-nvme", 28, 43),
    ("agent-preempt", 36, 40),
    ("async-call", 35, 38),
    ("desk-taskbar", 34, 38),
    ("model-restart", 15, 38),
    ("slot-idle", 34, 38),
    ("app-editor-files", 28, 36),
    ("desk-perf", 35, 0),
    ("slot-probation", 20, 35),
    ("agent-spill", 28, 34),
    ("local-script", 11, 34),
    ("part-nvme", 7, 34),
    ("wait-reads", 26, 34),
    ("desk-term", 31, 33),
    ("net-hold", 33, 0),
    ("slot-efi-fault", 21, 33),
    ("c-prompt", 7, 31),
    ("part", 5, 31),
];

/// What the rest took on average, under KVM and under TCG.
const OTHER: (u32, u32) = (8, 13);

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
