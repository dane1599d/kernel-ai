//! Splitting an mbox file into messages, in four steps:
//!
//! 1. **Lines.** Bytes come in chunks; each line is held in one buffer, reused,
//!    and refused once it passes [`Limits::max_line`], so a line is never
//!    held whole past its cap. A CRLF is read as LF.
//! 2. **The `From ` rule.** A line separates messages when it is the first
//!    that is not blank, or follows a blank line, and reads as an envelope
//!    ([`envelope`]). The blank line before it belongs to the separator.
//!    What lies between two separators is a piece.
//! 3. **`Content-Length`** (mboxcl, mboxcl2). A piece whose header says it
//!    is longer than its body is held, and the pieces after it are joined
//!    on while the sum stays below the length. If it lands exactly on the
//!    length, at the end of a piece (so at a separator or the end of the
//!    file), the pieces are one message. If it passes the length, or the
//!    held pieces' memory passes the message cap, or the file ends first,
//!    the length disagrees and every piece is a message as the `From ` rule
//!    split it.
//! 4. **Unquoting.** Body lines are unquoted for the format.
//!
//! Lengths are counted in bytes as read, with CRLF line ends as two bytes, as
//! the writer that counted them saw them.

use crate::{Error, Format, Limits, Message};
use alloc::collections::VecDeque;
use alloc::vec::Vec;

/// A message as the `From ` rule split it.
struct Piece {
    envelope: Vec<u8>,
    /// Headers, the blank line and the body, line ends as LF.
    data: Vec<u8>,
    /// Where the body starts in `data`, once the header's blank line is read.
    body_start: Option<usize>,
    /// The body's bytes as read.
    body_raw: u64,
    /// All of `data`'s bytes as read.
    data_raw: u64,
    /// The separator before it as read: the blank line and the `From ` line.
    sep_raw: u64,
    /// Its header's `Content-Length`.
    length: Option<u64>,
    /// The last line was blank, of this many bytes as read.
    last_blank: Option<u64>,
}

impl Piece {
    fn new(line: &[u8], sep_raw: u64) -> Self {
        Piece {
            envelope: line[5..].to_vec(),
            data: Vec::new(),
            body_start: None,
            body_raw: 0,
            data_raw: 0,
            sep_raw,
            length: None,
            last_blank: None,
        }
    }

    /// Takes off the last line, a blank one of `raw` bytes, which belongs to
    /// the separator that follows (or ends the file).
    fn drop_blank(&mut self, raw: u64) {
        self.data.pop();
        self.data_raw = self.data_raw.saturating_sub(raw);
        match self.body_start {
            // The blank line was the header's own end: the body is empty.
            Some(start) if start > self.data.len() => self.body_start = Some(self.data.len()),
            Some(_) => self.body_raw = self.body_raw.saturating_sub(raw),
            None => {}
        }
        self.last_blank = None;
    }
}

/// Whether `line` reads as an envelope line: `From `, a sender, and a date
/// that holds a time and a four-digit year (`From a@b Fri Jul  8 12:08:34
/// 2011`). A NUL in it makes it no envelope.
pub fn envelope(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"From ") else {
        return false;
    };
    if rest.contains(&0) {
        return false;
    }
    let mut tokens = rest
        .split(|b| matches!(b, b' ' | b'\t'))
        .filter(|t| !t.is_empty());
    if tokens.next().is_none() {
        return false;
    }
    let (mut time, mut year) = (false, false);
    for token in tokens {
        time |= is_time(token);
        year |= token.len() == 4 && token.iter().all(u8::is_ascii_digit);
    }
    time && year
}

/// `h:mm`, `hh:mm`, or either with `:ss`.
fn is_time(token: &[u8]) -> bool {
    let digits = |s: &[u8], n: core::ops::RangeInclusive<usize>| {
        n.contains(&s.len()) && s.iter().all(u8::is_ascii_digit)
    };
    let mut parts = token.split(|&b| b == b':');
    let (Some(h), Some(m)) = (parts.next(), parts.next()) else {
        return false;
    };
    let s = parts.next();
    parts.next().is_none()
        && digits(h, 1..=2)
        && digits(m, 2..=2)
        && s.is_none_or(|s| digits(s, 2..=2))
}

/// A header line's `Content-Length`, if that is what it is: decimal digits,
/// at most 19 of them.
fn content_length(line: &[u8]) -> Option<u64> {
    const NAME: &[u8] = b"content-length:";
    if line.len() < NAME.len() || !line[..NAME.len()].eq_ignore_ascii_case(NAME) {
        return None;
    }
    let value = line[NAME.len()..].trim_ascii();
    if value.is_empty() || value.len() > 19 || !value.iter().all(u8::is_ascii_digit) {
        return None;
    }
    value.iter().try_fold(0u64, |n, d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })
}

/// How many bytes of quoting `line` starts with for `format`: one `>` off
/// `>From ` (mboxo, mboxcl), or off `>>…>From ` (mboxrd); none in mboxcl2.
fn quoting(line: &[u8], format: Format) -> usize {
    let quotes = line.iter().take_while(|&&b| b == b'>').count();
    let quoted = quotes >= 1 && line[quotes..].starts_with(b"From ");
    match format {
        Format::Mboxrd if quoted => 1,
        Format::Mboxo | Format::Mboxcl if quoted && quotes == 1 => 1,
        _ => 0,
    }
}

/// Unquotes the lines of `data` from `start` on, in place.
fn unquote(data: &mut Vec<u8>, start: usize, format: Format) {
    let (mut read, mut write) = (start, start);
    while read < data.len() {
        let end = data[read..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(data.len(), |at| read + at + 1);
        let skip = quoting(&data[read..end], format);
        data.copy_within(read + skip..end, write);
        write += end - read - skip;
        read = end;
    }
    data.truncate(write);
}

/// An mbox file read in chunks: [`Reader::push`] each, then
/// [`Reader::finish`]; [`Reader::take_message`] gives the messages read so far.
pub struct Reader {
    format: Format,
    limits: Limits,
    /// The line being read, reused.
    line: Vec<u8>,
    /// Lines read, for errors.
    lines: u64,
    piece: Option<Piece>,
    /// Pieces held while a `Content-Length` may join them.
    held: Vec<Piece>,
    /// Their bytes as read since the first one's body began, and the length
    /// the first one's header gives.
    have: u64,
    want: u64,
    ready: VecDeque<Message>,
    /// Messages made so far.
    count: usize,
    /// A read ends at its first error, which every later call returns.
    failed: Option<Error>,
}

impl Reader {
    pub fn new(format: Format, limits: Limits) -> Self {
        Reader {
            format,
            limits,
            line: Vec::new(),
            lines: 0,
            piece: None,
            held: Vec::new(),
            have: 0,
            want: 0,
            ready: VecDeque::new(),
            count: 0,
            failed: None,
        }
    }

    /// Reads the next chunk of the file.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), Error> {
        let result = self.lines(chunk);
        self.keep(result)
    }

    /// Ends the file: its last line and message are read.
    pub fn finish(&mut self) -> Result<(), Error> {
        let result = self.end();
        self.keep(result)
    }

    /// The next message read, if any.
    pub fn take_message(&mut self) -> Option<Message> {
        self.ready.pop_front()
    }

    fn keep(&mut self, result: Result<(), Error>) -> Result<(), Error> {
        if let Some(error) = self.failed {
            return Err(error);
        }
        if let Err(error) = result {
            self.failed = Some(error);
        }
        result
    }

    fn lines(&mut self, mut chunk: &[u8]) -> Result<(), Error> {
        if self.failed.is_some() {
            return Ok(());
        }
        while !chunk.is_empty() {
            let end = chunk.iter().position(|&b| b == b'\n');
            let part = &chunk[..end.unwrap_or(chunk.len())];
            // A CR before the LF is the line end's, so one more byte may come.
            if self.line.len() + part.len() > self.limits.max_line.saturating_add(1) {
                return Err(Error::LineTooLong {
                    line: self.lines + 1,
                });
            }
            self.line.extend_from_slice(part);
            let Some(end) = end else { break };
            chunk = &chunk[end + 1..];
            let mut line = core::mem::take(&mut self.line);
            let raw = line.len() as u64 + 1;
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > self.limits.max_line {
                return Err(Error::LineTooLong {
                    line: self.lines + 1,
                });
            }
            self.lines += 1;
            let read = self.read_line(&line, raw);
            line.clear();
            self.line = line;
            read?;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), Error> {
        if !self.line.is_empty() {
            let line = core::mem::take(&mut self.line);
            if line.len() > self.limits.max_line {
                return Err(Error::LineTooLong {
                    line: self.lines + 1,
                });
            }
            self.lines += 1;
            self.read_line(&line, line.len() as u64)?;
        }
        if let Some(mut piece) = self.piece.take() {
            if let Some(blank) = piece.last_blank {
                piece.drop_blank(blank);
            }
            self.split(piece)?;
        }
        self.release()
    }

    /// One line, its end taken off, of `raw` bytes as read.
    fn read_line(&mut self, line: &[u8], raw: u64) -> Result<(), Error> {
        let Some(piece) = self.piece.as_mut() else {
            // Blank lines may come before the first envelope; nothing else.
            if line.is_empty() {
                return Ok(());
            }
            if !envelope(line) {
                return Err(Error::NoSeparator);
            }
            self.piece = Some(Piece::new(line, raw));
            return Ok(());
        };
        if let Some(blank) = piece.last_blank.filter(|_| envelope(line)) {
            piece.drop_blank(blank);
            let next = Piece::new(line, blank + raw);
            let done = core::mem::replace(piece, next);
            return self.split(done);
        }
        if piece.data.len() + line.len() + 1 > self.limits.max_message {
            return Err(Error::MessageTooLarge {
                message: self.count + self.held.len() + 1,
            });
        }
        piece.data.extend_from_slice(line);
        piece.data.push(b'\n');
        piece.data_raw += raw;
        match piece.body_start {
            Some(_) => piece.body_raw += raw,
            None if line.is_empty() => piece.body_start = Some(piece.data.len()),
            None => {
                if piece.length.is_none() {
                    piece.length = content_length(line);
                }
            }
        }
        piece.last_blank = line.is_empty().then_some(raw);
        Ok(())
    }

    /// A piece the `From ` rule ended: a message, or held while its
    /// `Content-Length` may join the pieces after it.
    fn split(&mut self, piece: Piece) -> Result<(), Error> {
        if !self.format.counts() {
            return self.emit(alloc::vec![piece], false);
        }
        if self.held.is_empty() {
            return match piece.length {
                Some(want) if piece.body_start.is_some() && piece.body_raw < want => {
                    self.have = piece.body_raw;
                    self.want = want;
                    self.held.push(piece);
                    Ok(())
                }
                _ => self.emit(alloc::vec![piece], false),
            };
        }
        let have = self.have + piece.sep_raw + piece.data_raw;
        // What the held pieces take, as memory, not only as text: so a
        // length that lies holds no more than a message's worth.
        let bytes: usize = self
            .held
            .iter()
            .chain([&piece])
            .map(|p| p.data.capacity() + p.envelope.capacity() + core::mem::size_of::<Piece>())
            .sum();
        if have <= self.want && bytes <= self.limits.max_message {
            self.held.push(piece);
            self.have = have;
            if have == self.want {
                let held = core::mem::take(&mut self.held);
                return self.emit(held, true);
            }
            return Ok(());
        }
        // The length disagrees: each held piece is its own message.
        self.release()?;
        self.split(piece)
    }

    /// Each held piece, as its own message.
    fn release(&mut self) -> Result<(), Error> {
        for piece in core::mem::take(&mut self.held) {
            self.emit(alloc::vec![piece], false)?;
        }
        Ok(())
    }

    /// `pieces` as one message, the later ones' separators put back as body.
    fn emit(&mut self, pieces: Vec<Piece>, by_length: bool) -> Result<(), Error> {
        self.count += 1;
        if self.count > self.limits.max_messages {
            return Err(Error::TooManyMessages);
        }
        let mut pieces = pieces.into_iter();
        let Some(first) = pieces.next() else {
            return Ok(());
        };
        let (envelope, mut bytes, body_start) = (first.envelope, first.data, first.body_start);
        for piece in pieces {
            bytes.extend_from_slice(b"\nFrom ");
            bytes.extend_from_slice(&piece.envelope);
            bytes.push(b'\n');
            bytes.extend_from_slice(&piece.data);
        }
        if let Some(start) = body_start {
            unquote(&mut bytes, start, self.format);
        }
        self.ready.push_back(Message {
            envelope,
            bytes,
            by_length,
        });
        Ok(())
    }
}

/// Reads all of `file` at once: its messages, or the first error.
pub fn read(file: &[u8], format: Format, limits: Limits) -> Result<Vec<Message>, Error> {
    let mut reader = Reader::new(format, limits);
    reader.push(file)?;
    reader.finish()?;
    Ok(core::iter::from_fn(|| reader.take_message()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelopes_need_a_sender_a_time_and_a_year() {
        for line in [
            &b"From MAILER-DAEMON Fri Jul  8 12:08:34 2011"[..],
            b"From a@b.example Mon Jan 1 0:00 1999",
            b"From a@b Sat, 3 Feb 2024 09:15:00 +0000",
        ] {
            assert!(envelope(line), "{line:?}");
        }
        for line in [
            &b"From the start, we knew"[..],
            b"From: a@b",
            b"From  ",
            b"From a@b Fri Jul 8 2011",
            b"From a@b Fri Jul 8 12:08",
            b"From a@b Fri Jul 8 12:8 2011",
            b"From a@b Fri Jul 8 12:08:34 2011\0",
            b">From a@b Fri Jul 8 12:08 2011",
            b"from a@b Fri Jul 8 12:08 2011",
        ] {
            assert!(!envelope(line), "{line:?}");
        }
    }

    #[test]
    fn content_length_reads_only_digits() {
        assert_eq!(content_length(b"Content-Length: 120"), Some(120));
        assert_eq!(content_length(b"content-length:7"), Some(7));
        assert_eq!(content_length(b"Content-Length: 12a"), None);
        assert_eq!(content_length(b"Content-Length: "), None);
        assert_eq!(
            content_length(b"Content-Length: 99999999999999999999"),
            None
        );
        assert_eq!(content_length(b"X-Content-Length: 5"), None);
    }

    #[test]
    fn quoting_comes_off_by_format() {
        let mut data = b"H\n\n>From a\n>>From b\nFrom c\n>x\n".to_vec();
        unquote(&mut data, 3, Format::Mboxrd);
        assert_eq!(data, b"H\n\nFrom a\n>From b\nFrom c\n>x\n");
        let mut data = b"H\n\n>From a\n>>From b\n".to_vec();
        unquote(&mut data, 3, Format::Mboxo);
        assert_eq!(data, b"H\n\nFrom a\n>>From b\n");
        let mut data = b"H\n\n>From a\n".to_vec();
        unquote(&mut data, 3, Format::Mboxcl2);
        assert_eq!(data, b"H\n\n>From a\n");
    }
}
