//! WebSocket groundwork (RFC 6455): the client's opening handshake and the
//! frame layer. Sans-IO: bytes in, events out, bytes to send appended to a
//! `Vec`. The peer is the adversary: every failure is a named
//! [`HandshakeError`] or a [`Failure`] carrying the close code of the RFC
//! (1002, 1007 or 1009), never a panic.
//!
//! * [`ClientHandshake`] builds the upgrade request (the caller supplies the 16
//!   octets of the key, the subprotocols and the extensions to offer) and
//!   checks the 101 reply: the `Upgrade` and `Connection` tokens, the accept
//!   value, a subprotocol that was offered and only extensions that were asked
//!   for. permessage-deflate is neither offered nor accepted.
//! * [`Session`] reads frames and sends them, for either [`Role`]: all three
//!   length forms (in their shortest form only), masking with caller-supplied
//!   keys, messages put back together from fragments with control frames
//!   between, UTF-8 checked as the octets arrive, ping and pong, and the close
//!   handshake.
//!
//! Memory is bounded: a message is held up to [`Config::max_message`] and a
//! frame that would pass it is refused from its header, before its payload is
//! read; the buffer grows with the octets that arrive and never past the cap.
//! Work is linear in the input: each octet is read once, and the UTF-8 check
//! looks again at no more than 3 octets of a split character.
//!
//! Not here: sockets, TLS, permessage-deflate and the wiring into a network
//! stack. The caller limits ping floods and the time a close may take.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod base64;
pub mod frame;
mod handshake;
mod session;
pub mod sha1;

pub use handshake::{
    Accepted, ClientHandshake, GUID, HandshakeError, MAX_HEAD, MAX_HEADERS, accept_key,
};
pub use session::{Config, Event, Failure, Kind, Role, SendError, Session, Why, valid_close_code};
