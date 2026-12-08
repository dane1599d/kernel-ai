//! kaimbox: mbox import for Mail (P6 §6.5 row W-2).
//!
//! [`Reader`] splits an mbox file into [`Message`]s, fed in chunks as it is
//! read (sans-IO: the caller owns the file), and [`Message::mime`] hands each
//! one to `kaimail::mime::parse`. [`maildir`] names the files a message is
//! written to. No filesystem call is made here.
//!
//! The formats ([`Format`]):
//!
//! - **mboxo**: a body line `From ` was written as `>From `; reading takes
//!   one `>` off `>From ` (and so cannot tell an original `>From `).
//! - **mboxrd**: every `>*From ` line gained a `>`; reading takes one off
//!   each, so `>>From ` reads as `>From `.
//! - **mboxcl**: mboxo's quoting, and a `Content-Length` header.
//! - **mboxcl2**: a `Content-Length` header and no quoting at all.
//!
//! How a file is split ([`split`]), the part a hostile file aims at:
//!
//! - A `From ` line separates messages only at the start of the file (after
//!   any blank lines) or right after a blank line, and only when it reads as
//!   an envelope: `From <sender> <date>`, the date holding a time
//!   (`12:08` or `12:08:34`) and a four-digit year. So `From ` in a body that
//!   follows no blank line, or reads as prose ("From the start, …"), splits
//!   nothing and brings no headers in.
//! - A `Content-Length` is used (mboxcl and mboxcl2 only) only when it agrees
//!   with the next `From ` line: when the pieces the rule above split a body
//!   into join back to exactly that length, ending at a separator or at the
//!   end of the file. A length that points past the file or into the middle
//!   of a message changes nothing.
//! - CRLF and LF line ends may be mixed; each CRLF is read as LF.
//! - A line, a message and the count of messages are capped ([`Limits`]); a
//!   file past a cap ends in a named [`Error`], never a panic, and a line
//!   past its cap is refused before it is held whole.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod maildir;
pub mod split;

use alloc::vec::Vec;

pub use split::{Reader, read};

/// The mbox variant a file was written in, which says how its body lines
/// were quoted and whether `Content-Length` counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Mboxo,
    Mboxrd,
    Mboxcl,
    Mboxcl2,
}

impl Format {
    /// Whether a `Content-Length` header may say where a message ends.
    pub fn counts(self) -> bool {
        matches!(self, Format::Mboxcl | Format::Mboxcl2)
    }
}

/// The ceilings a read keeps to.
#[derive(Clone, Debug)]
pub struct Limits {
    /// The longest line, in bytes before its line end.
    pub max_line: usize,
    /// The largest message, in bytes as read (line ends as LF).
    pub max_message: usize,
    /// The most messages in one file.
    pub max_messages: usize,
}

impl Default for Limits {
    /// 1 MiB lines, 64 MiB messages, a million messages.
    fn default() -> Self {
        Limits {
            max_line: 1 << 20,
            max_message: 64 << 20,
            max_messages: 1_000_000,
        }
    }
}

/// Why a file was not read. Each names a rule and where, never the file's
/// bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The file's first line that is not blank is not a `From ` envelope
    /// line: there is no separator to start a message.
    NoSeparator,
    /// Line `line` (counted from 1) is longer than [`Limits::max_line`].
    LineTooLong { line: u64 },
    /// Message `message` (counted from 1) is larger than
    /// [`Limits::max_message`].
    MessageTooLarge { message: usize },
    /// The file holds more than [`Limits::max_messages`] messages.
    TooManyMessages,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::NoSeparator => write!(f, "the file does not start with a From line"),
            Error::LineTooLong { line } => write!(f, "line {line} is too long"),
            Error::MessageTooLarge { message } => write!(f, "message {message} is too large"),
            Error::TooManyMessages => write!(f, "the file holds too many messages"),
        }
    }
}

/// One message from an mbox file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    /// The envelope: its `From ` line after `From `, as written.
    pub envelope: Vec<u8>,
    /// The message as RFC 5322 bytes: its headers, a blank line and its
    /// body, line ends as LF, body lines unquoted for the format.
    pub bytes: Vec<u8>,
    /// Its end came from an agreeing `Content-Length`, not the `From ` rule.
    pub by_length: bool,
}

impl Message {
    /// The message's MIME entity tree, read by `kaimail::mime::parse`.
    pub fn mime(
        &self,
        limits: &kaimail::Limits,
    ) -> Result<kaimail::mime::Part<'_>, kaimail::Error> {
        kaimail::mime::parse(&self.bytes, limits)
    }
}
