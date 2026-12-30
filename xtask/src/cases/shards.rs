//! Which cases each CI shard boots. They are dealt out longest first, each to
//! the shard with the least to do so far, so the shards end at about the same
//! time. Every shard deals the same cases the same way, so each case is in
//! exactly one.

use super::TestCase;
use crate::options::Accel;

/// Seconds a case takes on CI under KVM and under TCG, for those of half a
/// minute or more under either, read from a run's logs. Only the balance hangs
/// on them: a case not listed here is dealt out as [`OTHER`].
const SECONDS: &[(&str, u32, u32)] = &[
    ("fs-powercut", 129, 274),
    ("app-settings", 173, 174),
    ("maint-propose", 108, 108),
    ("watchdog-hang-up", 58, 97),
    ("slot-rebase", 80, 93),
    ("watchdog-hang", 86, 91),
    ("tune-local", 65, 83),
    ("update-online", 42, 79),
    ("agent-net-fetch", 76, 78),
    ("founder-walk-1080", 71, 78),
    ("goal-set", 75, 78),
    ("update-rollback", 69, 78),
    ("founder-walk", 69, 75),
    ("goal-checkin", 70, 72),
    ("storm", 66, 69),
    ("timer", 66, 68),
    ("update-online-resume", 30, 68),
    ("slot-ab", 56, 67),
    ("agent-pkg-install", 57, 65),
    ("agent-classes", 59, 63),
    ("keep-running", 62, 63),
    ("tune", 58, 63),
    ("desk-reopen", 59, 60),
    ("stage-4k-nvme", 44, 60),
    ("app-notes", 58, 59),
    ("agent-mirror-install", 47, 58),
    ("goal-answer", 56, 57),
    ("goal-run", 53, 57),
    ("desk-agent", 52, 56),
    ("desk-taskbar", 55, 56),
    ("update-tampered", 46, 56),
    ("update-stage", 48, 55),
    ("app-build", 35, 54),
    ("app-build-deny", 24, 53),
    ("app-editor-files", 49, 53),
    ("model-download", 15, 52),
    ("update-online-flipped", 26, 50),
    ("update-online-rollback", 25, 50),
    ("desk-nap-busy", 46, 49),
    ("update-window", 26, 49),
    ("wait-reads", 45, 49),
    ("app-editor", 31, 47),
    ("update-disk", 33, 47),
    ("update-online-retry", 23, 47),
    ("desk-perf-1440", 46, 0),
    ("desk-takeover", 44, 46),
    ("ui-keys", 45, 46),
    ("app-editor-build", 29, 45),
    ("net-grant", 44, 0),
    ("os-4k", 23, 43),
    ("slot-idle", 37, 42),
    ("agent-net-wide", 36, 41),
    ("agent-preempt", 36, 39),
    ("iommu-on", 31, 39),
    ("part", 9, 38),
    ("async-call", 37, 37),
    ("desk-term", 34, 37),
    ("net-hold", 35, 0),
    ("ui-window-show", 34, 35),
    ("c-prompt", 11, 33),
    ("update-root-old", 26, 33),
    ("update-root-rotate", 26, 33),
    ("agent-spill", 31, 32),
    ("desk-standing-undo", 28, 32),
    ("mem-remember", 27, 32),
    ("net-download", 17, 32),
    ("pane-states", 24, 32),
    ("part-nvme", 9, 32),
    ("pkg-store", 20, 32),
    ("desk-nap", 28, 31),
    ("update-4k", 23, 31),
    ("watchdog-hang-cpu1", 24, 31),
    ("desk-start", 25, 30),
    ("edit", 30, 30),
];

/// What the rest take on average.
const OTHER: u32 = 12;

/// Shard 1's head start: ci.yml's host smokes, which it runs too.
const SMOKES: u32 = 50;

fn seconds(name: &str, accel: Accel) -> u32 {
    SECONDS.iter().find(|(listed, ..)| *listed == name).map_or(
        OTHER,
        |&(_, kvm, tcg)| match accel {
            Accel::Tcg => tcg,
            _ => kvm,
        },
    )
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
