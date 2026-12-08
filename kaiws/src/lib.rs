//! WebSocket groundwork (RFC 6455): the client's opening handshake and the
//! frame layer. Sans-IO: bytes in, events out, bytes to send appended to a
//! `Vec`. The peer is the adversary: every failure is a named
//! [`HandshakeError`] or a [`Failure`] carrying the close code of the RFC
//! (1002, 1007 or 1009), never a panic.
//!
//! * [`ClientHandshake`] builds the upgrade request (the caller supplies the 16
//!   octets of the key and the subprotocols to offer) and checks the 101
//!   reply: exactly one `Upgrade` header with the value `websocket`, the
//!   `Connection` token, the accept value and a subprotocol that was offered.
//!   No extension is asked for unless the caller offers permessage-deflate
//!   ([`ClientHandshake::with_deflate`], RFC 7692, module [`deflate`]); any
//!   other `Sec-WebSocket-Extensions` in the reply, or one that was not offered,
//!   is refused. Without it any reserved bit is a protocol error; with it RSV1
//!   marks a compressed text or binary message, and on any other frame it is one.
//! * [`Session`] reads frames and sends them, for either [`Role`]: all three
//!   length forms (in their shortest form only), masking with caller-supplied
//!   keys, messages put back together from fragments with control frames
//!   between, UTF-8 checked as the octets arrive, ping and pong, and the close
//!   handshake.
//!
//! Memory is bounded: a message is held up to [`Config::max_message`] and a
//! frame that would pass it is refused from its header, before its payload is
//! read; the buffer grows with the octets that arrive and never past the cap.
//! With permessage-deflate the inflated message is held up to the same cap as
//! well (so up to twice it in all, [`Session::capacity`]), and the session
//! keeps a few hundred KiB of codec state. Work is linear in the input: each
//! octet is read once, and the UTF-8 check looks again at no more than 3 octets
//! of a split character. With permessage-deflate a message also costs a fixed
//! amount (copying or resetting codec state of 32 to 300 KB, see [`deflate`]),
//! and it can inflate to 1100 times its size at most ([`Config::max_ratio`]).
//!
//! Not here: sockets, TLS and the wiring into a network
//! stack. The caller limits ping floods and the time a close may take. A
//! [`Failure`] after our own close frame was sent no longer has a code to
//! answer with: it only means "drop the connection".

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

pub mod base64;
pub mod deflate;
pub mod frame;
mod handshake;
mod session;
pub mod sha1;

pub use handshake::{
    Accepted, ClientHandshake, GUID, HandshakeError, MAX_HEAD, MAX_HEADERS, accept_key,
};
pub use session::{Config, Event, Failure, Kind, Role, SendError, Session, Why, valid_close_code};
