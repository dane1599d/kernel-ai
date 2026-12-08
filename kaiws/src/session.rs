//! The frame layer of one connection: what may follow what (RFC 6455 sections
//! 5.4 and 5.5), messages put back together from fragments, the close
//! handshake (section 7), and the frames to send.

use alloc::vec::Vec;

use crate::deflate::{self, Compressor, Decompressor, InflateError};
use crate::frame::{self, BadLength};

/// Which end this is. A client masks what it sends and refuses masked frames;
/// a server does the opposite.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Client,
    Server,
}

/// The kind of a data message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Binary,
}

/// Limits and what was agreed.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// The most octets of one message, all fragments together. A frame that
    /// would pass it is refused from its header, before its payload is read.
    pub max_message: usize,
    /// With permessage-deflate: the most octets per octet of compressed
    /// message that it may inflate to (plus a small allowance). The most a
    /// message may inflate to is [`Config::max_message`] too.
    pub max_ratio: usize,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            max_message: 1 << 20,
            // Deflate itself cannot pass about 1032 to 1.
            max_ratio: 1100,
        }
    }
}

/// What the peer did wrong, besides the close code to answer with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A reserved bit that was not agreed: any without permessage-deflate;
    /// with it RSV2 and RSV3, and RSV1 on a control or continuation frame.
    Rsv,
    /// An opcode that is not defined.
    Opcode,
    /// A control frame of more than 125 octets.
    ControlTooLong,
    /// A control frame with FIN clear.
    ControlFragmented,
    /// A 64-bit length with the top bit set.
    LengthTopBit,
    /// A length not in its shortest form.
    LengthNotShortest,
    /// A masked frame to a client.
    Masked,
    /// An unmasked frame to a server.
    Unmasked,
    /// A continuation frame with no message started.
    ContinuationWithoutStart,
    /// A text or binary frame while a fragmented message is open.
    StartDuringMessage,
    /// A message over [`Config::max_message`], compressed or inflated.
    MessageTooBig,
    /// A compressed message that inflates to more than [`Config::max_ratio`]
    /// times its size.
    InflateRatio,
    /// A compressed message that is not valid deflate, or is cut short.
    BadDeflate,
    /// Text that is not UTF-8.
    BadUtf8,
    /// A close frame of one octet.
    ClosePayload,
    /// A close code that may not be on the wire.
    CloseCode,
    /// A close reason that is not UTF-8.
    CloseReasonUtf8,
    /// Octets after the peer's close frame.
    DataAfterClose,
}

/// A protocol failure: the close code to send (1002, 1007 or 1009) and why.
/// The session refuses all later input. If our close frame was sent already
/// there is nothing more to send (RFC 6455 section 5.5.1: nothing follows a
/// close): the failure then only means "drop the connection".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failure {
    pub code: u16,
    pub why: Why,
}

fn fail(why: Why) -> Failure {
    let code = match why {
        Why::BadUtf8 | Why::CloseReasonUtf8 | Why::BadDeflate => 1007,
        Why::MessageTooBig | Why::InflateRatio => 1009,
        _ => 1002,
    };
    Failure { code, why }
}

/// Something the peer sent, borrowed from the session until the next
/// [`Session::recv`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event<'a> {
    /// A whole message; a text one is valid UTF-8.
    Message {
        kind: Kind,
        data: &'a [u8],
    },
    Ping(&'a [u8]),
    Pong(&'a [u8]),
    /// The peer's close: the code (none if the frame had no payload) and the
    /// reason. Answer with [`Session::close`] unless it was sent already.
    Close {
        code: Option<u16>,
        reason: &'a str,
    },
}

/// Why something cannot be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    /// A close frame was sent already; nothing may follow it.
    Closing,
    /// A control payload over 125 octets.
    ControlTooLong,
    /// A close code that may not be sent, or a reason with no code.
    BadCloseCode,
    /// A text or binary message start while a fragmented one is open, or a
    /// continuation of another kind.
    MessageOpen,
    /// The compressor failed (it should not).
    Deflate,
}

/// A close code that may be sent or received (RFC 6455 section 7.4).
pub fn valid_close_code(c: u16) -> bool {
    matches!(c, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

#[derive(Clone, Copy)]
struct Cur {
    fin: bool,
    opcode: u8,
    mask: Option<[u8; 4]>,
    left: u64,
    pos: usize,
}

enum Step {
    Need,
    Message(Kind),
    Ping,
    Pong,
    Close(Option<u16>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Out {
    Nothing,
    Message,
    Control,
}

/// The permessage-deflate state of a session.
struct Deflate {
    tx: Compressor,
    rx: Decompressor,
    /// The inflated message, while it is the event's data.
    plain: Vec<u8>,
}

/// One end of a WebSocket connection, after the handshake.
pub struct Session {
    role: Role,
    cfg: Config,
    hdr: [u8; frame::MAX_HEADER],
    hdr_n: usize,
    cur: Option<Cur>,
    msg: Vec<u8>,
    deflate: Option<Deflate>,
    /// The message in progress is compressed (RSV1 on its first frame).
    compressed: bool,
    kind: Option<Kind>,
    checked: usize,
    ctl: [u8; 125],
    ctl_n: usize,
    out: Out,
    failed: Option<Failure>,
    rx_closed: bool,
    tx_closed: bool,
    tx_open: Option<Kind>,
}

impl Session {
    pub fn new(role: Role, cfg: Config) -> Session {
        Session::build(role, cfg, None)
    }

    /// A session with permessage-deflate agreed as `params`.
    pub fn with_deflate(role: Role, cfg: Config, params: deflate::Params) -> Session {
        let (mine, theirs) = match role {
            Role::Client => (
                params.client_no_context_takeover,
                params.server_no_context_takeover,
            ),
            Role::Server => (
                params.server_no_context_takeover,
                params.client_no_context_takeover,
            ),
        };
        // A server compresses within the window it told the client of; a client
        // never offered one, so it uses the whole 32 KiB.
        let window = match role {
            Role::Server => params.server_max_window_bits.unwrap_or(15),
            Role::Client => 15,
        };
        let d = Deflate {
            tx: Compressor::new(mine, window),
            rx: Decompressor::new(theirs),
            plain: Vec::new(),
        };
        Session::build(role, cfg, Some(d))
    }

    fn build(role: Role, cfg: Config, deflate: Option<Deflate>) -> Session {
        Session {
            role,
            cfg,
            hdr: [0; frame::MAX_HEADER],
            hdr_n: 0,
            cur: None,
            msg: Vec::new(),
            deflate,
            compressed: false,
            kind: None,
            checked: 0,
            ctl: [0; 125],
            ctl_n: 0,
            out: Out::Nothing,
            failed: None,
            rx_closed: false,
            tx_closed: false,
            tx_open: None,
        }
    }

    /// Octets of message held now (the frames of the message as they came, and
    /// with permessage-deflate the inflated message as well), and the capacity
    /// behind them. Each is never past [`Config::max_message`], so the two
    /// together are not past twice that. permessage-deflate also keeps state of
    /// a fixed size for the session (a few hundred KiB: the compressor, and an
    /// inflater and its copy for the truncation check).
    pub fn buffered(&self) -> usize {
        self.msg.len() + self.deflate.as_ref().map_or(0, |d| d.plain.len())
    }

    pub fn capacity(&self) -> usize {
        self.msg.capacity() + self.deflate.as_ref().map_or(0, |d| d.plain.capacity())
    }

    /// Both close frames have been sent and received.
    pub fn is_closed(&self) -> bool {
        self.rx_closed && self.tx_closed
    }

    /// The unvalidated tail of a text message: octets held that wait for the
    /// rest of a split character, never more than 3. A compressed message is
    /// checked once it is inflated, so it has none.
    pub fn unchecked(&self) -> usize {
        match self.compressed {
            true => 0,
            false => self.msg.len() - self.checked,
        }
    }

    /// The peer's close frame arrived.
    pub fn close_received(&self) -> bool {
        self.rx_closed
    }

    /// Reads from `input`: the octets used and, when one completed, the next
    /// thing the peer sent. It stops after one event, so call again with the
    /// rest; with no event, all of `input` was used. A [`Failure`] is final.
    pub fn recv(&mut self, input: &[u8]) -> Result<(usize, Option<Event<'_>>), Failure> {
        if let Some(f) = self.failed {
            return Err(f);
        }
        match self.out {
            Out::Message => {
                self.msg.clear();
                if let Some(d) = &mut self.deflate {
                    d.plain.clear();
                }
                self.compressed = false;
                self.kind = None;
                self.checked = 0;
            }
            Out::Control => self.ctl_n = 0,
            Out::Nothing => {}
        }
        self.out = Out::Nothing;
        let mut used = 0;
        while used < input.len() {
            let (n, step) = match self.step(&input[used..]) {
                Ok(s) => s,
                Err(f) => {
                    self.failed = Some(f);
                    return Err(f);
                }
            };
            used += n;
            let ev = match step {
                Step::Need => continue,
                Step::Message(kind) => {
                    self.out = Out::Message;
                    let data = match &self.deflate {
                        Some(d) if self.compressed => &d.plain,
                        _ => &self.msg,
                    };
                    Event::Message { kind, data }
                }
                Step::Ping => {
                    self.out = Out::Control;
                    Event::Ping(&self.ctl[..self.ctl_n])
                }
                Step::Pong => {
                    self.out = Out::Control;
                    Event::Pong(&self.ctl[..self.ctl_n])
                }
                Step::Close(code) => {
                    self.out = Out::Control;
                    let reason = core::str::from_utf8(&self.ctl[2.min(self.ctl_n)..self.ctl_n]);
                    Event::Close {
                        code,
                        reason: reason.unwrap_or(""),
                    }
                }
            };
            return Ok((used, Some(ev)));
        }
        Ok((used, None))
    }

    fn step(&mut self, inp: &[u8]) -> Result<(usize, Step), Failure> {
        if self.rx_closed {
            return Err(fail(Why::DataAfterClose));
        }
        let Some(mut cur) = self.cur else {
            return self.header(inp);
        };
        let n = cur.left.min(inp.len() as u64) as usize;
        self.take(&cur, &inp[..n])?;
        cur.left -= n as u64;
        cur.pos += n;
        if cur.left > 0 {
            self.cur = Some(cur);
            return Ok((n, Step::Need));
        }
        self.cur = None;
        Ok((n, self.complete(&cur)?))
    }

    fn header(&mut self, inp: &[u8]) -> Result<(usize, Step), Failure> {
        let mut used = 0;
        let (h, _) = loop {
            match frame::parse(&self.hdr[..self.hdr_n]) {
                Ok(Some(p)) => break p,
                Ok(None) => {
                    let Some(&b) = inp.get(used) else {
                        return Ok((used, Step::Need));
                    };
                    self.hdr[self.hdr_n] = b;
                    self.hdr_n += 1;
                    used += 1;
                }
                Err(BadLength::TopBit) => return Err(fail(Why::LengthTopBit)),
                Err(BadLength::NotShortest) => return Err(fail(Why::LengthNotShortest)),
            }
        };
        self.hdr_n = 0;
        // RSV1 marks a compressed message on its first frame, when
        // permessage-deflate was agreed; every other reserved bit is an error.
        let rsv1 = h.rsv & 0b100 != 0;
        let may = self.deflate.is_some() && matches!(h.opcode, frame::TEXT | frame::BINARY);
        if h.rsv & 0b011 != 0 || (rsv1 && !may) {
            return Err(fail(Why::Rsv));
        }
        match (self.role, h.mask.is_some()) {
            (Role::Client, true) => return Err(fail(Why::Masked)),
            (Role::Server, false) => return Err(fail(Why::Unmasked)),
            _ => {}
        }
        match h.opcode {
            frame::TEXT | frame::BINARY => {
                if self.kind.is_some() {
                    return Err(fail(Why::StartDuringMessage));
                }
                let k = if h.opcode == frame::TEXT {
                    Kind::Text
                } else {
                    Kind::Binary
                };
                self.kind = Some(k);
                self.compressed = rsv1;
            }
            frame::CONTINUATION => {
                if self.kind.is_none() {
                    return Err(fail(Why::ContinuationWithoutStart));
                }
            }
            frame::CLOSE | frame::PING | frame::PONG => {
                if !h.fin {
                    return Err(fail(Why::ControlFragmented));
                }
                if h.len > 125 {
                    return Err(fail(Why::ControlTooLong));
                }
            }
            _ => return Err(fail(Why::Opcode)),
        }
        if h.opcode < 8 && self.msg.len() as u64 + h.len > self.cfg.max_message as u64 {
            return Err(fail(Why::MessageTooBig));
        }
        let cur = Cur {
            fin: h.fin,
            opcode: h.opcode,
            mask: h.mask,
            left: h.len,
            pos: 0,
        };
        if h.len == 0 {
            return Ok((used, self.complete(&cur)?));
        }
        self.cur = Some(cur);
        Ok((used, Step::Need))
    }

    /// Appends payload octets of the frame `cur` to its buffer, unmasked.
    fn take(&mut self, cur: &Cur, chunk: &[u8]) -> Result<(), Failure> {
        let buf = if cur.opcode >= 8 {
            let at = self.ctl_n;
            self.ctl[at..at + chunk.len()].copy_from_slice(chunk);
            self.ctl_n += chunk.len();
            &mut self.ctl[at..at + chunk.len()]
        } else {
            let at = self.msg.len();
            let need = at + chunk.len();
            let cap = self.msg.capacity();
            if need > cap {
                let target = need.max(2 * cap).max(64).min(self.cfg.max_message);
                self.msg.reserve_exact(target - at);
            }
            self.msg.extend_from_slice(chunk);
            &mut self.msg[at..]
        };
        if let Some(k) = cur.mask {
            frame::apply_mask(buf, k, cur.pos);
        }
        if cur.opcode < 8 && self.kind == Some(Kind::Text) && !self.compressed {
            // Validate as it arrives; at most 3 octets of a split character
            // wait for the next piece.
            match core::str::from_utf8(&self.msg[self.checked..]) {
                Ok(_) => self.checked = self.msg.len(),
                Err(e) if e.error_len().is_none() => self.checked += e.valid_up_to(),
                Err(_) => return Err(fail(Why::BadUtf8)),
            }
        }
        Ok(())
    }

    fn complete(&mut self, cur: &Cur) -> Result<Step, Failure> {
        match cur.opcode {
            frame::PING => Ok(Step::Ping),
            frame::PONG => Ok(Step::Pong),
            frame::CLOSE => {
                let code = match self.ctl_n {
                    0 => None,
                    1 => return Err(fail(Why::ClosePayload)),
                    _ => {
                        let c = u16::from_be_bytes([self.ctl[0], self.ctl[1]]);
                        if !valid_close_code(c) {
                            return Err(fail(Why::CloseCode));
                        }
                        if core::str::from_utf8(&self.ctl[2..self.ctl_n]).is_err() {
                            return Err(fail(Why::CloseReasonUtf8));
                        }
                        Some(c)
                    }
                };
                self.rx_closed = true;
                Ok(Step::Close(code))
            }
            _ if !cur.fin => Ok(Step::Need),
            _ => {
                let kind = self.kind.unwrap_or(Kind::Binary);
                if self.compressed {
                    let l = deflate::Limits {
                        max_output: self.cfg.max_message,
                        max_ratio: self.cfg.max_ratio,
                    };
                    let Some(d) = &mut self.deflate else {
                        return Err(fail(Why::Rsv));
                    };
                    d.plain.clear();
                    d.rx.message(&self.msg, &mut d.plain, &l)
                        .map_err(|e| match e {
                            InflateError::TooBig => fail(Why::MessageTooBig),
                            InflateError::Ratio => fail(Why::InflateRatio),
                            InflateError::Bad => fail(Why::BadDeflate),
                        })?;
                    if kind == Kind::Text && core::str::from_utf8(&d.plain).is_err() {
                        return Err(fail(Why::BadUtf8));
                    }
                } else if kind == Kind::Text && self.checked != self.msg.len() {
                    return Err(fail(Why::BadUtf8));
                }
                Ok(Step::Message(kind))
            }
        }
    }

    fn mask_for(&self, mask: [u8; 4]) -> Option<[u8; 4]> {
        (self.role == Role::Client).then_some(mask)
    }

    /// Appends one fragment of a message to `out`: the first one of a message
    /// opens it, `fin` ends it. Control frames may go between fragments. A
    /// client masks with `mask` (a fresh unpredictable key each frame); a
    /// server ignores it. The fragments of a text message must together be
    /// UTF-8.
    pub fn fragment(
        &mut self,
        out: &mut Vec<u8>,
        kind: Kind,
        fin: bool,
        payload: &[u8],
        mask: [u8; 4],
    ) -> Result<(), SendError> {
        if self.tx_closed {
            return Err(SendError::Closing);
        }
        let opcode = match (self.tx_open, kind) {
            (None, Kind::Text) => frame::TEXT,
            (None, Kind::Binary) => frame::BINARY,
            (Some(k), _) if k == kind => frame::CONTINUATION,
            _ => return Err(SendError::MessageOpen),
        };
        let mask = self.mask_for(mask);
        match &mut self.deflate {
            // RSV1 on the first frame of a message; each piece is a sync-flushed
            // part of one stream, and the last loses its tail.
            Some(d) => {
                let piece = d.tx.piece(payload, fin).ok_or(SendError::Deflate)?;
                let rsv = if opcode == frame::CONTINUATION {
                    0
                } else {
                    0b100
                };
                frame::write_rsv(out, fin, rsv, opcode, piece, mask);
            }
            None => frame::write(out, fin, opcode, payload, mask),
        }
        self.tx_open = if fin { None } else { Some(kind) };
        Ok(())
    }

    /// A whole text message (not while a fragmented one is open).
    pub fn text(&mut self, out: &mut Vec<u8>, s: &str, mask: [u8; 4]) -> Result<(), SendError> {
        if self.tx_open.is_some() {
            return Err(SendError::MessageOpen);
        }
        self.fragment(out, Kind::Text, true, s.as_bytes(), mask)
    }

    /// A whole binary message (not while a fragmented one is open).
    pub fn binary(&mut self, out: &mut Vec<u8>, d: &[u8], mask: [u8; 4]) -> Result<(), SendError> {
        if self.tx_open.is_some() {
            return Err(SendError::MessageOpen);
        }
        self.fragment(out, Kind::Binary, true, d, mask)
    }

    fn control(
        &mut self,
        out: &mut Vec<u8>,
        op: u8,
        d: &[u8],
        m: [u8; 4],
    ) -> Result<(), SendError> {
        if self.tx_closed {
            return Err(SendError::Closing);
        }
        if d.len() > 125 {
            return Err(SendError::ControlTooLong);
        }
        frame::write(out, true, op, d, self.mask_for(m));
        Ok(())
    }

    pub fn ping(&mut self, out: &mut Vec<u8>, d: &[u8], mask: [u8; 4]) -> Result<(), SendError> {
        self.control(out, frame::PING, d, mask)
    }

    /// The answer to a ping carries its payload.
    pub fn pong(&mut self, out: &mut Vec<u8>, d: &[u8], mask: [u8; 4]) -> Result<(), SendError> {
        self.control(out, frame::PONG, d, mask)
    }

    /// The close frame, once: nothing may be sent after it. To answer a
    /// protocol [`Failure`] send its `code`; to answer the peer's close send
    /// its code back. After a failure that came when this was sent already,
    /// there is no one to answer: drop the connection.
    pub fn close(
        &mut self,
        out: &mut Vec<u8>,
        code: Option<u16>,
        reason: &str,
        mask: [u8; 4],
    ) -> Result<(), SendError> {
        let mut p = Vec::new();
        match code {
            Some(c) if valid_close_code(c) => {
                p.extend_from_slice(&c.to_be_bytes());
                p.extend_from_slice(reason.as_bytes());
            }
            None if reason.is_empty() => {}
            _ => return Err(SendError::BadCloseCode),
        }
        self.control(out, frame::CLOSE, &p, mask)?;
        self.tx_closed = true;
        Ok(())
    }
}
