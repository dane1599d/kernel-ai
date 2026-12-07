//! The bounds a reply, a set of samples and a correction are held to.

use crate::time::{Span, Time};

/// Limits, with defaults from [`Rules::new`]. The floor has no default: it is
/// the earliest time the clock may ever show (the build time, or the last good
/// sync), and the caller knows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// No server time before this is believed and no step goes back past it.
    pub floor: Time,
    /// Largest root delay a server may claim (1 s).
    pub max_root_delay: Span,
    /// Largest root dispersion a server may claim (1 s).
    pub max_root_dispersion: Span,
    /// Longest from sending to receipt (5 s): a later reply is
    /// [`Error::TooSlow`](crate::Error::TooSlow), and a smaller delay than this
    /// is all a sample may claim.
    pub max_delay: Span,
    /// The smallest error a sample is given, so honest servers with very
    /// short paths still overlap (10 ms).
    pub min_radius: Span,
    /// Offsets up to this are slewed, over it stepped (128 ms).
    pub slew_max: Span,
    /// The largest step on one server's word or a thin majority (1000 s).
    pub max_step: Span,
    /// Servers that must agree on a step over `max_step`, as well as a
    /// majority of those configured (2).
    pub quorum: usize,
}

impl Rules {
    pub const fn new(floor: Time) -> Rules {
        Rules {
            floor,
            max_root_delay: Span::from_secs(1),
            max_root_dispersion: Span::from_secs(1),
            max_delay: Span::from_secs(5),
            min_radius: Span::from_millis(10),
            slew_max: Span::from_millis(128),
            max_step: Span::from_secs(1000),
            quorum: 2,
        }
    }
}
