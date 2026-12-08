//! permessage-deflate (RFC 7692): the offer, the check of the server's
//! answer, and the two codecs the [`Session`](crate::Session) puts on the
//! message payloads (compress and decompress go through RSV1, with the
//! `00 00 ff ff` tail of a sync flush taken off on the way out and put back on
//! the way in).
//!
//! What this end can honour, and what it declines:
//! - `server_max_window_bits` (the server's compressor window): any value from
//!   8 to 15 can be offered, because the inflater here always has the full
//!   32 KiB window, which reads a stream made with any smaller one. A value
//!   above what was offered, or outside 8..=15, is refused.
//! - `client_max_window_bits` (our compressor window): never offered. miniz_oxide
//!   compresses with a fixed 32 KiB window and cannot be held to less, so a
//!   smaller one could not be honoured; a reply that carries the parameter
//!   anyway (RFC 7692 7.1.2.2 forbids it unless offered) is refused.
//! - `client_no_context_takeover` and `server_no_context_takeover`: both ways.
//!   The RFC lets a server send either in its answer unasked, so an answer
//!   with one the offer did not carry is accepted and honoured.
//!
//! Decompression is the hostile side: the output of one message is held to
//! [`Limits::max_output`] and to `max_ratio` times the compressed size (plus a
//! small allowance), and is read in small pieces, so the memory is the output
//! so far and a few KiB, never the size a bomb claims. Deflate cannot go
//! beyond about 1032:1, so the ratio cap is the format's own and the output cap
//! is what bounds the memory.

use alloc::boxed::Box;
use alloc::vec::Vec;

use miniz_oxide::deflate::core::CompressorOxide;
use miniz_oxide::deflate::stream::deflate;
use miniz_oxide::inflate::stream::InflateState;
use miniz_oxide::inflate::stream::inflate;
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

/// The tail of a sync flush, left off the wire and put back on receipt.
pub const TAIL: [u8; 4] = [0x00, 0x00, 0xff, 0xff];

/// The extension's name.
pub const NAME: &[u8] = b"permessage-deflate";

/// Output allowed whatever the ratio, so small messages are not refused.
const ALLOWANCE: usize = 4096;

/// What the client offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Offer {
    /// Ask to compress each message on its own.
    pub client_no_context_takeover: bool,
    /// Ask the server to compress each message on its own.
    pub server_no_context_takeover: bool,
    /// Ask the server to use a window of at most this many bits (8 to 15).
    pub server_max_window_bits: Option<u8>,
}

/// What was agreed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Params {
    /// The client compresses each message on its own.
    pub client_no_context_takeover: bool,
    /// The server compresses each message on its own.
    pub server_no_context_takeover: bool,
    /// The window of the server's compressor, if it said.
    pub server_max_window_bits: Option<u8>,
}

/// Why the answer's parameters were not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamError {
    /// Not one `permessage-deflate` element.
    Extensions,
    /// A parameter that is not `name` or `name=value` of the right form, or one
    /// that is repeated or unknown.
    Syntax,
    /// A window of bits outside 8..=15, or above the one offered.
    WindowBits,
    /// `client_max_window_bits`: never offered, and not honoured.
    ClientWindowBits,
}

fn trim(mut s: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', r @ ..] = s {
        s = r;
    }
    while let [r @ .., b' ' | b'\t'] = s {
        s = r;
    }
    s
}

impl Offer {
    /// Window bits, when given, are 8 to 15.
    pub fn is_valid(&self) -> bool {
        self.server_max_window_bits
            .is_none_or(|b| (8..=15).contains(&b))
    }

    /// The `Sec-WebSocket-Extensions` value to send.
    pub fn header(&self) -> Vec<u8> {
        let mut v = NAME.to_vec();
        if self.client_no_context_takeover {
            v.extend_from_slice(b"; client_no_context_takeover");
        }
        if self.server_no_context_takeover {
            v.extend_from_slice(b"; server_no_context_takeover");
        }
        if let Some(b) = self.server_max_window_bits {
            v.extend_from_slice(b"; server_max_window_bits=");
            v.extend_from_slice(alloc::format!("{b}").as_bytes());
        }
        v
    }

    /// Reads the server's answer: the values of all its
    /// `Sec-WebSocket-Extensions` headers joined by commas.
    pub fn accept(&self, value: &[u8]) -> Result<Params, ParamError> {
        let mut elements = value.split(|&b| b == b',');
        let first = elements.next().unwrap_or(&[]);
        if elements.next().is_some() {
            return Err(ParamError::Extensions);
        }
        let mut parts = first.split(|&b| b == b';');
        let name = trim(parts.next().unwrap_or(&[]));
        if !name.eq_ignore_ascii_case(NAME) {
            return Err(ParamError::Extensions);
        }
        let mut p = Params::default();
        let (mut seen_c, mut seen_s, mut seen_w) = (false, false, false);
        for part in parts {
            let part = trim(part);
            let (n, v) = match part.iter().position(|&b| b == b'=') {
                Some(i) => (trim(&part[..i]), Some(trim(&part[i + 1..]))),
                None => (part, None),
            };
            let is = |t: &str| n.eq_ignore_ascii_case(t.as_bytes());
            if is("client_no_context_takeover") || is("server_no_context_takeover") {
                let seen = if is("client_no_context_takeover") {
                    &mut seen_c
                } else {
                    &mut seen_s
                };
                if v.is_some() || core::mem::replace(seen, true) {
                    return Err(ParamError::Syntax);
                }
                if is("client_no_context_takeover") {
                    p.client_no_context_takeover = true;
                } else {
                    p.server_no_context_takeover = true;
                }
            } else if is("server_max_window_bits") {
                if core::mem::replace(&mut seen_w, true) {
                    return Err(ParamError::Syntax);
                }
                let bits = window_bits(v.ok_or(ParamError::Syntax)?)?;
                if self.server_max_window_bits.is_some_and(|o| bits > o) {
                    return Err(ParamError::WindowBits);
                }
                p.server_max_window_bits = Some(bits);
            } else if is("client_max_window_bits") {
                return Err(ParamError::ClientWindowBits);
            } else {
                return Err(ParamError::Syntax);
            }
        }
        Ok(p)
    }
}

/// A window size: decimal digits with no leading zero, 8 to 15, in quotes or
/// not.
fn window_bits(v: &[u8]) -> Result<u8, ParamError> {
    let v = match v {
        [b'"', inner @ .., b'"'] => inner,
        v => v,
    };
    if v.is_empty() || v.len() > 2 || v[0] == b'0' || !v.iter().all(u8::is_ascii_digit) {
        return Err(ParamError::Syntax);
    }
    let n = v.iter().fold(0u8, |a, &d| a * 10 + (d - b'0'));
    if (8..=15).contains(&n) {
        Ok(n)
    } else {
        Err(ParamError::WindowBits)
    }
}

/// The compressing half: one sync-flushed stream over the connection, or one
/// per message.
pub struct Compressor {
    c: Box<CompressorOxide>,
    per_message: bool,
}

impl Compressor {
    pub fn new(no_context_takeover: bool) -> Compressor {
        let mut c = Box::<CompressorOxide>::default();
        c.set_format_and_level(DataFormat::Raw, 6);
        Compressor {
            c,
            per_message: no_context_takeover,
        }
    }

    /// Compresses `data` as the next piece of a message, ended by a sync flush.
    /// The last piece loses the tail `00 00 ff ff`, and a compressor with no
    /// context takeover starts over after it. `None` if the compressor failed.
    pub fn piece(&mut self, data: &[u8], last: bool) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        let mut rest = data;
        loop {
            let r = deflate(&mut self.c, rest, &mut buf, MZFlush::Sync);
            r.status.ok()?;
            rest = &rest[r.bytes_consumed..];
            out.extend_from_slice(&buf[..r.bytes_written]);
            if rest.is_empty() && r.bytes_written < buf.len() {
                break;
            }
        }
        if last {
            if !out.ends_with(&TAIL) {
                return None;
            }
            out.truncate(out.len() - TAIL.len());
            if self.per_message {
                self.c.reset();
            }
        }
        Some(out)
    }
}

/// Why a message did not inflate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InflateError {
    /// More than the output cap.
    TooBig,
    /// More than the ratio to the compressed size allows.
    Ratio,
    /// Not valid deflate, or cut short.
    Bad,
}

/// The limits on one message's output.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// The most octets one message may inflate to.
    pub max_output: usize,
    /// The most output per octet of compressed input (plus a small allowance).
    pub max_ratio: usize,
}

/// The decompressing half.
pub struct Decompressor {
    s: Box<InflateState>,
    probe: Box<InflateState>,
    per_message: bool,
}

enum Run {
    More,
    Ended,
}

impl Decompressor {
    pub fn new(no_context_takeover: bool) -> Decompressor {
        Decompressor {
            s: InflateState::new_boxed(DataFormat::Raw),
            probe: InflateState::new_boxed(DataFormat::Raw),
            per_message: no_context_takeover,
        }
    }

    /// Inflates one whole message (its payload, the tail not yet put back) onto
    /// `out`, which must be empty.
    pub fn message(
        &mut self,
        payload: &[u8],
        out: &mut Vec<u8>,
        l: &Limits,
    ) -> Result<(), InflateError> {
        let cap = l.max_output.min(
            payload
                .len()
                .saturating_mul(l.max_ratio)
                .saturating_add(ALLOWANCE),
        );
        let by_ratio = cap < l.max_output;
        let limit = |n: usize| {
            if n <= cap {
                Ok(())
            } else if by_ratio {
                Err(InflateError::Ratio)
            } else {
                Err(InflateError::TooBig)
            }
        };
        let mut ended = matches!(self.run(payload, out, &limit)?, Run::Ended);
        if !ended {
            ended = matches!(self.run(&TAIL, out, &limit)?, Run::Ended);
        }
        if ended {
            // BFINAL: that stream is over, and the next message starts a new one.
            self.s.reset(DataFormat::Raw);
            return Ok(());
        }
        // After the tail the stream must stand between blocks: a final empty
        // block, tried on a copy, ends it with no output. Mid-block (a
        // truncated message) it does not.
        self.probe.clone_from(&self.s);
        let mut none = [0u8; 8];
        let r = inflate(
            &mut self.probe,
            &[1, 0, 0, 0xff, 0xff],
            &mut none,
            MZFlush::None,
        );
        if !(r.status == Ok(MZStatus::StreamEnd) && r.bytes_written == 0) {
            return Err(InflateError::Bad);
        }
        if self.per_message {
            self.s.reset(DataFormat::Raw);
        }
        Ok(())
    }

    fn run(
        &mut self,
        mut input: &[u8],
        out: &mut Vec<u8>,
        limit: &dyn Fn(usize) -> Result<(), InflateError>,
    ) -> Result<Run, InflateError> {
        let mut buf = [0u8; 4096];
        loop {
            let r = inflate(&mut self.s, input, &mut buf, MZFlush::None);
            input = &input[r.bytes_consumed..];
            out.extend_from_slice(&buf[..r.bytes_written]);
            limit(out.len())?;
            match r.status {
                Ok(MZStatus::StreamEnd) => return Ok(Run::Ended),
                Ok(_) => {}
                // No progress for want of input: this piece is done.
                Err(MZError::Buf) => return Ok(Run::More),
                Err(_) => return Err(InflateError::Bad),
            }
            if input.is_empty() && r.bytes_written == 0 {
                return Ok(Run::More);
            }
        }
    }
}
