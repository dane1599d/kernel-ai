//! Server-sent events (WHATWG HTML Standard, "Server-sent events"): the
//! `text/event-stream` parser and the rules for when to reconnect. Sans-IO:
//! bytes in, events out. The server is the adversary: a stream that breaks a
//! limit is a named [`Error`], never a panic and never an unbounded buffer.
//!
//! * [`Parser::feed`] takes the stream in any cuts (a CRLF, a character or the
//!   byte order mark may be split anywhere) and returns the bytes it used and
//!   at most one [`Event`]; call it again with the rest. An event borrows the
//!   parser's buffers, which are reused, so a steady stream allocates
//!   nothing once they have grown.
//! * Lines end in CR, LF or CRLF. One leading U+FEFF is dropped. The stream
//!   is UTF-8; a bad sequence is U+FFFD, as the standard decodes it. Fields:
//!   `data` (lines joined with LF), `event` (the type, `message` when empty
//!   or absent), `id` (a value with a NUL is ignored; an empty one resets the
//!   id), `retry` (only ASCII digits, at least one; a longer number than
//!   fits is the largest that does). A line that starts with `:` is a
//!   comment ([`Parser::comments`] counts them, for keep-alive checks); an
//!   unknown field is ignored; a line without `:` is a field with an empty
//!   value; one space after the colon is dropped. An event with no `data`
//!   line is not dispatched (its `id` still counts); one that ends the stream
//!   unfinished (no blank line) is discarded, as is a last line with no
//!   terminator.
//! * Reconnecting: [`Parser::last_event_id`] is what to send as `Last-Event-ID`
//!   (when not empty), [`Parser::retry_ms`] is the wait before the next try (the
//!   server's `retry`, at most [`Limits::max_delay_ms`]) and [`Parser::reset`]
//!   starts the next stream, keeping both. [`check_response`] applies the
//!   standard's rules to the reply: only a 200 with the essence
//!   `text/event-stream` opens (a comma-joined value, as a repeated header
//!   gives, is read as Fetch does: the last entry that is a type); 204, any other status (redirects are for the
//!   HTTP layer to follow) and a wrong or missing type end it for good. A
//!   stream that closes, or a connection that fails, reconnects.
//!
//! Limits: a line is at most [`Limits::max_line`] bytes, the `data` of an
//! event at most [`Limits::max_data`] and an `id` at most [`Limits::max_id`];
//! past any, [`Error`] and the parser
//! stays failed until [`Parser::reset`]. Work is linear in the input.
//!
//! Not here: sockets, TLS, redirects, the backoff and floor on the wait (the
//! caller adds jitter and refuses a `retry` of 0 if it wants to), and the
//! `EventSource` API.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod parser;
mod reconnect;
#[cfg(test)]
mod tests;

pub use parser::{Event, Parser};
pub use reconnect::{Refusal, check_response};

/// Ceilings; the defaults suit a large JSON payload per event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Bytes in one line, without its terminator.
    pub max_line: usize,
    /// Bytes of `data` in one event as dispatched (joining LFs included, the
    /// last one dropped).
    pub max_data: usize,
    /// Bytes of an `id` (decoded). It is sent back on every reconnect.
    pub max_id: usize,
    /// The wait before reconnecting is never more than this (ms); also what
    /// a huge `retry` becomes.
    pub max_delay_ms: u64,
    /// The wait before the server has said anything (ms).
    pub default_delay_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_line: 1 << 20,
            max_data: 4 << 20,
            max_id: 4096,
            max_delay_ms: 60_000,
            default_delay_ms: 3_000,
        }
    }
}

/// Why the stream cannot go on; the connection is to be dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// A line passed [`Limits::max_line`].
    LineTooLong,
    /// The `data` of one event passed [`Limits::max_data`].
    DataTooLong,
    /// An `id` passed [`Limits::max_id`].
    IdTooLong,
}
