//! The intersection filter (Marzullo's algorithm, as in RFC 5905 section
//! 11.2.1) and the step-or-slew decision.

use alloc::vec::Vec;

use crate::packet::Sample;
use crate::rules::Rules;
use crate::time::{Span, Time};

/// The most distinct servers looked at.
pub const MAX_SOURCES: usize = 64;

/// Why no verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectError {
    NoSamples,
    /// More than [`MAX_SOURCES`] distinct sources.
    TooMany,
    /// No more than half the servers agree on any time: no step.
    NoMajority,
    /// An interval does not fit.
    Overflow,
}

/// What the servers that agree say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// The median offset of the servers that agree.
    pub offset: Span,
    /// The delay of the sample that gave it.
    pub delay: Span,
    /// Servers whose intervals hold the common time.
    pub agree: usize,
    /// Distinct servers heard from.
    pub total: usize,
    /// The source that gave `offset`.
    pub source: u32,
}

/// Keeps a source's best sample, finds the time most intervals share, and
/// takes the median of those that hold it.
///
/// Each sample is an interval, its offset plus or minus half its delay, its
/// root distance (at least `min_radius`). One source counts once, however many
/// samples it sent: its lowest-delay one. The servers whose intervals all
/// contain the most-shared stretch are the agreeing ones; fewer than a strict
/// majority of the distinct servers heard is [`SelectError::NoMajority`], so
/// liars (up to just under half) cannot move the result outside what the
/// honest servers' intervals allow, and a field of servers that all differ
/// gives no answer at all.
pub fn select(samples: &[Sample], rules: &Rules) -> Result<Verdict, SelectError> {
    let mut best: Vec<Sample> = samples.to_vec();
    best.sort_by_key(|s| (s.source, s.delay, s.offset));
    best.dedup_by_key(|s| s.source);
    let n = best.len();
    if n == 0 {
        return Err(SelectError::NoSamples);
    }
    if n > MAX_SOURCES {
        return Err(SelectError::TooMany);
    }
    // Intervals [lo, hi] in raw units; a start sorts before an end at a tie
    // (the intervals are closed).
    let mut spans: Vec<(i128, i128)> = Vec::with_capacity(n);
    for s in &best {
        let r = (i128::from(s.delay.raw()) / 2 + i128::from(s.root_distance.raw()))
            .max(i128::from(rules.min_radius.raw()));
        let o = i128::from(s.offset.raw());
        spans.push((o - r, o + r));
    }
    let mut edges: Vec<(i128, i8)> = Vec::with_capacity(2 * n);
    for &(lo, hi) in &spans {
        edges.push((lo, 0));
        edges.push((hi, 1));
    }
    edges.sort_unstable();
    let (mut count, mut top) = (0usize, 0usize);
    let mut region = (0i128, 0i128);
    for (i, &(at, kind)) in edges.iter().enumerate() {
        if kind == 0 {
            count += 1;
            if count > top {
                top = count;
                // The run lasts to the next edge (an end, or another start).
                region = (at, edges[i + 1].0);
            }
        } else {
            count -= 1;
        }
    }
    if top * 2 <= n {
        return Err(SelectError::NoMajority);
    }
    // Intervals either hold the whole run of top overlap or miss it.
    let mut keep: Vec<&Sample> = Vec::with_capacity(top);
    for (s, &(lo, hi)) in best.iter().zip(&spans) {
        if lo <= region.0 && hi >= region.1 {
            keep.push(s);
        }
    }
    keep.sort_by_key(|s| (s.offset, s.delay, s.source));
    let pick = keep[(keep.len() - 1) / 2];
    Ok(Verdict {
        offset: pick.offset,
        delay: pick.delay,
        agree: keep.len(),
        total: n,
        source: pick.source,
    })
}

/// What to do with the clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Adjust gradually by this much.
    Slew(Span),
    /// Set the clock forward or back by this much.
    Step(Span),
    /// A step over the cap without enough servers behind it: not applied, a
    /// person decides.
    NeedsPerson(Span),
    /// The correction would put the clock before the floor: not applied.
    BelowFloor,
    /// The corrected time does not fit.
    Overflow,
}

/// Slew a small offset, step a larger one, and hold back a very large one
/// unless a majority of the `configured` servers (and at least
/// `rules.quorum`) agree on it. `now` is the local clock's reading.
pub fn decide(v: &Verdict, configured: usize, now: Time, rules: &Rules) -> Action {
    let Some(target) = now.checked_add(v.offset) else {
        return Action::Overflow;
    };
    if v.offset.is_negative() && target < rules.floor {
        return Action::BelowFloor;
    }
    let size = v.offset.magnitude();
    if size <= rules.slew_max.magnitude() {
        Action::Slew(v.offset)
    } else if size <= rules.max_step.magnitude()
        || (v.agree >= rules.quorum && v.agree * 2 > configured)
    {
        Action::Step(v.offset)
    } else {
        Action::NeedsPerson(v.offset)
    }
}
