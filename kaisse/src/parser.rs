//! The stream parser.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Error, Limits};

const BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// One dispatched event; borrows the parser until the next `feed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event<'a> {
    /// The type: `message` when the stream gave none.
    pub event: &'a str,
    /// The `data` lines joined with LF, without the last LF.
    pub data: &'a str,
    /// The last event id at dispatch (empty if none).
    pub last_event_id: &'a str,
}

/// The incremental parser of one stream at a time.
#[derive(Debug)]
pub struct Parser {
    limits: Limits,
    line: Vec<u8>,
    data: String,
    event: String,
    /// The id buffer: carries from event to event and from stream to stream.
    id: String,
    last_id: String,
    /// The id buffer was set since it was last copied to `last_id`.
    id_dirty: bool,
    retry: u64,
    comments: u64,
    bom: u8,
    skip_lf: bool,
    emitted: bool,
    failed: Option<Error>,
}

impl Parser {
    pub fn new(limits: Limits) -> Self {
        Parser {
            retry: limits.default_delay_ms.min(limits.max_delay_ms),
            limits,
            line: Vec::new(),
            data: String::new(),
            event: String::new(),
            id: String::new(),
            last_id: String::new(),
            id_dirty: false,
            comments: 0,
            bom: 0,
            skip_lf: false,
            emitted: false,
            failed: None,
        }
    }

    /// The `Last-Event-ID` to send on reconnecting; `None` when empty.
    pub fn last_event_id(&self) -> Option<&str> {
        Some(self.last_id.as_str()).filter(|s| !s.is_empty())
    }

    /// The wait before the next connection (ms), at most `max_delay_ms`.
    pub fn retry_ms(&self) -> u64 {
        self.retry
    }

    /// Comment lines seen so far (all streams).
    pub fn comments(&self) -> u64 {
        self.comments
    }

    /// Starts a new stream (after a close or a failed connection): drops
    /// the half-read line and event and any failure, keeps the id and the
    /// wait. The byte order mark is looked for again.
    pub fn reset(&mut self) {
        self.line.clear();
        self.data.clear();
        self.event.clear();
        self.id.clear();
        self.id.push_str(&self.last_id);
        self.id_dirty = false;
        self.bom = 0;
        self.skip_lf = false;
        self.emitted = false;
        self.failed = None;
    }

    /// Reads from `input`; returns the bytes used (all of them unless an
    /// event came out) and the event, if any. Call again with the rest.
    pub fn feed(&mut self, input: &[u8]) -> Result<(usize, Option<Event<'_>>), Error> {
        if let Some(e) = self.failed {
            return Err(e);
        }
        if self.emitted {
            self.emitted = false;
            self.data.clear();
            self.event.clear();
        }
        for (i, &b) in input.iter().enumerate() {
            if self.bom < 3 {
                if b == BOM[usize::from(self.bom)] {
                    self.bom += 1;
                    continue;
                }
                // Not the mark after all: what matched is ordinary input.
                self.line.extend_from_slice(&BOM[..usize::from(self.bom)]);
                self.bom = 3;
            }
            if self.skip_lf {
                self.skip_lf = false;
                if b == b'\n' {
                    continue;
                }
            }
            if b == b'\r' || b == b'\n' {
                self.skip_lf = b == b'\r';
                match self.end_line() {
                    Err(e) => return Err(self.fail(e)),
                    Ok(true) => {
                        self.emitted = true;
                        return Ok((i + 1, Some(self.event_ref())));
                    }
                    Ok(false) => {}
                }
            } else if self.line.len() >= self.limits.max_line {
                return Err(self.fail(Error::LineTooLong));
            } else {
                self.line.push(b);
            }
        }
        Ok((input.len(), None))
    }

    fn fail(&mut self, e: Error) -> Error {
        self.failed = Some(e);
        e
    }

    fn event_ref(&self) -> Event<'_> {
        Event {
            event: if self.event.is_empty() {
                "message"
            } else {
                &self.event
            },
            data: &self.data,
            last_event_id: &self.last_id,
        }
    }

    /// A line is complete: act on it; true when an event is ready.
    fn end_line(&mut self) -> Result<bool, Error> {
        let line = core::mem::take(&mut self.line);
        let r = self.apply(&line);
        self.line = line;
        self.line.clear();
        r
    }

    fn apply(&mut self, line: &[u8]) -> Result<bool, Error> {
        if line.is_empty() {
            return Ok(self.dispatch());
        }
        if line[0] == b':' {
            self.comments = self.comments.saturating_add(1);
            return Ok(false);
        }
        let (name, value) = match line.iter().position(|&c| c == b':') {
            Some(p) => {
                let v = &line[p + 1..];
                (&line[..p], v.strip_prefix(b" ").unwrap_or(v))
            }
            None => (line, &line[line.len()..]),
        };
        match name {
            b"data" => {
                let v = String::from_utf8_lossy(value);
                // The buffer ends in an LF and so will it after this line;
                // dispatch drops that one, so this is the dispatched size.
                if self.data.len() + v.len() > self.limits.max_data {
                    return Err(Error::DataTooLong);
                }
                self.data.push_str(&v);
                self.data.push('\n');
            }
            b"event" => {
                self.event.clear();
                self.event.push_str(&String::from_utf8_lossy(value));
            }
            b"id" if !value.contains(&0) => {
                let v = String::from_utf8_lossy(value);
                if v.len() > self.limits.max_id {
                    return Err(Error::IdTooLong);
                }
                self.id.clear();
                self.id.push_str(&v);
                self.id_dirty = true;
            }
            b"retry" if !value.is_empty() && value.iter().all(u8::is_ascii_digit) => {
                let mut n: u64 = 0;
                for &d in value {
                    n = n.saturating_mul(10).saturating_add(u64::from(d - b'0'));
                }
                self.retry = n.min(self.limits.max_delay_ms);
            }
            _ => {}
        }
        Ok(false)
    }

    fn dispatch(&mut self) -> bool {
        // Only a changed id is copied: a blank line costs nothing else.
        if self.id_dirty {
            self.id_dirty = false;
            self.last_id.clear();
            self.last_id.push_str(&self.id);
            #[cfg(test)]
            crate::tests::COPIED.with(|c| c.set(c.get() + self.id.len() as u64));
        }
        if self.data.is_empty() {
            self.event.clear();
            return false;
        }
        self.data.pop();
        true
    }
}
