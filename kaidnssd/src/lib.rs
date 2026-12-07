//! mDNS (RFC 6762) and DNS-SD (RFC 6763), sans-IO: the caller owns the sockets
//! and the clock (milliseconds from any fixed start), and this crate reads and
//! writes the packets and keeps what they said.
//!
//! - [`name`]: [`name::Name`], labels of at most 63 bytes and at most 255 on the
//!   wire, compared without regard to ASCII case; and the decompressor.
//! - [`msg`] and [`enc`]: the DNS message codec for A, AAAA, PTR, SRV and TXT.
//!   Writing compresses names; reading follows a pointer only backwards, to
//!   before the run of labels it is in, and at most [`Limits::max_jumps`] times
//!   per name, so one name costs at most 255 + `max_jumps` steps.
//! - [`cache`]: [`cache::Cache`], the TTL cache (cache-flush, goodbyes, known
//!   answers).
//! - [`sd`]: [`sd::Browser`], which asks for a service type's PTR records, then
//!   each instance's SRV and TXT and each host's addresses, and yields
//!   [`sd::Instance`]s with the TXT read under RFC 6763 section 6.
//!
//! Counts are checked against the packet's length before anything is allocated
//! for them, and every cap is in [`Limits`].
//!
//! [`cache::Cache`] and [`sd::Browser`] count their work in a `Cell`, so they are
//! `Send` but not `Sync`. A cap of 0 in [`Limits`] refuses everything it covers.
//!
//! The caller's part: `now` must not go backwards (the arithmetic saturates, but
//! the answers would be wrong); and the source of a packet is the caller's to
//! check, since [`sd::Browser::handle`] sees only bytes: RFC 6762 6 wants port
//! 5353 and 11 wants an on-link source. Not done: re-querying at 80% of a TTL,
//! probing and announcing (this is the querier's half only), and the responder's
//! side.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod cache;
pub mod enc;
pub mod msg;
pub mod name;
pub mod sd;

/// Why a packet or a request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// The packet ends inside something.
    Truncated,
    /// A label length byte that is neither a length nor a pointer.
    BadLabel(u8),
    /// A label of more than 63 bytes, or an empty one.
    LabelTooLong,
    /// A name of more than 255 bytes on the wire.
    NameTooLong,
    /// A pointer that is not strictly backwards, or into the header.
    BadPointer,
    /// More pointers in one name than allowed.
    TooManyJumps,
    /// The header's counts cannot fit in the packet.
    CountMismatch,
    /// Bytes after the last record.
    Trailing,
    /// An RDATA length past the end of the packet.
    RdataPastEnd,
    /// RDATA that does not fit its type.
    BadRdata,
    /// A TXT string that runs past its record.
    TxtOverrun,
    /// More records, strings or instances than the limits allow.
    TooMany,
    /// The cache is full of live entries.
    CacheFull,
    /// A dotted name that is not a name.
    BadName,
    /// A record or question that does not fit in a packet of the size asked.
    PacketTooBig,
}

/// Every cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Questions and records in one message, all sections together.
    pub max_records: usize,
    /// Pointers followed in one name.
    pub max_jumps: usize,
    /// Strings in one TXT record.
    pub max_txt_strings: usize,
    /// Entries in the cache.
    pub max_cache: usize,
    /// Entries under one name, type and class.
    pub max_per_key: usize,
    /// Instances of one service type.
    pub max_instances: usize,
    /// Records of one name and type that are kept (more are refused); it bounds the
    /// conflicting SRVs, TXTs and addresses of one instance or host.
    pub max_rr_per_name: usize,
    /// The most a TTL counts for, in seconds (RFC 6762 10 recommends 75 minutes).
    pub max_ttl: u32,
    /// The size of the packets this crate writes.
    pub max_packet: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_records: 1024,
            max_jumps: 16,
            max_txt_strings: 256,
            max_cache: 2048,
            max_per_key: 256,
            max_instances: 128,
            max_rr_per_name: 16,
            max_ttl: 4500,
            max_packet: 1400,
        }
    }
}
