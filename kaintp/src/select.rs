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

/// Keeps a source's best sample, then the intersection algorithm of RFC 5905
/// section 11.2.1, and the median of the survivors.
///
/// Each sample is an interval, its offset plus or minus half its delay and its
/// root distance (at least `min_radius`). One source counts once, however many
/// samples it sent: its lowest-delay one, kept in a table of at most
/// [`MAX_SOURCES`] entries (a further source is [`SelectError::TooMany`]).
///
/// For f = 0, 1, ... while 2f < n, the lowest point `l` and the highest point
/// `u` that at least n - f intervals cover are found; the first f with
/// `l <= u` and at most f offsets outside `[l, u]` ends the search. Only
/// samples whose *offset* lies in `[l, u]` survive, and more than half of the n must survive, else
/// [`SelectError::NoMajority`]. A liar with a wide interval can reach into the
/// honest region but its offset, outside it, is dropped; fewer than half liars
/// cannot move the median outside the honest offsets, and a field of servers
/// that all differ gives no answer at all.
pub fn select(samples: &[Sample], rules: &Rules) -> Result<Verdict, SelectError> {
    let mut best: Vec<Sample> = Vec::with_capacity(samples.len().min(MAX_SOURCES));
    for s in samples {
        match best.iter().position(|b| b.source == s.source) {
            Some(i) => {
                if (s.delay, s.offset) < (best[i].delay, best[i].offset) {
                    best[i] = *s;
                }
            }
            None if best.len() == MAX_SOURCES => return Err(SelectError::TooMany),
            None => best.push(*s),
        }
    }
    let n = best.len();
    if n == 0 {
        return Err(SelectError::NoSamples);
    }
    let mut spans: Vec<(i128, i128)> = Vec::with_capacity(n);
    for s in &best {
        let r = (i128::from(s.delay.raw()) / 2 + i128::from(s.root_distance.raw()))
            .max(i128::from(rules.min_radius.raw()));
        let o = i128::from(s.offset.raw());
        spans.push((o - r, o + r));
    }
    // Edges: a start sorts before an end at a tie (the intervals are closed).
    let mut edges: Vec<(i128, i8)> = Vec::with_capacity(2 * n);
    for &(lo, hi) in &spans {
        edges.push((lo, 0));
        edges.push((hi, 1));
    }
    edges.sort_unstable();
    let mut found = None;
    let mut f = 0;
    while 2 * f < n {
        let need = n - f;
        let (mut count, mut l, mut u) = (0usize, None, None);
        for &(at, kind) in &edges {
            if kind == 0 {
                count += 1;
                if count >= need && l.is_none() {
                    l = Some(at);
                }
            } else {
                if count >= need {
                    u = Some(at);
                }
                count -= 1;
            }
        }
        if let (Some(l), Some(u)) = (l, u) {
            let outside = best
                .iter()
                .filter(|s| !(l..=u).contains(&i128::from(s.offset.raw())))
                .count();
            if l <= u && outside <= f {
                found = Some((l, u));
                break;
            }
        }
        f += 1;
    }
    let Some((l, u)) = found else {
        return Err(SelectError::NoMajority);
    };
    let mut keep: Vec<&Sample> = Vec::with_capacity(n);
    for s in &best {
        if (l..=u).contains(&i128::from(s.offset.raw())) {
            keep.push(s);
        }
    }
    if keep.len() * 2 <= n {
        return Err(SelectError::NoMajority);
    }
    keep.sort_unstable_by_key(|s| (s.offset, s.delay, s.source));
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

/// Slew a small offset; step a larger one only when a majority of the
/// `configured` servers agree on it (a lone configured server can step on its
/// own); and hold back one over `max_step` unless at least `rules.quorum`
/// also agree. Short of that it is [`Action::NeedsPerson`]. `now` is the
/// local clock's reading.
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
    } else if v.agree * 2 > configured
        && (size <= rules.max_step.magnitude() || v.agree >= rules.quorum)
    {
        Action::Step(v.offset)
    } else {
        Action::NeedsPerson(v.offset)
    }
}
