//! gzip around what is written: one member, deflated through miniz_oxide as
//! it goes, with its CRC-32 and size after it.

use crc32fast::Hasher;
use miniz_oxide::DataFormat;
use miniz_oxide::deflate::CompressionLevel;
use miniz_oxide::deflate::core::{CompressorOxide, TDEFLFlush, TDEFLStatus, compress};
use std::io::{self, Write};

/// The deflate output held before it is passed on.
const OUT: usize = 32 << 10;

/// A [`Write`] that gzips what it is given into `W`: a header (no name, no
/// time, so the same bytes give the same archive), raw deflate at the default
/// level, and the trailer [`GzipWriter::finish`] writes. Memory is the
/// compressor's state and a 32 KiB buffer, whatever is written. kaitar's
/// reader refuses what inflates past [`crate::Limits::max_ratio`] (250 times,
/// past a floor): 10 MiB of zeros packs about 1000:1 and is written fine,
/// then refused at the default limits.
pub struct GzipWriter<W: Write> {
    out: W,
    comp: Box<CompressorOxide>,
    crc: Hasher,
    len: u64,
    buf: Vec<u8>,
    started: bool,
}

impl<W: Write> GzipWriter<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            comp: Box::new(CompressorOxide::with_format_and_level(
                DataFormat::Raw,
                CompressionLevel::DefaultLevel,
            )),
            crc: Hasher::new(),
            len: 0,
            buf: vec![0; OUT],
            started: false,
        }
    }

    fn start(&mut self) -> io::Result<()> {
        if !self.started {
            self.started = true;
            // Magic, deflate, no flags, no time, no extra flags, OS unknown.
            self.out
                .write_all(&[0x1F, 0x8B, 8, 0, 0, 0, 0, 0, 0, 255])?;
        }
        Ok(())
    }

    /// Ends the member (deflate's last block, the CRC-32 and the size mod
    /// 2^32) and gives back `W`.
    pub fn finish(mut self) -> io::Result<W> {
        self.start()?;
        loop {
            let (status, _, n) = compress(&mut self.comp, &[], &mut self.buf, TDEFLFlush::Finish);
            self.out.write_all(&self.buf[..n])?;
            match status {
                TDEFLStatus::Done => break,
                TDEFLStatus::Okay => {}
                _ => return Err(io::Error::other("the compressor failed")),
            }
        }
        self.out.write_all(&self.crc.finalize().to_le_bytes())?;
        self.out.write_all(&(self.len as u32).to_le_bytes())?;
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<W: Write> Write for GzipWriter<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.start()?;
        self.crc.update(data);
        self.len += data.len() as u64;
        let mut rest = data;
        while !rest.is_empty() {
            let (status, used, n) = compress(&mut self.comp, rest, &mut self.buf, TDEFLFlush::None);
            self.out.write_all(&self.buf[..n])?;
            if !matches!(status, TDEFLStatus::Okay) || (used == 0 && n == 0) {
                return Err(io::Error::other("the compressor failed"));
            }
            rest = &rest[used..];
        }
        Ok(data.len())
    }

    /// Flushes `W` only: the deflate stream is not synced, so nothing
    /// written since the last full buffer need have reached it.
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
