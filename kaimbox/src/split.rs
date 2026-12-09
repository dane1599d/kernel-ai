//! Splitting an mbox file into messages, in four steps:
//!
//! 1. **Lines.** Bytes come in chunks; each line is held in one buffer, reused,
//!    and refused once it passes [`Limits::max_line`], so a line is never
//!    held whole past its cap. A CRLF is read as LF.
//! 2. **The `From ` rule.** A line separates messages when it is the first
//!    that is not blank, or follows a blank line, and is an envelope
//!    ([`envelope`]). In mboxrd, whose writers quote every `From ` line in a
//!    body, an envelope line separates without a blank line before it too;
//!    in the other formats it does not, so files joined without one read as
//!    one message there. Reading mboxrd so assumes its writer quoted every
//!    body `From ` line, as the format asks; a file from a writer that did
//!    not, read as mboxrd, splits at an unquoted envelope line in a body.
//!    The blank line before a separator belongs to it. What lies between
//!    two separators is a piece.
//! 3. **`Content-Length`** (mboxcl, mboxcl2; [`hold`]). A piece whose header
//!    says its body is longer than the rule found is held, with the pieces
//!    after it, until the length is reached. If it lands exactly at the end
//!    of a piece (so at a separator, or at the end of the file, with the
//!    file's last blank line or without it), those pieces are one message.
//!    If it falls inside a piece, or the file ends first, the length
//!    disagrees: the first piece is a message as the rule split it, and each
//!    piece after it is checked against its own length in turn. If the
//!    joined text would pass [`Limits::max_message`]: in mboxcl2, whose
//!    bodies are not quoted, the message is too large (an error, never a
//!    split that would read a body's envelope lines as messages); in mboxcl,
//!    whose writers quote body `From ` lines, the rule's split stands.
//! 4. **Unquoting.** Body lines are unquoted for the format.
//!
//! Lengths are counted in bytes as read, with CRLF line ends as two bytes, as
//! the writer that counted them saw them. A header's own blank line is no
//! part of the body a length counts, even when an envelope line follows it.

mod hold;
mod ready;

use crate::envelope::envelope;
use crate::{Error, Format, Limits, Message};
use alloc::vec::Vec;
use hold::Hold;
use ready::Ready;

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
    /// The header's own blank line, as read, when the separator after it
    /// took it: the body (empty here) starts after it, and a length counts
    /// from there.
    header_blank: u64,
    /// A last blank line the end of the file took, as read: a length may
    /// count it, a body that ends in a blank line.
    tail_blank: u64,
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
            header_blank: 0,
            tail_blank: 0,
            length: None,
            last_blank: None,
        }
    }

    /// Takes off the last line, a blank one of `raw` bytes, which belongs to
    /// the separator that follows (or ends the file). Whether it was the
    /// header's own blank line, which no body length counts.
    fn drop_blank(&mut self, raw: u64) -> bool {
        self.data.pop();
        self.data_raw = self.data_raw.saturating_sub(raw);
        self.last_blank = None;
        match self.body_start {
            // The blank line was the header's own end: the body is empty.
            Some(start) if start > self.data.len() => {
                self.body_start = Some(self.data.len());
                true
            }
            Some(_) => {
                self.body_raw = self.body_raw.saturating_sub(raw);
                false
            }
            None => false,
        }
    }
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
    hold: Hold,
    /// Messages settled, waiting to be taken.
    ready: Ready,
    /// Messages made so far.
    count: usize,
    /// A read ends at its first error, which every later call returns.
    failed: Option<Error>,
}

impl Reader {
    /// A reader of `format` within `limits`; a message cap past 4 GiB is
    /// read as 4 GiB, what the hold's records count.
    pub fn new(format: Format, limits: Limits) -> Self {
        let limits = Limits {
            max_message: limits.max_message.min(u32::MAX as usize),
            // An envelope is at most a line, and its length is kept as a u32.
            max_line: limits.max_line.min(u32::MAX as usize - 5),
            ..limits
        };
        Reader {
            format,
            line: Vec::new(),
            lines: 0,
            piece: None,
            hold: Hold::new(limits.max_message, format == Format::Mboxcl2),
            limits,
            ready: Ready::default(),
            count: 0,
            failed: None,
        }
    }

    /// Reads the next chunk of the file.
    pub fn push(&mut self, chunk: &[u8]) -> Result<(), Error> {
        self.failed.map_or(Ok(()), Err)?;
        let result = self.lines(chunk);
        self.keep(result)
    }

    /// Ends the file: its last line and message are read. After an error,
    /// that error, and nothing more is read.
    pub fn finish(&mut self) -> Result<(), Error> {
        self.failed.map_or(Ok(()), Err)?;
        let result = self.end();
        self.keep(result)
    }

    /// The next message read, if any.
    pub fn take_message(&mut self) -> Option<Message> {
        // Each piece was judged as it came, so taking finds no error: what
        // settled before an error is still handed out.
        self.ready.pop()
    }

    /// The work the `Content-Length` hold has done: each piece pushed and
    /// taken once, and each search's comparisons (logarithmic in what is
    /// held). For tests: it stays near linear in the pieces.
    pub fn steps(&self) -> u64 {
        self.hold.steps
    }

    fn keep(&mut self, result: Result<(), Error>) -> Result<(), Error> {
        if let Err(error) = result {
            self.failed = Some(error);
        }
        result
    }

    fn lines(&mut self, mut chunk: &[u8]) -> Result<(), Error> {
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
            // The file's last blank line: a separator's, or a body's last
            // line a length counts. (A later piece's first blank line looks
            // like a header end; joined as body, it is the body's.)
            if let Some(blank) = piece.last_blank {
                if piece.drop_blank(blank) {
                    piece.header_blank = blank;
                }
                piece.tail_blank = blank;
            }
            self.split(piece)?;
        }
        self.resolve(true)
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
        let separates = match piece.last_blank {
            Some(_) => envelope(line),
            // mboxrd quotes every body `From `: an envelope there separates.
            None => self.format == Format::Mboxrd && envelope(line),
        };
        if separates {
            // The blank line before is the separator's. If it was the
            // header's own end, the body starts after it, as a length counts.
            let sep_raw = match piece.last_blank {
                Some(blank) => {
                    if piece.drop_blank(blank) {
                        piece.header_blank = blank;
                    }
                    blank + raw
                }
                None => raw,
            };
            let done = core::mem::replace(piece, Piece::new(line, sep_raw));
            return self.split(done);
        }
        // A blank line may be the next separator's, dropped then: it may
        // take a message one byte past the cap until that is known.
        let room = self.limits.max_message + usize::from(line.is_empty());
        if piece.data.len() + line.len() + 1 > room
            || (piece.last_blank.is_some() && piece.data.len() > self.limits.max_message)
        {
            return Err(Error::MessageTooLarge {
                // The first message not settled: held pieces may yet join
                // into one, so they are not counted as messages.
                message: self.count + 1,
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

    /// A piece the `From ` rule ended: a message, or held while a
    /// `Content-Length` may join it to the pieces after it.
    fn split(&mut self, piece: Piece) -> Result<(), Error> {
        let window = piece
            .length
            .is_some_and(|length| piece.body_start.is_some() && piece.body_raw < length);
        // Nothing held and no length to wait on: a message as it is.
        if !self.format.counts() || (self.hold.len() == 0 && !window) {
            let Piece {
                envelope,
                data,
                body_start,
                ..
            } = piece;
            return self.emit(envelope, data, body_start, false);
        }
        self.hold.push(piece);
        self.resolve(false)
    }

    /// Settles what the held pieces can, as each arrives: judged at once,
    /// so an error is found where it lies, whatever the chunks.
    fn resolve(&mut self, at_end: bool) -> Result<(), Error> {
        while let Some(settled) = self.hold.next(at_end) {
            let Ok((envelope, bytes, body_start, joined)) = settled else {
                return Err(Error::MessageTooLarge {
                    message: self.count + 1,
                });
            };
            self.emit(envelope, bytes, body_start, joined)?;
        }
        Ok(())
    }

    /// A message, its body unquoted for the format.
    fn emit(
        &mut self,
        envelope: Vec<u8>,
        mut bytes: Vec<u8>,
        body_start: Option<usize>,
        by_length: bool,
    ) -> Result<(), Error> {
        self.count += 1;
        if self.count > self.limits.max_messages {
            return Err(Error::TooManyMessages);
        }
        if let Some(start) = body_start {
            unquote(&mut bytes, start, self.format);
        }
        self.ready.push(&envelope, &bytes, by_length);
        Ok(())
    }
}

/// Reads all of `file` at once: its messages, or the first error.
pub fn read(file: &[u8], format: Format, limits: Limits) -> Result<Vec<Message>, Error> {
    let mut reader = Reader::new(format, limits);
    let mut messages = Vec::new();
    // In pieces, taking as it goes: the settled messages are not kept twice.
    for piece in file.chunks(1 << 16) {
        reader.push(piece)?;
        messages.extend(core::iter::from_fn(|| reader.take_message()));
    }
    reader.finish()?;
    messages.extend(core::iter::from_fn(|| reader.take_message()));
    Ok(messages)
}

#[cfg(test)]
mod tests {
    use super::*;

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
