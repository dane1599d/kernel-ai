//! SNTP/NTPv4 client groundwork (RFC 4330, RFC 5905): the clock's source of a
//! correct UTC. Sans-IO: the caller sends the datagram, reads the clock and
//! hands the reply back. The server is the adversary: every failure is a named
//! [`Error`] or [`SelectError`], never a panic.
//!
//! * [`Query`] builds a client request (version 4, mode 3) whose transmit
//!   timestamp is a random value the caller supplies (a CSPRNG's), and reads
//!   the 48-byte reply into a [`Sample`], the offset and delay from the four
//!   timestamps. The reply's origin must echo the nonce exactly; mode 4,
//!   version 3 or 4, no Kiss-o'-Death ([`Kod::stops_queries`] says which
//!   codes end queries to that server), stratum under 16, leap indicator under
//!   3, bounded root delay and dispersion, non-zero receive and transmit
//!   times, a server time no earlier than the floor, and a bounded round trip.
//!   A query takes one answer: a replay is [`Error::Replayed`].
//! * Era: the 32 bits of NTP seconds wrap in February 2036; the era is chosen
//!   nearest the later of the local clock's reading at receipt and the floor, so replies across the wrap
//!   read correctly.
//! * [`select`] takes samples from several servers, keeps each server's best
//!   once, and finds the offsets that agree; fewer than a majority is
//!   [`SelectError::NoMajority`]. [`decide`] turns the verdict into an
//!   [`Action`]: slew a small offset, step a larger one up to a cap, and a
//!   step over the cap needs a majority of the configured servers, else
//!   [`Action::NeedsPerson`]. A correction that would put the clock before the
//!   floor is [`Action::BelowFloor`].
//!
//! Work and memory are bounded: a reply is read once in constant space;
//! selection keeps one sample per source in a table of at most
//! [`MAX_SOURCES`] and sorts that.
//!
//! Not here: choosing servers, sockets, DNS (netcore), time zones (tzcore),
//! random numbers (csprng) and setting the clock stay the caller's.
//!
//! Follow-up: NTS (RFC 8915) authenticates the exchange but needs AES-SIV
//! (RFC 5297), a new dependency; until then replies are unauthenticated and
//! the nonce echo, the majority and the floor are what hold.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod packet;
mod rules;
mod select;
mod time;

pub use packet::{Error, Kod, Leap, PACKET_LEN, Query, Sample};
pub use rules::Rules;
pub use select::{Action, MAX_SOURCES, SelectError, Verdict, decide, select};
pub use time::{NTP_UNIX_OFFSET, Span, Time};
