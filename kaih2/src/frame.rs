//! The frame layer (RFC 9113 4 and 6): a 9-octet header and a payload, parsed
//! from a buffer that may hold less than a whole frame, and written for all ten
//! types.

use alloc::vec::Vec;

use crate::Code;
use crate::fail::{Failure, conn};
use crate::settings;

/// The client connection preface (3.4).
pub const PREFACE: &[u8; 24] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
pub const HEADER_LEN: usize = 9;

pub const END_STREAM: u8 = 0x1;
pub const ACK: u8 = 0x1;
pub const END_HEADERS: u8 = 0x4;
pub const PADDED: u8 = 0x8;
pub const PRIORITY_FLAG: u8 = 0x20;

pub const DATA: u8 = 0;
pub const HEADERS: u8 = 1;
pub const PRIORITY: u8 = 2;
pub const RST_STREAM: u8 = 3;
pub const SETTINGS: u8 = 4;
pub const PUSH_PROMISE: u8 = 5;
pub const PING: u8 = 6;
pub const GOAWAY: u8 = 7;
pub const WINDOW_UPDATE: u8 = 8;
pub const CONTINUATION: u8 = 9;

/// The priority fields of HEADERS and PRIORITY (deprecated by RFC 9113, still
/// parsed and written).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Priority {
    pub dependency: u32,
    pub exclusive: bool,
    /// The wire value; the weight is this plus one.
    pub weight: u8,
}

/// The entries of a SETTINGS frame, already checked by [`decode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entries<'a>(&'a [u8]);

impl<'a> Entries<'a> {
    pub fn iter(&self) -> impl Iterator<Item = (u16, u32)> + 'a {
        self.0.as_chunks::<6>().0.iter().map(|c| {
            (
                u16::from_be_bytes([c[0], c[1]]),
                u32::from_be_bytes([c[2], c[3], c[4], c[5]]),
            )
        })
    }

    pub fn len(&self) -> usize {
        self.0.len() / 6
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// One parsed frame. Payloads are borrowed from the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frame<'a> {
    Data {
        stream: u32,
        end_stream: bool,
        data: &'a [u8],
        /// What flow control counts: the whole payload, padding included.
        flow_len: u32,
    },
    Headers {
        stream: u32,
        end_stream: bool,
        end_headers: bool,
        priority: Option<Priority>,
        fragment: &'a [u8],
    },
    Priority {
        stream: u32,
        priority: Priority,
    },
    RstStream {
        stream: u32,
        code: Code,
    },
    Settings {
        ack: bool,
        entries: Entries<'a>,
    },
    PushPromise {
        stream: u32,
        promised: u32,
        end_headers: bool,
        fragment: &'a [u8],
    },
    Ping {
        ack: bool,
        data: [u8; 8],
    },
    GoAway {
        last_stream: u32,
        code: Code,
        debug: &'a [u8],
    },
    WindowUpdate {
        stream: u32,
        increment: u32,
    },
    Continuation {
        stream: u32,
        end_headers: bool,
        fragment: &'a [u8],
    },
    /// A type this crate does not know: ignored (4.1), except inside a field
    /// block.
    Unknown {
        ty: u8,
        stream: u32,
        len: u32,
    },
    /// A frame with a stream error in it (a PRIORITY of the wrong length, a
    /// stream depending on itself, a WINDOW_UPDATE of 0 on a stream). It is
    /// consumed whole; [`crate::Connection::recv`] turns it into the stream
    /// error.
    Invalid {
        /// The frame type that was bad.
        ty: u8,
        stream: u32,
        code: Code,
    },
}

/// A frame header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub len: u32,
    pub ty: u8,
    pub flags: u8,
    pub stream: u32,
}

/// Check the start of the input against the client preface: `Some(24)` once
/// all of it has arrived and matches, `None` while what is there is a prefix of
/// it, an error as soon as a byte differs.
pub fn check_preface(buf: &[u8]) -> Result<Option<usize>, Failure> {
    let n = buf.len().min(PREFACE.len());
    if buf[..n] != PREFACE[..n] {
        return conn(Code::ProtocolError);
    }
    Ok((n == PREFACE.len()).then_some(PREFACE.len()))
}

fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Parse the header at the start of `buf`, if all 9 octets are there. A length
/// over `max_len` is a FRAME_SIZE_ERROR now, before any of the payload.
pub fn peek(buf: &[u8], max_len: u32) -> Result<Option<Header>, Failure> {
    if buf.len() < HEADER_LEN {
        return Ok(None);
    }
    let len = u32::from_be_bytes([0, buf[0], buf[1], buf[2]]);
    if len > max_len {
        return conn(Code::FrameSizeError);
    }
    Ok(Some(Header {
        len,
        ty: buf[3],
        flags: buf[4],
        stream: be32(&buf[5..9]) & 0x7FFF_FFFF,
    }))
}

/// Remove the padding of a padded frame, leaving what it carries. `fixed` is
/// how many octets of fields (priority, promised id) the frame must hold
/// besides the padding: fewer than that in all is a FRAME_SIZE_ERROR, padding
/// that eats into them is a PROTOCOL_ERROR (6.1, 6.2, 6.6).
fn unpad(flags: u8, payload: &[u8], fixed: usize) -> Result<&[u8], Failure> {
    if flags & PADDED == 0 {
        return if payload.len() < fixed {
            conn(Code::FrameSizeError)
        } else {
            Ok(payload)
        };
    }
    let Some((&pad, rest)) = payload.split_first() else {
        return conn(Code::FrameSizeError);
    };
    if rest.len() < fixed {
        return conn(Code::FrameSizeError);
    }
    if pad as usize > rest.len() - fixed {
        return conn(Code::ProtocolError);
    }
    Ok(&rest[..rest.len() - pad as usize])
}

fn priority(b: &[u8]) -> Priority {
    let d = be32(b);
    Priority {
        dependency: d & 0x7FFF_FFFF,
        exclusive: d >> 31 == 1,
        weight: b[4],
    }
}

/// Parse one frame from the start of `buf`: `None` if more octets are needed,
/// else the frame and how many octets it took. `max_len` is the largest
/// payload we accept (our SETTINGS_MAX_FRAME_SIZE). Every error here is a
/// connection error; stream errors come back as [`Frame::Invalid`].
pub fn decode(buf: &[u8], max_len: u32) -> Result<Option<(Frame<'_>, usize)>, Failure> {
    let Some(h) = peek(buf, max_len)? else {
        return Ok(None);
    };
    let total = HEADER_LEN + h.len as usize;
    if buf.len() < total {
        return Ok(None);
    }
    let p = &buf[HEADER_LEN..total];
    let (s, fl) = (h.stream, h.flags);
    // Types that need a stream, and types that need none.
    let needs_stream = matches!(
        h.ty,
        DATA | HEADERS | PRIORITY | RST_STREAM | PUSH_PROMISE | CONTINUATION
    );
    let no_stream = matches!(h.ty, SETTINGS | PING | GOAWAY);
    if (needs_stream && s == 0) || (no_stream && s != 0) {
        return conn(Code::ProtocolError);
    }
    let frame = match h.ty {
        DATA => Frame::Data {
            stream: s,
            end_stream: fl & END_STREAM != 0,
            data: unpad(fl, p, 0)?,
            flow_len: h.len,
        },
        HEADERS => {
            let has_priority = fl & PRIORITY_FLAG != 0;
            let inner = unpad(fl, p, if has_priority { 5 } else { 0 })?;
            let (priority, fragment) = if has_priority {
                (Some(priority(inner)), &inner[5..])
            } else {
                (None, inner)
            };
            Frame::Headers {
                stream: s,
                end_stream: fl & END_STREAM != 0,
                end_headers: fl & END_HEADERS != 0,
                priority,
                fragment,
            }
        }
        PRIORITY if p.len() != 5 => Frame::Invalid {
            ty: PRIORITY,
            stream: s,
            code: Code::FrameSizeError,
        },
        PRIORITY => {
            let priority = priority(p);
            if priority.dependency == s {
                Frame::Invalid {
                    ty: PRIORITY,
                    stream: s,
                    code: Code::ProtocolError,
                }
            } else {
                Frame::Priority {
                    stream: s,
                    priority,
                }
            }
        }
        RST_STREAM if p.len() != 4 => return conn(Code::FrameSizeError),
        RST_STREAM => Frame::RstStream {
            stream: s,
            code: Code::from_u32(be32(p)),
        },
        SETTINGS => {
            let ack = fl & ACK != 0;
            if (ack && !p.is_empty()) || !p.len().is_multiple_of(6) {
                return conn(Code::FrameSizeError);
            }
            let entries = Entries(p);
            for (id, v) in entries.iter() {
                settings::check(id, v)?;
            }
            Frame::Settings { ack, entries }
        }
        PUSH_PROMISE => {
            let inner = unpad(fl, p, 4)?;
            let promised = be32(inner) & 0x7FFF_FFFF;
            if promised == 0 {
                return conn(Code::ProtocolError);
            }
            Frame::PushPromise {
                stream: s,
                promised,
                end_headers: fl & END_HEADERS != 0,
                fragment: &inner[4..],
            }
        }
        PING if p.len() != 8 => return conn(Code::FrameSizeError),
        PING => Frame::Ping {
            ack: fl & ACK != 0,
            data: [p[0], p[1], p[2], p[3], p[4], p[5], p[6], p[7]],
        },
        GOAWAY if p.len() < 8 => return conn(Code::FrameSizeError),
        GOAWAY => Frame::GoAway {
            last_stream: be32(p) & 0x7FFF_FFFF,
            code: Code::from_u32(be32(&p[4..])),
            debug: &p[8..],
        },
        WINDOW_UPDATE if p.len() != 4 => return conn(Code::FrameSizeError),
        WINDOW_UPDATE => {
            let increment = be32(p) & 0x7FFF_FFFF;
            match (increment, s) {
                (0, 0) => return conn(Code::ProtocolError),
                (0, _) => Frame::Invalid {
                    ty: WINDOW_UPDATE,
                    stream: s,
                    code: Code::ProtocolError,
                },
                _ => Frame::WindowUpdate {
                    stream: s,
                    increment,
                },
            }
        }
        CONTINUATION => Frame::Continuation {
            stream: s,
            end_headers: fl & END_HEADERS != 0,
            fragment: p,
        },
        ty => Frame::Unknown {
            ty,
            stream: s,
            len: h.len,
        },
    };
    Ok(Some((frame, total)))
}

// ---- writing ----

fn head(out: &mut Vec<u8>, len: usize, ty: u8, flags: u8, stream: u32) {
    debug_assert!(len < 1 << 24 && stream < 1 << 31);
    out.extend_from_slice(&(len as u32).to_be_bytes()[1..]);
    out.push(ty);
    out.push(flags);
    out.extend_from_slice(&stream.to_be_bytes());
}

fn pad_out(out: &mut Vec<u8>, pad: Option<u8>) {
    out.extend(core::iter::repeat_n(0u8, pad.unwrap_or(0) as usize));
}

fn padded_len(n: usize, pad: Option<u8>) -> usize {
    n + pad.map_or(0, |p| 1 + p as usize)
}

pub fn write_data(out: &mut Vec<u8>, stream: u32, data: &[u8], end_stream: bool, pad: Option<u8>) {
    let flags = if end_stream { END_STREAM } else { 0 } | if pad.is_some() { PADDED } else { 0 };
    head(out, padded_len(data.len(), pad), DATA, flags, stream);
    out.extend(pad);
    out.extend_from_slice(data);
    pad_out(out, pad);
}

fn priority_bytes(p: Priority) -> [u8; 5] {
    let d = p.dependency | if p.exclusive { 1 << 31 } else { 0 };
    let b = d.to_be_bytes();
    [b[0], b[1], b[2], b[3], p.weight]
}

/// One HEADERS frame holding all of `fragment`. See [`write_header_block`] to
/// split a block over CONTINUATION frames.
pub fn write_headers(
    out: &mut Vec<u8>,
    stream: u32,
    fragment: &[u8],
    end_stream: bool,
    end_headers: bool,
    priority: Option<Priority>,
    pad: Option<u8>,
) {
    let flags = if end_stream { END_STREAM } else { 0 }
        | if end_headers { END_HEADERS } else { 0 }
        | if pad.is_some() { PADDED } else { 0 }
        | if priority.is_some() { PRIORITY_FLAG } else { 0 };
    let n = fragment.len() + if priority.is_some() { 5 } else { 0 };
    head(out, padded_len(n, pad), HEADERS, flags, stream);
    out.extend(pad);
    if let Some(p) = priority {
        out.extend_from_slice(&priority_bytes(p));
    }
    out.extend_from_slice(fragment);
    pad_out(out, pad);
}

/// A field block as HEADERS and as many CONTINUATION frames as `max_frame`
/// needs (6.2, 6.10).
pub fn write_header_block(
    out: &mut Vec<u8>,
    stream: u32,
    block: &[u8],
    end_stream: bool,
    max_frame: u32,
) {
    let max = (max_frame as usize).max(1);
    let mut chunks = block.chunks(max);
    let first = chunks.next().unwrap_or(&[]);
    let more = block.len() > max;
    write_headers(out, stream, first, end_stream, !more, None, None);
    let mut rest = chunks.peekable();
    while let Some(c) = rest.next() {
        let last = rest.peek().is_none();
        head(
            out,
            c.len(),
            CONTINUATION,
            if last { END_HEADERS } else { 0 },
            stream,
        );
        out.extend_from_slice(c);
    }
}

pub fn write_priority(out: &mut Vec<u8>, stream: u32, p: Priority) {
    head(out, 5, PRIORITY, 0, stream);
    out.extend_from_slice(&priority_bytes(p));
}

pub fn write_rst_stream(out: &mut Vec<u8>, stream: u32, code: Code) {
    head(out, 4, RST_STREAM, 0, stream);
    out.extend_from_slice(&code.to_u32().to_be_bytes());
}

pub fn write_settings(out: &mut Vec<u8>, entries: &[(u16, u32)]) {
    head(out, entries.len() * 6, SETTINGS, 0, 0);
    for (id, v) in entries {
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&v.to_be_bytes());
    }
}

pub fn write_settings_ack(out: &mut Vec<u8>) {
    head(out, 0, SETTINGS, ACK, 0);
}

pub fn write_push_promise(
    out: &mut Vec<u8>,
    stream: u32,
    promised: u32,
    fragment: &[u8],
    end_headers: bool,
    pad: Option<u8>,
) {
    let flags = if end_headers { END_HEADERS } else { 0 } | if pad.is_some() { PADDED } else { 0 };
    head(
        out,
        padded_len(4 + fragment.len(), pad),
        PUSH_PROMISE,
        flags,
        stream,
    );
    out.extend(pad);
    out.extend_from_slice(&promised.to_be_bytes());
    out.extend_from_slice(fragment);
    pad_out(out, pad);
}

pub fn write_ping(out: &mut Vec<u8>, data: [u8; 8], ack: bool) {
    head(out, 8, PING, if ack { ACK } else { 0 }, 0);
    out.extend_from_slice(&data);
}

pub fn write_goaway(out: &mut Vec<u8>, last_stream: u32, code: Code, debug: &[u8]) {
    head(out, 8 + debug.len(), GOAWAY, 0, 0);
    out.extend_from_slice(&last_stream.to_be_bytes());
    out.extend_from_slice(&code.to_u32().to_be_bytes());
    out.extend_from_slice(debug);
}

pub fn write_window_update(out: &mut Vec<u8>, stream: u32, increment: u32) {
    head(out, 4, WINDOW_UPDATE, 0, stream);
    out.extend_from_slice(&increment.to_be_bytes());
}
