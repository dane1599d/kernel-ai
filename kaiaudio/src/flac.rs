//! FLAC over claxon, bit-exact at the stream's depth.

use crate::{Audio, Error, Format, Limits, keep_tag, make_room};
use claxon::FlacReader;
use claxon::FlacReaderOptions;

/// The metadata blocks, walked before claxon reads them: claxon bounds a block's
/// length by 10 MiB, not by the bytes there, and allocates from the vendor
/// length and the comment count. A block longer than the file, or a comment
/// block whose counts the block cannot hold, is refused here.
fn walk(bytes: &[u8], limits: &Limits) -> Result<(), Error> {
    let mut at = 4usize;
    let mut first = true;
    loop {
        let h = bytes.get(at..at + 4).ok_or(Error::Truncated)?;
        at += 4;
        let (last, kind) = (h[0] & 0x80 != 0, h[0] & 0x7F);
        let len = usize::from(h[1]) << 16 | usize::from(h[2]) << 8 | usize::from(h[3]);
        if first && (kind != 0 || len != 34) {
            return Err(Error::Bad("the first block is not STREAMINFO".into()));
        }
        if kind == 127 {
            return Err(Error::Bad(
                "a metadata block has the invalid type 127".into(),
            ));
        }
        let body = bytes.get(at..at + len).ok_or(Error::Truncated)?;
        if kind == 4 {
            comments(body, limits)?;
        }
        at += len;
        first = false;
        if last {
            return Ok(());
        }
    }
}

/// A VORBIS_COMMENT block's vendor length, count and each length, against its
/// own bytes.
fn comments(body: &[u8], limits: &Limits) -> Result<(), Error> {
    let bad = || Error::Bad("a comment block's lengths run past the block".into());
    let mut at = 0usize;
    let word = |at: &mut usize| -> Result<usize, Error> {
        let b = body.get(*at..*at + 4).ok_or_else(bad)?;
        *at += 4;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let vendor = word(&mut at)?;
    if vendor > body.len() - at {
        return Err(bad());
    }
    at += vendor;
    let count = word(&mut at)?;
    if count > (body.len() - at) / 4 {
        return Err(bad());
    }
    if count > limits.max_tags.saturating_mul(16) {
        return Err(Error::TooBig("tags"));
    }
    for _ in 0..count {
        let len = word(&mut at)?;
        if len > body.len() - at {
            return Err(bad());
        }
        at += len;
    }
    Ok(())
}

pub(crate) fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
    walk(bytes, limits)?;
    let mut reader = FlacReader::new_ext(
        bytes,
        FlacReaderOptions {
            metadata_only: false,
            read_vorbis_comment: true,
        },
    )
    .map_err(map)?;
    let info = reader.streaminfo();
    if info.channels > u32::from(limits.max_channels) {
        return Err(Error::TooBig("channels"));
    }
    if info.sample_rate > limits.max_rate {
        return Err(Error::TooBig("sample rate"));
    }
    if u32::from(info.max_block_size) > limits.max_frame {
        return Err(Error::TooBig("frame size"));
    }
    // The frame header's depth codes (8, 12, 16, 20, 24 bits) are all claxon
    // can decode, so a STREAMINFO with any other depth cannot be honest.
    if ![8, 12, 16, 20, 24].contains(&info.bits_per_sample) {
        return Err(Error::Bad(format!(
            "STREAMINFO's depth of {} bits is not one a frame can have",
            info.bits_per_sample
        )));
    }
    let (low, high) = (
        -(1i64 << (info.bits_per_sample - 1)),
        (1i64 << (info.bits_per_sample - 1)) - 1,
    );
    let channels = info.channels as usize;
    // The header's count, when it gives one, is checked before anything is made.
    let declared = info.samples;
    if let Some(frames) = declared
        && frames.saturating_mul(channels as u64) > limits.max_samples
    {
        return Err(Error::TooBig("total samples"));
    }
    let mut vendor = None;
    let mut tags = Vec::new();
    if let Some(v) = reader.vendor() {
        vendor = Some(v.to_owned());
    }
    for (key, value) in reader.tags() {
        keep_tag(&mut tags, key, value, limits);
    }

    let mut samples: Vec<i32> = Vec::new();
    let mut frames = 0u64;
    let mut buffer = Vec::new();
    let mut blocks = reader.blocks();
    loop {
        let block = match blocks.read_next_or_eof(core::mem::take(&mut buffer)) {
            Ok(Some(block)) => block,
            Ok(None) => break,
            // A stream that stops inside a frame.
            Err(claxon::Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Err(Error::Truncated);
            }
            Err(e) => return Err(map(e)),
        };
        let duration = block.duration();
        if duration > limits.max_frame {
            return Err(Error::TooBig("frame size"));
        }
        if block.channels() as usize != channels {
            return Err(Error::Bad("a frame's channel count changed".into()));
        }
        let total = (frames + u64::from(duration)).saturating_mul(channels as u64);
        if total > limits.max_samples {
            return Err(Error::TooBig("total samples"));
        }
        make_room(&mut samples, duration as usize * channels, limits)?;
        for i in 0..duration as usize {
            for c in 0..channels as u32 {
                let s = block.sample(c, i as u32);
                // claxon decodes each frame at its own header's depth.
                if !(low..=high).contains(&i64::from(s)) {
                    return Err(Error::Bad("a sample is outside STREAMINFO's depth".into()));
                }
                samples.push(s);
            }
        }
        frames += u64::from(duration);
        buffer = block.into_buffer();
    }
    if let Some(declared) = declared
        && declared != frames
    {
        return Err(if frames < declared {
            Error::Truncated
        } else {
            Error::Bad(format!(
                "the header counts {declared} samples, the frames hold {frames}"
            ))
        });
    }
    Ok(Audio {
        format: Format::Flac,
        channels: channels as u16,
        rate: info.sample_rate,
        bits: info.bits_per_sample as u8,
        samples,
        vendor,
        tags,
        channel_mask: None,
    })
}

fn map(e: claxon::Error) -> Error {
    match e {
        claxon::Error::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            Error::Truncated
        }
        claxon::Error::Unsupported(what) => Error::Bad(format!("unsupported: {what}")),
        other => Error::Bad(other.to_string()),
    }
}
