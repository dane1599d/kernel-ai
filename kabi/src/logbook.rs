//! The log book's mask (agents M2, "forgetting really forgets"): [`WRITE`]
//! with [`WRITE_LOG_MASK`] in `flags` takes its text as a prefix, not a line.
//! The process's log lines that start with `[name] ` and it, those the log
//! book keeps and those it writes from then on, show the prefix alone. Only
//! the process's own lines are masked, and serial already has the earlier
//! ones.
//!
//! [`WRITE`]: crate::call::WRITE

/// [`WRITE`](crate::call::WRITE)'s flag for a prefix that masks the
/// caller's log lines.
pub const WRITE_LOG_MASK: u64 = 1 << 1;
