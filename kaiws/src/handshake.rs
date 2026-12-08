//! The opening handshake of RFC 6455 section 4, client side: the request, and
//! the check of the server's reply. The reply is the adversary's text, so it
//! is parsed strictly (CRLF only, no folded lines, a bounded head) and every
//! failure is a named [`HandshakeError`].

use alloc::string::String;
use alloc::vec::Vec;

use crate::base64;
use crate::deflate::{self, Offer, Params};
use crate::sha1::Sha1;

/// The GUID that RFC 6455 section 1.3 appends to the key.
pub const GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// The longest reply head (status line and headers) that is read.
pub const MAX_HEAD: usize = 8192;
/// The most header lines in a reply head.
pub const MAX_HEADERS: usize = 64;

/// The `Sec-WebSocket-Accept` value for the `Sec-WebSocket-Key` value `key`
/// (the base64 text as sent).
pub fn accept_key(key: &[u8]) -> [u8; 28] {
    let mut s = Sha1::new();
    s.update(key);
    s.update(GUID);
    let mut v = Vec::with_capacity(28);
    base64::encode(&s.finish(), &mut v);
    let mut out = [0u8; 28];
    out.copy_from_slice(&v);
    out
}

/// Why a handshake was not made, or not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandshakeError {
    /// The host is empty or has a character that does not belong in one.
    BadHost,
    /// The path does not start with `/` or has a space or control character.
    BadPath,
    /// A subprotocol that is not an HTTP token.
    BadProtocol,
    /// The server picked permessage-deflate, which was not offered.
    ExtensionRefused,
    /// The permessage-deflate offer has a window of bits outside 8..=15.
    BadOffer,
    /// The server's permessage-deflate answer is malformed, repeats or adds a
    /// parameter, has a window outside 8..=15 or above the one offered, or
    /// has `client_max_window_bits` (not offered, and not honoured).
    BadDeflateParams,
    /// No end of head within [`MAX_HEAD`] octets.
    TooLarge,
    /// More than [`MAX_HEADERS`] header lines.
    TooManyHeaders,
    /// Not an HTTP/1.1 reply with CRLF line ends and `name: value` headers.
    Malformed,
    /// The status is not 101 (a redirect, an error page, ...).
    Status(u16),
    /// No `Upgrade` header whose value is exactly `websocket`.
    MissingUpgrade,
    /// More than one `Upgrade` header.
    DuplicateUpgrade,
    /// No `Connection` token `upgrade`.
    MissingConnection,
    /// No `Sec-WebSocket-Accept`.
    MissingAccept,
    /// More than one `Sec-WebSocket-Accept`.
    DuplicateAccept,
    /// The accept value is not the one for the key sent.
    BadAccept,
    /// More than one `Sec-WebSocket-Protocol`.
    DuplicateProtocol,
    /// A subprotocol that was not offered (or a list of them).
    ProtocolNotOffered,
    /// An extension in the reply that was not offered.
    ExtensionNotOffered,
}

/// What the server agreed to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Accepted {
    /// Octets of the reply head; whatever follows is already WebSocket data.
    pub consumed: usize,
    /// The subprotocol chosen from those offered, if any.
    pub subprotocol: Option<String>,
    /// What the server agreed to of permessage-deflate: `None` if it was not
    /// offered or the server declined it.
    pub deflate: Option<Params>,
}

/// A client handshake in progress: the request is built, the reply awaits.
#[derive(Debug, Clone)]
pub struct ClientHandshake {
    accept: [u8; 28],
    protocols: Vec<String>,
    offer: Option<Offer>,
    /// How far the head scan has got: octets before it hold no end of head.
    scanned: usize,
}

fn is_token(s: &[u8]) -> bool {
    !s.is_empty()
        && s.iter().all(|&b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = s {
        s = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = s {
        s = rest;
    }
    s
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

fn next_line<'a>(rest: &mut &'a [u8]) -> &'a [u8] {
    let n = find(rest, b"\r\n").unwrap_or(rest.len());
    let l = &rest[..n];
    *rest = &rest[(n + 2).min(rest.len())..];
    l
}

impl ClientHandshake {
    /// The request for `path` on `host`, with `nonce` as the key (16 octets,
    /// from the caller's random source) and the `protocols` to offer (distinct
    /// tokens). No extension is asked for. Returns the handshake and the
    /// request octets.
    pub fn new(
        host: &str,
        path: &str,
        nonce: [u8; 16],
        protocols: &[&str],
    ) -> Result<(ClientHandshake, Vec<u8>), HandshakeError> {
        Self::build(host, path, nonce, protocols, None)
    }

    /// [`new`](Self::new) offering permessage-deflate (RFC 7692) as `offer`
    /// says.
    pub fn with_deflate(
        host: &str,
        path: &str,
        nonce: [u8; 16],
        protocols: &[&str],
        offer: Offer,
    ) -> Result<(ClientHandshake, Vec<u8>), HandshakeError> {
        if !offer.is_valid() {
            return Err(HandshakeError::BadOffer);
        }
        Self::build(host, path, nonce, protocols, Some(offer))
    }

    fn build(
        host: &str,
        path: &str,
        nonce: [u8; 16],
        protocols: &[&str],
        offer: Option<Offer>,
    ) -> Result<(ClientHandshake, Vec<u8>), HandshakeError> {
        let vis = |b: u8| (0x21..0x7f).contains(&b);
        if host.is_empty() || !host.bytes().all(|b| vis(b) && !b"/\\?#@".contains(&b)) {
            return Err(HandshakeError::BadHost);
        }
        if !path.starts_with('/') || !path.bytes().all(|b| vis(b) && b != b'#') {
            return Err(HandshakeError::BadPath);
        }
        let distinct = |i: usize, p: &&str| !protocols[..i].contains(p);
        if !protocols
            .iter()
            .enumerate()
            .all(|(i, p)| is_token(p.as_bytes()) && distinct(i, p))
        {
            return Err(HandshakeError::BadProtocol);
        }
        let mut key = Vec::with_capacity(24);
        base64::encode(&nonce, &mut key);
        let mut r: Vec<u8> = Vec::new();
        let mut put = |s: &[u8]| r.extend_from_slice(s);
        put(b"GET ");
        put(path.as_bytes());
        put(b" HTTP/1.1\r\nHost: ");
        put(host.as_bytes());
        put(b"\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: ");
        put(&key);
        put(b"\r\nSec-WebSocket-Version: 13\r\n");
        if !protocols.is_empty() {
            put(b"Sec-WebSocket-Protocol: ");
            for (i, p) in protocols.iter().enumerate() {
                if i > 0 {
                    put(b", ");
                }
                put(p.as_bytes());
            }
            put(b"\r\n");
        }
        if let Some(o) = &offer {
            put(b"Sec-WebSocket-Extensions: ");
            put(&o.header());
            put(b"\r\n");
        }
        put(b"\r\n");
        let h = ClientHandshake {
            accept: accept_key(&key),
            protocols: protocols.iter().map(|&p| p.into()).collect(),
            offer,
            scanned: 0,
        };
        Ok((h, r))
    }

    /// Checks the reply read so far (all of it each time, growing at the
    /// end): `Ok(None)` while the head is incomplete, else what was agreed or
    /// the first reason it was not. The scan for the end of the head goes on
    /// from where the last call stopped, so a reply that trickles in costs
    /// linear work, and a bare LF is refused as soon as it is seen.
    pub fn check(&mut self, buf: &[u8]) -> Result<Option<Accepted>, HandshakeError> {
        let limit = buf.len().min(MAX_HEAD);
        let mut end = None;
        for i in self.scanned.min(limit)..limit {
            if buf[i] == b'\n' && (i == 0 || buf[i - 1] != b'\r') {
                return Err(HandshakeError::Malformed);
            }
            if i >= 3 && buf[i - 3..=i] == *b"\r\n\r\n" {
                end = Some(i - 3);
                break;
            }
        }
        let Some(end) = end else {
            self.scanned = limit;
            return if buf.len() >= MAX_HEAD {
                Err(HandshakeError::TooLarge)
            } else {
                Ok(None)
            };
        };
        let head = &buf[..end];
        let consumed = end + 4;
        let mut rest = head;
        let bad = |l: &[u8]| l.iter().any(|&b| matches!(b, 0 | b'\r' | b'\n'));
        let first = next_line(&mut rest);
        let code = first
            .strip_prefix(b"HTTP/1.1 ")
            .filter(|r| r.len() >= 3 && r[..3].iter().all(u8::is_ascii_digit))
            .filter(|r| r.len() == 3 || r[3] == b' ')
            .filter(|_| !bad(first))
            .map(|r| {
                r[..3]
                    .iter()
                    .fold(0u16, |a, &d| a * 10 + u16::from(d - b'0'))
            })
            .ok_or(HandshakeError::Malformed)?;
        if code != 101 {
            return Err(HandshakeError::Status(code));
        }
        let (mut upgrade, mut connection) = (false, false);
        let mut ext: Option<Vec<u8>> = None;
        let (mut accept, mut proto): (Option<&[u8]>, Option<&[u8]>) = (None, None);
        let mut count = 0;
        while !rest.is_empty() {
            let l = next_line(&mut rest);
            count += 1;
            if count > MAX_HEADERS {
                return Err(HandshakeError::TooManyHeaders);
            }
            if bad(l) || matches!(l.first(), Some(b' ' | b'\t')) {
                return Err(HandshakeError::Malformed);
            }
            let colon = l.iter().position(|&b| b == b':');
            let colon = colon.ok_or(HandshakeError::Malformed)?;
            let (name, value) = (&l[..colon], trim(&l[colon + 1..]));
            if !is_token(name) {
                return Err(HandshakeError::Malformed);
            }
            let is = |n: &str| name.eq_ignore_ascii_case(n.as_bytes());
            let has = |t: &[u8]| {
                value
                    .split(|&b| b == b',')
                    .any(|x| trim(x).eq_ignore_ascii_case(t))
            };
            if is("upgrade") {
                if upgrade {
                    return Err(HandshakeError::DuplicateUpgrade);
                }
                if !value.eq_ignore_ascii_case(b"websocket") {
                    return Err(HandshakeError::MissingUpgrade);
                }
                upgrade = true;
            } else if is("connection") {
                connection |= has(b"upgrade");
            } else if is("sec-websocket-accept") {
                if accept.replace(value).is_some() {
                    return Err(HandshakeError::DuplicateAccept);
                }
            } else if is("sec-websocket-protocol") {
                if proto.replace(value).is_some() {
                    return Err(HandshakeError::DuplicateProtocol);
                }
            } else if is("sec-websocket-extensions") {
                // All such headers are one list.
                let e = ext.get_or_insert_with(Vec::new);
                if !e.is_empty() {
                    e.push(b',');
                }
                e.extend_from_slice(value);
            }
        }
        if !upgrade {
            return Err(HandshakeError::MissingUpgrade);
        }
        if !connection {
            return Err(HandshakeError::MissingConnection);
        }
        match accept {
            None => return Err(HandshakeError::MissingAccept),
            Some(a) if a != self.accept => return Err(HandshakeError::BadAccept),
            Some(_) => {}
        }
        let subprotocol = match proto {
            None => None,
            Some(p) => Some(
                self.protocols
                    .iter()
                    .find(|o| o.as_bytes() == p)
                    .ok_or(HandshakeError::ProtocolNotOffered)?
                    .clone(),
            ),
        };
        let deflate = match (ext, &self.offer) {
            (None, _) => None,
            // An answer with no element at all (empty, or only commas and white
            // space) is no extension, offered or not.
            (Some(e), _) if e.split(|&b| b == b',').all(|x| trim(x).is_empty()) => None,
            (Some(e), None) => {
                let named = e.split(|&b| b == b',').any(|x| {
                    let n = x.iter().position(|&b| b == b';').unwrap_or(x.len());
                    trim(&x[..n]).eq_ignore_ascii_case(deflate::NAME)
                });
                return Err(if named {
                    HandshakeError::ExtensionRefused
                } else {
                    HandshakeError::ExtensionNotOffered
                });
            }
            (Some(e), Some(offer)) => offer.accept(&e).map_err(|err| match err {
                deflate::ParamError::Extensions => HandshakeError::ExtensionNotOffered,
                _ => HandshakeError::BadDeflateParams,
            })?,
        };
        Ok(Some(Accepted {
            consumed,
            subprotocol,
            deflate,
        }))
    }
}
