//! The log book's mask (agents M2, "forgetting really forgets"): [`WRITE`]
//! with [`WRITE_LOG_MASK`] in `flags` takes its text as a prefix, not a line.
//! The process's log lines that start with `[name] ` and it show the prefix
//! alone: those the log book keeps, and those it writes from then on, unless
//! [`WRITE_LOG_MASK_KEPT`] is in `flags` too. Only the process's own lines
//! are masked, and serial already has the earlier ones. A process keeps a
//! few masks for its lines to come; its oldest goes first.
//!
//! [`WRITE`]: crate::call::WRITE

/// [`WRITE`](crate::call::WRITE)'s flag for a prefix that masks the
/// caller's log lines.
pub const WRITE_LOG_MASK: u64 = 1 << 1;
/// With [`WRITE_LOG_MASK`]: the mask hides the lines the log book keeps now,
/// none to come, and keeps nothing.
pub const WRITE_LOG_MASK_KEPT: u64 = 1 << 2;
