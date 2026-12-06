//! SMTP replies (RFC 5321 4.2) and the DATA payload (4.5.2).

use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;

/// A reply: its code and the text of each of its lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub code: u16,
    pub lines: Vec<String>,
}

impl Reply {
    /// 2yz.
    pub fn positive(&self) -> bool {
        self.code / 100 == 2
    }

    /// 4yz.
    pub fn transient(&self) -> bool {
        self.code / 100 == 4
    }
}

/// Reads replies a line at a time, under ceilings.
pub(super) struct ReplyReader {
    buf: Vec<u8>,
    /// The bytes before this are read; they are dropped once per call of
    /// [`ReplyReader::compact`], not once per line.
    start: usize,
    /// No line end is between `start` and here.
    scanned: usize,
    /// Bytes searched, and bytes moved by compaction (tests count).
    #[cfg(test)]
    examined: usize,
    #[cfg(test)]
    moved: usize,
    lines: Vec<String>,
    code: Option<u16>,
    bytes: usize,
    max_line: usize,
    max_lines: usize,
}

impl ReplyReader {
    pub(super) fn new(max_line: usize, max_lines: usize) -> ReplyReader {
        ReplyReader {
            buf: Vec::new(),
            start: 0,
            scanned: 0,
            #[cfg(test)]
            examined: 0,
            #[cfg(test)]
            moved: 0,
            lines: Vec::new(),
            code: None,
            bytes: 0,
            max_line,
            max_lines,
        }
    }

    /// Nothing is half read.
    pub(super) fn is_idle(&self) -> bool {
        self.buf.len() == self.start && self.lines.is_empty()
    }

    pub(super) fn push(&mut self, data: &[u8]) {
        self.buf.extend_from_slice(data);
    }

    /// Drop what has been read.
    pub(super) fn compact(&mut self) {
        #[cfg(test)]
        {
            self.moved += self.buf.len() - self.start;
        }
        self.buf.drain(..self.start);
        self.scanned -= self.start.min(self.scanned);
        self.start = 0;
    }

    /// The next complete reply, or `None` for more input. Each byte is looked
    /// at once, however the input arrives.
    pub(super) fn next(&mut self) -> Result<Option<Reply>, Error> {
        loop {
            let from = self.scanned.max(self.start);
            let found = self.buf[from..]
                .iter()
                .position(|&c| c == b'\n')
                .map(|i| i + from);
            #[cfg(test)]
            {
                self.examined += found.map_or(self.buf.len(), |i| i + 1) - from;
            }
            let Some(i) = found else {
                self.scanned = self.buf.len();
                if self.buf.len() - self.start > self.max_line {
                    return Err(Error::TooLarge("reply line"));
                }
                return Ok(None);
            };
            if i - self.start > self.max_line {
                return Err(Error::TooLarge("reply line"));
            }
            if i == self.start || self.buf[i - 1] != b'\r' {
                return Err(Error::Malformed("reply line end is not CRLF"));
            }
            let line = &self.buf[self.start..i - 1];
            self.start = i + 1;
            self.scanned = self.start;
            if line.len() < 3
                || !line[..3].iter().all(u8::is_ascii_digit)
                || !(b'2'..=b'5').contains(&line[0])
            {
                return Err(Error::Malformed("reply code"));
            }
            let code = u16::from(line[0] - b'0') * 100
                + u16::from(line[1] - b'0') * 10
                + u16::from(line[2] - b'0');
            let (last, text) = match line.get(3) {
                None => (true, &line[3..]),
                Some(b' ') => (true, &line[4..]),
                Some(b'-') => (false, &line[4..]),
                Some(_) => return Err(Error::Malformed("reply separator")),
            };
            if text.contains(&0) || text.contains(&b'\r') {
                return Err(Error::Malformed("control character in a reply"));
            }
            if *self.code.get_or_insert(code) != code {
                return Err(Error::Malformed("reply codes differ between lines"));
            }
            self.bytes += text.len();
            if self.lines.len() >= self.max_lines || self.bytes > self.max_line * 4 {
                return Err(Error::TooLarge("reply"));
            }
            self.lines.push(String::from_utf8_lossy(text).into_owned());
            if last {
                self.code = None;
                self.bytes = 0;
                return Ok(Some(Reply {
                    code,
                    lines: core::mem::take(&mut self.lines),
                }));
            }
        }
    }
}

/// A message as the DATA payload: every line end CRLF (a lone LF or CR is
/// made one, so no `.` after it can end the data early), a `.` at the start of
/// a line doubled, the last line ended, and the closing `.` CRLF. NUL is refused.
pub fn dot_stuff(message: &[u8]) -> Result<Vec<u8>, Error> {
    if message.contains(&0) {
        return Err(Error::Injection("NUL in a message"));
    }
    let mut out = Vec::with_capacity(message.len() + message.len() / 32 + 8);
    let mut at_start = true;
    let mut i = 0;
    while i < message.len() {
        let c = message[i];
        match c {
            b'\r' | b'\n' => {
                if c == b'\r' && message.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
                out.extend_from_slice(b"\r\n");
                at_start = true;
            }
            _ => {
                if at_start && c == b'.' {
                    out.push(b'.');
                }
                out.push(c);
                at_start = false;
            }
        }
        i += 1;
    }
    if !at_start {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_pushed_a_byte_at_a_time_is_scanned_once() {
        let mut r = ReplyReader::new(4096, 128);
        let mut line = b"250-".to_vec();
        line.extend(core::iter::repeat_n(b'a', 4000));
        for b in &line {
            r.push(&[*b]);
            assert_eq!(r.next().unwrap(), None);
        }
        r.push(b"\r\n");
        assert_eq!(
            r.next().unwrap(),
            None,
            "a continuation line: the reply is not over"
        );
        assert!(r.examined <= 2 * line.len() + 8, "{}", r.examined);
    }

    #[test]
    fn a_hundred_replies_in_one_push_are_read_once_and_moved_never() {
        let mut r = ReplyReader::new(4096, 128);
        let mut wire = Vec::new();
        for i in 0..100 {
            wire.extend_from_slice(alloc::format!("250 line {i}\r\n").as_bytes());
        }
        r.push(&wire);
        let mut n = 0;
        while let Some(reply) = r.next().unwrap() {
            assert_eq!(reply.code, 250);
            n += 1;
        }
        r.compact();
        assert_eq!(n, 100);
        assert!(r.examined <= 2 * wire.len(), "{}", r.examined);
        assert_eq!(r.moved, 0);
        // A tail that is half a line is the only thing that moves.
        r.push(&wire);
        r.push(b"250 hal");
        while r.next().unwrap().is_some() {}
        r.compact();
        assert_eq!(r.moved, 7);
    }
}
