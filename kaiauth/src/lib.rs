//! HTTP authentication groundwork (RFC 9110 section 11, 7617, 7616, 6750):
//! the challenges of `WWW-Authenticate` and `Proxy-Authenticate` read, and the
//! `Authorization` header built, sans-IO, for the protocol crates (CalDAV and
//! CardDAV, IPP, the HTTP client). The server is the adversary: every fault is
//! a named [`Error`], never a panic.
//!
//! * [`parse_challenges`] reads several challenges in one header and across
//!   headers, parameters as tokens or quoted strings, and token68; caps on the
//!   header, the challenges, the parameters and the values; all or nothing.
//! * [`Session::start`] picks the strongest scheme offered: Bearer (when a
//!   token is held), Digest with SHA-256 or SHA-256-sess, Digest with MD5 or
//!   MD5-sess (only when it is the only Digest offered), then Basic, which is
//!   never taken when a Digest challenge is there. Nothing is guessed: an
//!   unknown algorithm, a qop without `auth`, a `-sess` algorithm with no qop,
//!   or a charset other than UTF-8 is refused. Basic and Bearer send the
//!   secret in clear and need https (or a loopback address).
//! * [`Session::authorize`] builds the header: Basic (RFC 7617, UTF-8), Digest
//!   (RFC 7616: qop=auth, nc, the caller's cnonce, userhash, the stale=true
//!   retry through [`Session::next`], `rspauth` and `nextnonce` through
//!   [`Session::check_info`]) and Bearer. RFC 7616's own SHA-256 and MD5
//!   examples come out byte for byte.
//! * Credentials are kept by protection space, [`Origin`] and realm, in a
//!   [`Store`], and a [`Session`] sends only to its own origin: a redirect to
//!   another host, port or scheme (including a downgrade to http) gets no
//!   credentials ([`Origin::keeps_credentials_to`], [`Error::OtherOrigin`]).
//! * Secrets are [`Secret`]s: zeroed on drop, `Debug` redacted, never in an
//!   [`Error`]. Realm text shown to a person goes through [`clean`].
//!
//! Dependencies: sha2 0.11.1 and zeroize 1.9.1 (both already in the lock) and
//! textsafe, the shared list of characters that draw nothing; MD5
//! (RFC 1321) is written here. The caller gives the cnonce (a CSPRNG's text),
//! the origin and the request target.
//!
//! Not here: sockets, redirects themselves, Negotiate, NTLM, OAuth flows,
//! SHA-512-256.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod chal;
mod clean;
mod digest;
mod error;
mod md5;
mod origin;
mod secret;
mod session;
mod store;

pub use chal::{Challenge, parse_challenges, parse_params};
pub use clean::{MAX_SHOWN, clean};
pub use error::{Error, Limits};
pub use md5::{Md5, md5};
pub use origin::{Origin, OriginError};
pub use secret::{Header, Secret};
pub use session::{Kind, Next, Scheme, Session};
pub use store::{Cred, Store};
