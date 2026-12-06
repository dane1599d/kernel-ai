//! FLAC over claxon, bit-exact at the stream's depth.

use crate::{Audio, Error, Format, Limits, keep_tag};
use claxon::FlacReader;
use claxon::FlacReaderOptions;

pub(crate) fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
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
        samples.reserve(duration as usize * channels);
        for i in 0..duration as usize {
            for c in 0..channels as u32 {
                samples.push(block.sample(c, i as u32));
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
