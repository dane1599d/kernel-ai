//! The tar's bytes: the archive as it is, or a gzip member inflated as it is
//! read, its ratio checked as it grows and its CRC-32 and size at its end.

use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

use crate::{Error, Limits};

/// Inflated bytes held at a time.
const OUT: usize = 64 * 1024;
/// The most NULs taken after a gzip member (padding to a block or record by
/// whatever wrote it).
const MAX_GZIP_PAD: usize = 64 * 1024;

/// RFC 1952's flag bits.
const FHCRC: u8 = 0x02;
const FEXTRA: u8 = 0x04;
const FNAME: u8 = 0x08;
const FCOMMENT: u8 = 0x10;
const RESERVED: u8 = 0xE0;

/// Whether `bytes` starts as a gzip stream does.
pub(crate) fn is_gzip(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0x1F, 0x8B])
}

/// Where the tar's bytes come from.
pub(crate) enum Source<'a> {
    Plain { bytes: &'a [u8], at: usize },
    Gzip(Box<Gzip<'a>>),
}

pub(crate) struct Gzip<'a> {
    input: &'a [u8],
    /// The next compressed byte.
    at: usize,
    state: Box<InflateState>,
    out: Vec<u8>,
    start: usize,
    end: usize,
    crc: crc32fast::Hasher,
    /// Inflated bytes so far.
    inflated: u64,
    /// The trailer is read and checked.
    done: bool,
    max_ratio: u64,
    ratio_floor: u64,
}

impl<'a> Source<'a> {
    pub(crate) fn new(bytes: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        if !is_gzip(bytes) {
            return Ok(Source::Plain { bytes, at: 0 });
        }
        let at = gzip_header(bytes)?;
        Ok(Source::Gzip(Box::new(Gzip {
            input: bytes,
            at,
            state: InflateState::new_boxed(DataFormat::Raw),
            out: vec![0; OUT],
            start: 0,
            end: 0,
            crc: crc32fast::Hasher::new(),
            inflated: 0,
            done: false,
            max_ratio: limits.max_ratio,
            ratio_floor: limits.ratio_floor,
        })))
    }

    /// Up to `buf.len()` bytes; 0 only at the end of the tar.
    pub(crate) fn read(&mut self, buf: &mut [u8]) -> Result<usize, Error> {
        match self {
            Source::Plain { bytes, at } => {
                let n = buf.len().min(bytes.len() - *at);
                buf[..n].copy_from_slice(&bytes[*at..*at + n]);
                *at += n;
                Ok(n)
            }
            Source::Gzip(g) => {
                if g.start == g.end {
                    g.fill()?;
                }
                let n = buf.len().min(g.end - g.start);
                buf[..n].copy_from_slice(&g.out[g.start..g.start + n]);
                g.start += n;
                Ok(n)
            }
        }
    }

    /// Fills `buf`: `false` if the tar ends right before it, [`Error::Truncated`]
    /// if it ends inside it.
    pub(crate) fn fill(&mut self, buf: &mut [u8]) -> Result<bool, Error> {
        let mut got = 0;
        while got < buf.len() {
            match self.read(&mut buf[got..])? {
                0 if got == 0 => return Ok(false),
                0 => return Err(Error::Truncated),
                n => got += n,
            }
        }
        Ok(true)
    }

    /// Reads `n` bytes, each piece to `each`.
    pub(crate) fn take(
        &mut self,
        mut n: u64,
        mut each: impl FnMut(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut buf = [0u8; 8192];
        while n > 0 {
            let want = n.min(buf.len() as u64) as usize;
            let got = self.read(&mut buf[..want])?;
            if got == 0 {
                return Err(Error::Truncated);
            }
            each(&buf[..got])?;
            n -= got as u64;
        }
        Ok(())
    }

    /// After the tar's end: what is left must be zeros (a tar is padded to its
    /// record size), and a gzip stream must end with a good trailer and
    /// nothing after it.
    pub(crate) fn finish(&mut self) -> Result<(), Error> {
        let mut buf = [0u8; 8192];
        loop {
            let n = self.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            if buf[..n].iter().any(|&b| b != 0) {
                return Err(Error::NotTar("there is data after its end"));
            }
        }
    }
}

impl Gzip<'_> {
    /// Inflates the next piece into `out`, or reads and checks the trailer.
    fn fill(&mut self) -> Result<(), Error> {
        self.start = 0;
        self.end = 0;
        while self.end == 0 && !self.done {
            let result = inflate(
                &mut self.state,
                &self.input[self.at..],
                &mut self.out,
                MZFlush::None,
            );
            self.at += result.bytes_consumed;
            self.end = result.bytes_written;
            self.crc.update(&self.out[..self.end]);
            self.inflated += self.end as u64;
            if self.inflated > self.ratio_floor
                && self.inflated / (self.at as u64).max(1) > self.max_ratio
            {
                return Err(Error::Ratio);
            }
            match result.status {
                Ok(MZStatus::StreamEnd) => self.trailer()?,
                Ok(_) if result.bytes_consumed == 0 && result.bytes_written == 0 => {
                    return Err(Error::Gzip("its deflate data makes no progress"));
                }
                Ok(_) => {}
                Err(MZError::Buf) if self.at == self.input.len() => {
                    if self.end == 0 {
                        return Err(Error::Gzip("it ends inside its deflate data"));
                    }
                }
                Err(MZError::Buf) if result.bytes_consumed == 0 && result.bytes_written == 0 => {
                    return Err(Error::Gzip("its deflate data makes no progress"));
                }
                Err(MZError::Buf) => {}
                Err(_) => return Err(Error::Gzip("its deflate data does not inflate")),
            }
        }
        Ok(())
    }

    /// The CRC-32 and size (mod 2^32) of what was inflated, then the end.
    fn trailer(&mut self) -> Result<(), Error> {
        let t = self
            .input
            .get(self.at..self.at + 8)
            .ok_or(Error::Gzip("it ends inside its trailer"))?;
        let word = |i: usize| u32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
        if word(0) != self.crc.clone().finalize() {
            return Err(Error::Gzip("its CRC-32 is wrong"));
        }
        if word(4) != self.inflated as u32 {
            return Err(Error::Gzip("its size is wrong"));
        }
        self.at += 8;
        let after = &self.input[self.at..];
        if after.len() > MAX_GZIP_PAD || after.iter().any(|&b| b != 0) {
            return Err(Error::Gzip("there are bytes after its stream"));
        }
        self.done = true;
        Ok(())
    }
}

/// The length of the gzip header at the start of `bytes` (RFC 1952), checked.
fn gzip_header(bytes: &[u8]) -> Result<usize, Error> {
    let short = Error::Gzip("it ends inside its header");
    let fixed = bytes.get(..10).ok_or(short.clone())?;
    if fixed[2] != 8 {
        return Err(Error::Gzip("it is not deflate"));
    }
    let flags = fixed[3];
    if flags & RESERVED != 0 {
        return Err(Error::Gzip("its header sets a reserved flag"));
    }
    let mut at = 10;
    if flags & FEXTRA != 0 {
        let len = bytes.get(at..at + 2).ok_or(short.clone())?;
        at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
        if bytes.len() < at {
            return Err(short);
        }
    }
    for flag in [FNAME, FCOMMENT] {
        if flags & flag != 0 {
            let end = bytes[at..]
                .iter()
                .position(|&b| b == 0)
                .ok_or(short.clone())?;
            at += end + 1;
        }
    }
    if flags & FHCRC != 0 {
        let crc = bytes.get(at..at + 2).ok_or(short)?;
        if (crc32fast::hash(&bytes[..at]) as u16).to_le_bytes() != crc {
            return Err(Error::Gzip("its header's CRC is wrong"));
        }
        at += 2;
    }
    Ok(at)
}
