//! Mail's protocol logic as plain code with no I/O (P6 row W-2, the network
//! half). A caller owns the socket and the TLS session: it feeds the bytes it
//! read into a state machine and writes out the bytes the machine hands back.
//! Every parser here is bounded (a line, a literal, a response, a depth, a
//! count) and refuses what exceeds its bound; nothing panics on any input.
//!
//! - [`imap`]: an IMAP4rev2 client (RFC 9051): LOGIN or AUTHENTICATE PLAIN,
//!   LIST, SELECT, FETCH of envelopes and bodies, IDLE, NOOP, LOGOUT.
//! - [`smtp`]: an SMTP submission client (RFC 6409, RFC 5321): EHLO, AUTH
//!   PLAIN, MAIL, RCPT, DATA with dot-stuffing.
//! - [`header`], [`mime`], [`text`]: an RFC 5322 header and address reader, an
//!   RFC 2045-2047 and 2231 MIME reader (multipart, transfer encodings,
//!   charsets, encoded words).
//! - [`compose`]: a message writer that refuses a CR or LF in anything it puts
//!   in a header.
//! - [`thread`]: conversation threading (JWZ's algorithm) over `Message-ID`,
//!   `In-Reply-To`, `References` and the base subject.
//!
//! Credentials are bytes the caller passes in, as a [`Secret`]: it has no
//! `Clone`, `Display` or `PartialEq`, its `Debug` prints nothing of it, and it
//! is overwritten when dropped. A client sends a credential only when its
//! caller said the channel is protected ([`Error::InsecureChannel`]).
//!
//! Not here: sockets, TLS (and STARTTLS), HTML rendering, and the person's
//! consent for each send (ADR 0002), which is the OS's to ask.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod compose;
pub mod header;
pub mod imap;
pub mod mime;
pub mod secret;
pub mod smtp;
pub mod text;
pub mod thread;

pub use secret::{Credentials, Secret};

/// Why a call, or a byte stream, was refused. It names a rule, never the data
/// that broke it, so printing one can leak nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not the syntax the standard asks for.
    Malformed(&'static str),
    /// A ceiling was reached: a line, a literal, a response, a count.
    TooLarge(&'static str),
    /// Nested deeper than the ceiling.
    TooDeep,
    /// A CR, LF or NUL in a value that is being written out.
    Injection(&'static str),
    /// The stream ended inside a response, or with a command unanswered.
    Truncated,
    /// A valid thing this crate does not do.
    Unsupported(&'static str),
    /// A command that the state of the connection does not allow.
    State(&'static str),
    /// The server broke the protocol.
    Protocol(&'static str),
    /// A credential would be sent on a channel the caller did not say was
    /// protected, or one the server says may not carry it.
    InsecureChannel,
}

/// The ceilings of the readers in [`header`] and [`mime`].
#[derive(Clone, Debug)]
pub struct Limits {
    /// One physical header line.
    pub max_line: usize,
    /// All header bytes of one entity.
    pub max_header_bytes: usize,
    /// Header fields of one entity.
    pub max_fields: usize,
    /// MIME nesting (multiparts and `message/rfc822` inside each other).
    pub max_depth: usize,
    /// Entities in one message.
    pub max_parts: usize,
    /// Bytes of one decoded body.
    pub max_decoded: usize,
    /// Addresses in one header.
    pub max_addresses: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_line: 8 * 1024,
            max_header_bytes: 64 * 1024,
            max_fields: 256,
            max_depth: 8,
            max_parts: 512,
            max_decoded: 32 * 1024 * 1024,
            max_addresses: 512,
        }
    }
}
