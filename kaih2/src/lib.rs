//! HTTP/2 groundwork. This change is HPACK (RFC 7541): integers and strings,
//! the static and dynamic tables, and the Huffman code, as a [`Decoder`] and an
//! [`Encoder`]. Sans-IO: bytes in, fields out. The peer is the adversary: every
//! failure is a named [`Error`], never a panic, and a block that fails leaves
//! the [`Decoder`] unusable (RFC 9113 4.3 makes it a connection error), so no
//! half-updated table is ever read again.
//!
//! Limits, all in [`Limits`]: the largest string, the header list (the sum of
//! name + value + 32 over the fields of one block, the HTTP/2
//! SETTINGS_MAX_HEADER_LIST_SIZE measure) and the dynamic table. They bound the
//! HPACK bomb: one octet can name a table entry as big as the table, so a block
//! of such octets would multiply without the header list cap.
//!
//! Work is linear in the block plus the header list cap: each octet of input is
//! read once, a Huffman string costs one tree step per bit, a table insert
//! evicts at most what it replaces, and a literal that names a big table entry
//! copies that name (`7E 00` copies a 4 KiB one), which the cap bounds.
//! [`Decoder::work`] counts these steps. Memory is bounded by the table size
//! and the string cap; indexed fields allocate nothing.
//!
//! Both ends start with a 4096-octet table (RFC 9113 4.3.1) until the peer
//! acknowledges a SETTINGS change; [`Decoder::set_max_table_size`] and
//! [`Encoder::set_max_table_size`] apply one. The encoder keeps at most
//! [`ENCODER_TABLE_CAP`] whatever the peer allows.
//!
//! Not here: the frame layer, SETTINGS handling and sockets.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod decode;
mod encode;
mod hcodes;
pub mod huff;
mod stable;
mod table;

pub use decode::Decoder;
pub use encode::{Encoder, Huffman, Indexing};

/// The table size both ends start with (RFC 9113 4.3.1).
pub const DEFAULT_TABLE_SIZE: usize = 4096;

/// The most an [`Encoder`] keeps, whatever the peer's SETTINGS_HEADER_TABLE_SIZE
/// allows: a peer's setting of 2^32-1 must not make the encoder hold, and scan,
/// every field of the connection.
pub const ENCODER_TABLE_CAP: usize = 4096;

/// What went wrong. Each is a COMPRESSION_ERROR at the HTTP/2 layer (RFC 9113
/// 4.3) except the two our own limits cause, which [`Error::is_own_limit`]
/// names: those are not malformed input, so ENHANCE_YOUR_CALM, or just closing,
/// fits them better. Either way the connection is lost.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// An integer or string runs past the end of the block.
    Truncated,
    /// An integer does not fit 32 bits (or has more than five continuation
    /// octets).
    IntegerOverflow,
    /// A string longer than [`Limits::max_string`], or one that decodes to more.
    StringTooLong,
    /// Huffman padding of more than 7 bits (RFC 7541 5.2).
    HuffmanPaddingTooLong,
    /// Huffman padding that is not the most significant bits of EOS (all 1s).
    HuffmanPaddingNotOnes,
    /// The EOS symbol inside a Huffman string.
    HuffmanEos,
    /// Index 0, or an index past the end of the dynamic table.
    InvalidIndex,
    /// A dynamic table size update above the limit the decoder advertised.
    SizeUpdateTooLarge,
    /// A dynamic table size update after the first field of a block.
    SizeUpdateNotFirst,
    /// The block's fields add up past [`Limits::max_header_list`].
    HeaderListTooLarge,
    /// A block did not open with the size update that follows a shrink made by
    /// [`Decoder::set_max_table_size`].
    MissingSizeUpdate,
    /// The decoder already failed on an earlier block.
    Broken,
}

impl Error {
    /// Whether the cause is a limit of ours ([`Limits::max_string`] or
    /// [`Limits::max_header_list`]) and not malformed input.
    pub fn is_own_limit(self) -> bool {
        matches!(self, Error::StringTooLong | Error::HeaderListTooLarge)
    }
}

/// The caps a [`Decoder`] enforces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The longest string, as sent and as decoded (default 16 KiB).
    pub max_string: usize,
    /// The most the fields of one block may add up to, counting each as name
    /// + value + 32 (default 64 KiB).
    pub max_header_list: usize,
    /// The largest value [`Decoder::set_max_table_size`] takes: the table size
    /// we are willing to advertise (default 4096). A new decoder starts at 4096
    /// whatever this says, as the protocol does.
    pub max_table_size: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_string: 16 * 1024,
            max_header_list: 64 * 1024,
            max_table_size: 4096,
        }
    }
}

/// One decoded header field, borrowed from the decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field<'a> {
    pub name: &'a [u8],
    pub value: &'a [u8],
    /// Sent as "never indexed": an intermediary must send it so as well.
    pub never_indexed: bool,
}
