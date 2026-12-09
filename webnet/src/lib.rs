//! The web's network rules, as plain logic with no I/O (P6, B-3's first half).
//! Each rule cites the section of the specification it follows, and each module
//! is a security boundary: a header that does not parse is refused or ignored as
//! its spec says, a number too large for its type is clamped to a stated bound,
//! and nothing here panics on any input.
//!
//! - [`cache`]: an RFC 9111 HTTP cache for one user (a private cache):
//!   storability, freshness, validators, `Vary`, `no-store`, invalidation.
//! - [`hsts`]: an RFC 6797 store of known HSTS hosts, without the preload list.
//! - [`cors`]: the Fetch standard's origin, tainting, CORS check, preflight and
//!   response filtering. An opaque response is a type with no headers and no body.
//! - [`form`]: HTML form encoding: `application/x-www-form-urlencoded` and
//!   `multipart/form-data`, UTF-8 only.
//! - [`referrer`]: the Referrer-Policy header and the `Referer` value it allows.
//!
//! Not here: cookies (they need the public-suffix list, a question for the
//! founder), TLS, and Opaque Response Blocking.
//!
//! Time is whole seconds since the Unix epoch, passed in by the caller, so the
//! tests drive it and nothing reads a clock.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod cache;
pub mod cors;
pub mod dataurl;
pub mod date;
pub mod form;
pub mod headers;
pub mod hsts;
pub mod origin;
pub mod referrer;

pub use headers::{HeaderError, Headers};
