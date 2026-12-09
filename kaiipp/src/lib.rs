//! IPP/2.0 as plain code with no I/O (P6 groundwork, plan 6.5, the network
//! half of W-5). A caller owns the socket (HTTP POST of `application/ipp`) and
//! discovery; this crate turns requests into bytes and bytes into replies.
//!
//! - [`Message`] and its parts: the RFC 8010 model (groups, attributes, value
//!   tags, collections, 1setOf), with [`Message::encode_head`] and
//!   [`Message::decode`]. Every length is checked against the bytes that are
//!   there, every count and depth against [`Limits`], and a string that
//!   carries a control character is refused when encoding.
//! - [`ops`]: the RFC 8011 requests a client sends (Get-Printer-Attributes,
//!   Print-Job with a PDF body, Get-Job-Attributes, Cancel-Job), with the IPP
//!   Everywhere attributes (PWG 5100.14) a client sets and asks for.
//! - [`ranges`]: the print dialog's page ranges (`1-3, 5, 8-` against a page
//!   count, merged, as `page-ranges`), copies and collation as attributes.
//! - [`reply`]: reading the replies: the status, the echoed request id, and
//!   the printer's and the job's attributes as plain structs.
//!
//! Nothing panics on any input: a hostile or truncated message is an
//! [`Error`]. Not here: sockets, HTTP, mDNS discovery, TLS and OS wiring.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod code;
mod decode;
mod encode;
mod model;
pub mod ops;
pub mod ranges;
pub mod reply;

pub use code::{JobState, Operation, PrinterState, Status};
pub use model::{
    Attribute, DateTime, Group, GroupTag, LangString, Message, OutOfBand, Resolution, Unit, Value,
};

/// What went wrong. Decoding, encoding and the request builders all use it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The message ends inside a fixed field, or before end-of-attributes.
    Truncated,
    /// A name or value length runs past the end of the message.
    LengthPastEnd,
    /// A version this crate does not speak (only 1.x and 2.x).
    BadVersion,
    /// A delimiter tag that is not a known attribute group.
    BadDelimiter(u8),
    /// A value tag this crate does not know.
    BadValueTag(u8),
    /// A value whose length is wrong for its tag.
    BadLength,
    /// A value that its tag does not allow (a boolean of 7, a month of 13).
    BadValue,
    /// A string that is not UTF-8.
    BadUtf8,
    /// A control character in a string, or a name that is not a plain keyword.
    Control,
    /// An attribute or collection member with a missing or empty name.
    EmptyName,
    /// An additional value with no attribute before it.
    OrphanValue,
    /// A collection that reaches the end of the message, or a group or the
    /// end tag, before its end-collection.
    UnclosedCollection,
    /// Something other than a member inside a collection.
    BadMember,
    /// Collections nested past [`Limits::max_depth`].
    TooDeep,
    /// More groups, attributes or values than [`Limits`] allows.
    TooMany,
    /// A string or value longer than its type allows.
    TooLong,
    /// An attribute with no values.
    NoValues,
    /// A Print-Job body that does not start with `%PDF-`.
    NotPdf,
    /// A reply that is not shaped as RFC 8011 requires.
    BadReply,
    /// A reply to some other request id.
    Mismatch,
}

/// The bounds a decoder or encoder holds a message to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Deepest collection nesting (at most 32, whatever is set here).
    pub max_depth: usize,
    /// Most attributes in all, collection members included.
    pub max_attributes: usize,
    /// Most values in all.
    pub max_values: usize,
    /// Most attribute groups.
    pub max_groups: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_depth: 8,
            max_attributes: 4096,
            max_values: 16384,
            max_groups: 16,
        }
    }
}

/// A running count against [`Limits`].
pub(crate) struct Budget {
    lim: Limits,
    attrs: usize,
    values: usize,
}

impl Budget {
    pub(crate) fn new(lim: &Limits) -> Self {
        Budget {
            lim: *lim,
            attrs: 0,
            values: 0,
        }
    }
    pub(crate) fn attr(&mut self) -> Result<(), Error> {
        self.attrs += 1;
        if self.attrs > self.lim.max_attributes {
            Err(Error::TooMany)
        } else {
            Ok(())
        }
    }
    pub(crate) fn value(&mut self) -> Result<(), Error> {
        self.values += 1;
        if self.values > self.lim.max_values {
            Err(Error::TooMany)
        } else {
            Ok(())
        }
    }
    pub(crate) fn depth(&self, depth: usize) -> Result<(), Error> {
        if depth > self.lim.max_depth.min(32) {
            Err(Error::TooDeep)
        } else {
            Ok(())
        }
    }
}
