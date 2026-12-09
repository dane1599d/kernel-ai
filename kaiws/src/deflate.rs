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
//! - `server_max_window_bits` as the sender: a [`Session`](crate::Session) in
//!   the server role compresses with matches at distance 1 only (runs) when the
//!   window is under 15 bits, which every window of 8 bits or more holds. That
//!   is all miniz_oxide can promise: its `with_params` turns a smaller window
//!   into level 1, whose fast path does not say how far back it reaches. So a
//!   smaller window costs compression, not correctness.
//! - `client_max_window_bits` (our compressor window as a client): never
//!   offered, since nothing here needs it, so a reply that carries it (RFC 7692
//!   7.1.2.2 forbids it unless offered) is refused.
//! - `client_no_context_takeover` and `server_no_context_takeover`: both ways.
//!   An offered `client_no_context_takeover` binds the client whether or not
//!   the answer repeats it (7.1.1.2: it is the client's promise). The RFC lets
//!   a server send either in its answer unasked, so an answer with one the
//!   offer did not carry is accepted and honoured.
//!
//! Decompression is the hostile side: the output of one message is held to
//! [`Limits::max_output`] and to `max_ratio` times the compressed size (plus a
//! small allowance), and is read in 4 KiB pieces, each counted before it is
//! added and the buffer grown by exactly what is needed (never past the cap),
//! so the memory is the output so far and a few KiB, never the size a bomb
//! claims. Deflate cannot go beyond about 1032:1, so the ratio cap is the
//! format's own and the output cap is what bounds the memory.
//!
//! Each compressed message also has a fixed cost, whatever its size: the
//! truncation probe copies the inflater (about 43 KB) unless the stream starts
//! over after every message, and no context takeover resets the compressor
//! (about 300 KB) or the inflater's window (32 KiB) each time. A session holds a
//! compressor and two inflaters, a few hundred KiB, besides its message buffers.

use alloc::boxed::Box;
use alloc::vec::Vec;

use miniz_oxide::deflate::core::{
    CompressionStrategy, CompressorOxide, create_comp_flags_from_zip_params,
};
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
    /// `Sec-WebSocket-Extensions` headers joined by commas. Empty list
    /// elements are ignored (RFC 6455 section 9.1), so an answer with no
    /// element is `Ok(None)`: the server declined. Parameters: what the server
    /// said, except `client_no_context_takeover`, which holds if it was offered
    /// whether or not the answer repeats it.
    pub fn accept(&self, value: &[u8]) -> Result<Option<Params>, ParamError> {
        let mut elements = value
            .split(|&b| b == b',')
            .map(trim)
            .filter(|e| !e.is_empty());
        let Some(first) = elements.next() else {
            return Ok(None);
        };
        if elements.next().is_some() {
            return Err(ParamError::Extensions);
        }
        let mut parts = first.split(|&b| b == b';');
        let name = trim(parts.next().unwrap_or(&[]));
        if !name.eq_ignore_ascii_case(NAME) {
            return Err(ParamError::Extensions);
        }
        let mut p = Params {
            client_no_context_takeover: self.client_no_context_takeover,
            ..Params::default()
        };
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
        Ok(Some(p))
    }
}

/// A window size: decimal digits with no leading zero, 8 to 15, in quotes or
/// not (a quoted string may escape any character with a backslash).
fn window_bits(v: &[u8]) -> Result<u8, ParamError> {
    let mut digits = [0u8; 4];
    let mut n = 0;
    let mut put = |b: u8| {
        if n < digits.len() {
            digits[n] = b;
        }
        n += 1;
    };
    match v {
        [b'"', inner @ .., b'"'] => {
            let mut it = inner.iter();
            while let Some(&b) = it.next() {
                put(if b == b'\\' {
                    *it.next().ok_or(ParamError::Syntax)?
                } else {
                    b
                });
            }
        }
        v => v.iter().for_each(|&b| put(b)),
    }
    let v = &digits[..n.min(digits.len())];
    if v.is_empty() || n > 2 || v[0] == b'0' || !v.iter().all(u8::is_ascii_digit) {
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
/// per message (which starts the compressor over: about 300 KB rewritten each
/// time).
pub struct Compressor {
    c: Box<CompressorOxide>,
    per_message: bool,
    /// The compressed piece, kept for the next one.
    out: Vec<u8>,
}

impl Compressor {
    /// A compressor whose matches reach back no further than `window_bits`
    /// (8 to 15) allow: with 15 the whole 32 KiB, with less runs only (matches
    /// at distance 1).
    pub fn new(no_context_takeover: bool, window_bits: u8) -> Compressor {
        let strategy = match window_bits {
            15.. => CompressionStrategy::Default,
            _ => CompressionStrategy::RLE,
        };
        let flags = create_comp_flags_from_zip_params(6, -15, strategy as i32);
        Compressor {
            c: Box::new(CompressorOxide::new(flags)),
            per_message: no_context_takeover,
            out: Vec::new(),
        }
    }

    /// Compresses `data` as the next piece of a message, ended by a sync flush.
    /// The last piece loses the tail `00 00 ff ff`, and a compressor with no
    /// context takeover starts over after it. The result is held until the next
    /// call; `None` if the compressor failed.
    pub fn piece(&mut self, data: &[u8], last: bool) -> Option<&[u8]> {
        self.out.clear();
        // The scratch keeps what a big message grew it to only up to 64 KiB.
        self.out.shrink_to(64 * 1024);
        let mut rest = data;
        loop {
            let at = self.out.len();
            self.out.resize(at + 4096, 0);
            let r = deflate(&mut self.c, rest, &mut self.out[at..], MZFlush::Sync);
            self.out.truncate(at + r.bytes_written);
            r.status.ok()?;
            rest = &rest[r.bytes_consumed..];
            if rest.is_empty() && r.bytes_written < 4096 {
                break;
            }
        }
        if last {
            if !self.out.ends_with(&TAIL) {
                return None;
            }
            self.out.truncate(self.out.len() - TAIL.len());
            if self.per_message {
                self.c.reset();
            }
        }
        Some(&self.out)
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

/// The cap one message's output is held to, and why it is that one.
#[derive(Clone, Copy)]
struct Cap {
    max: usize,
    by_ratio: bool,
}

impl Cap {
    fn check(&self, n: usize) -> Result<(), InflateError> {
        match (n <= self.max, self.by_ratio) {
            (true, _) => Ok(()),
            (false, true) => Err(InflateError::Ratio),
            (false, false) => Err(InflateError::TooBig),
        }
    }
}

/// The decompressing half.
pub struct Decompressor {
    s: Box<InflateState>,
    /// A copy of `s` for the truncation probe, made when first needed.
    probe: Option<Box<InflateState>>,
    per_message: bool,
    buf: Box<[u8; 4096]>,
}

enum Run {
    More,
    Ended,
}

impl Decompressor {
    pub fn new(no_context_takeover: bool) -> Decompressor {
        Decompressor {
            s: InflateState::new_boxed(DataFormat::Raw),
            probe: None,
            per_message: no_context_takeover,
            buf: Box::new([0; 4096]),
        }
    }

    /// Inflates one whole message (its payload, the tail not yet put back) onto
    /// `out`, which must be empty. A final block (BFINAL) in the middle of the
    /// payload does not end it: the blocks after it are read, and the window
    /// is kept (RFC 7692 7.2.2) unless the stream starts over after every
    /// message. A payload that ends with a final block and nothing after needs
    /// no tail.
    pub fn message(
        &mut self,
        payload: &[u8],
        out: &mut Vec<u8>,
        l: &Limits,
    ) -> Result<(), InflateError> {
        let max = l.max_output.min(
            payload
                .len()
                .saturating_mul(l.max_ratio)
                .saturating_add(ALLOWANCE),
        );
        let cap = Cap {
            max,
            by_ratio: max < l.max_output,
        };
        let mut input = payload;
        let mut finished = false;
        loop {
            match self.run(&mut input, out, cap)? {
                Run::More => break,
                Run::Ended => {
                    // A final block ends a stream, not the window: the next
                    // block starts a stream that sees what came before.
                    self.s.decompressor().init();
                    if input.is_empty() {
                        finished = true;
                        break;
                    }
                }
            }
        }
        if !finished {
            let mut tail: &[u8] = &TAIL;
            while let Run::Ended = self.run(&mut tail, out, cap)? {
                self.s.decompressor().init();
                if tail.is_empty() {
                    break;
                }
            }
            // After the tail the stream must stand between blocks: a final
            // empty block, tried on a copy of the state (or on the state itself
            // when it starts over next), ends it with no output. Mid-block (a
            // truncated message) it does not.
            let mut none = [0u8; 8];
            let final_empty = [1, 0, 0, 0xff, 0xff];
            let r = if self.per_message {
                inflate(&mut self.s, &final_empty, &mut none, MZFlush::None)
            } else {
                let probe = self
                    .probe
                    .get_or_insert_with(|| InflateState::new_boxed(DataFormat::Raw));
                probe.clone_from(&self.s);
                inflate(probe, &final_empty, &mut none, MZFlush::None)
            };
            if !(r.status == Ok(MZStatus::StreamEnd) && r.bytes_written == 0) {
                return Err(InflateError::Bad);
            }
        }
        if self.per_message {
            self.s.reset(DataFormat::Raw);
        }
        Ok(())
    }

    /// Inflates `input` onto `out`, leaving what the stream did not take.
    fn run(&mut self, input: &mut &[u8], out: &mut Vec<u8>, cap: Cap) -> Result<Run, InflateError> {
        loop {
            let r = inflate(&mut self.s, input, &mut self.buf[..], MZFlush::None);
            *input = &input[r.bytes_consumed..];
            let n = r.bytes_written;
            // Count before it is added, and grow by what is needed.
            cap.check(out.len().saturating_add(n))?;
            if out.len() + n > out.capacity() {
                let want = (out.len() + n)
                    .max(2 * out.capacity())
                    .max(256)
                    .min(cap.max);
                out.reserve_exact(want - out.len());
            }
            out.extend_from_slice(&self.buf[..n]);
            match r.status {
                Ok(MZStatus::StreamEnd) => return Ok(Run::Ended),
                Ok(_) => {}
                // No progress for want of input: this piece is done.
                Err(MZError::Buf) => return Ok(Run::More),
                Err(_) => return Err(InflateError::Bad),
            }
            if input.is_empty() && n == 0 {
                return Ok(Run::More);
            }
        }
    }
}
