//! Ogg Vorbis: the `ogg` crate's packets, lewton's headers and audio, with
//! the header packets checked first ([`crate::vguard`]).
//!
//! Only the first logical stream is decoded; packets of any other stream in
//! the file are skipped. Decoded to 16 bits.

use crate::{Audio, Error, Format, Limits, make_room, vguard};
use lewton::audio::{PreviousWindowRight, read_audio_packet_generic};
use lewton::header::{HeaderReadError, read_header_ident, read_header_setup};
use lewton::samples::{InterleavedSamples, Samples};
use ogg::{OggReadError, PacketReader};
use std::io::{Cursor, ErrorKind};

fn ogg_err(e: OggReadError) -> Error {
    match e {
        OggReadError::ReadError(io) if io.kind() == ErrorKind::UnexpectedEof => Error::Truncated,
        other => Error::Bad(other.to_string()),
    }
}

fn header_err(e: HeaderReadError) -> Error {
    match e {
        HeaderReadError::NotVorbisHeader => Error::Unsupported,
        HeaderReadError::EndOfPacket => Error::Truncated,
        other => Error::Bad(format!("Vorbis header: {other:?}")),
    }
}

pub(crate) fn decode(bytes: &[u8], limits: &Limits) -> Result<Audio, Error> {
    let mut rdr = PacketReader::new(Cursor::new(bytes));
    let first = rdr.read_packet_expected().map_err(ogg_err)?;
    let serial = first.stream_serial();
    let ident = read_header_ident(&first.data).map_err(header_err)?;
    if u16::from(ident.audio_channels) > limits.max_channels {
        return Err(Error::TooBig("channels"));
    }
    if ident.audio_sample_rate > limits.max_rate {
        return Err(Error::TooBig("sample rate"));
    }
    if ident.blocksize_1 >= 32 || 1u32 << ident.blocksize_1 > limits.max_frame {
        return Err(Error::TooBig("frame size"));
    }
    // lewton's residue type 2 sizes a u16 as channels x window.
    if u32::from(ident.audio_channels) << ident.blocksize_1 > u32::from(u16::MAX) {
        return Err(Error::TooBig("channels at this window size"));
    }

    let next = |rdr: &mut PacketReader<Cursor<&[u8]>>| loop {
        let p = rdr.read_packet_expected().map_err(ogg_err)?;
        if p.stream_serial() == serial {
            return Ok::<_, Error>(p);
        }
    };
    let comment_packet = next(&mut rdr)?;
    let (vendor, tags) = vguard::comment(&comment_packet.data, limits)?;
    let setup_packet = next(&mut rdr)?;
    vguard::setup(&setup_packet.data, ident.audio_channels)?;
    let setup = read_header_setup(
        &setup_packet.data,
        ident.audio_channels,
        (ident.blocksize_0, ident.blocksize_1),
    )
    .map_err(header_err)?;

    let channels = usize::from(ident.audio_channels);
    let mut pwr = PreviousWindowRight::new();
    let mut absgp: Option<u64> = None;
    let mut samples: Vec<i32> = Vec::new();
    let mut ended = false;
    while let Some(packet) = rdr.read_packet().map_err(ogg_err)? {
        if packet.stream_serial() != serial {
            continue;
        }
        let mut pcm: InterleavedSamples<i16> =
            read_audio_packet_generic(&ident, &setup, &packet.data, &mut pwr).map_err(
                |e| match e {
                    lewton::audio::AudioReadError::EndOfPacket => Error::Truncated,
                    other => Error::Bad(format!("Vorbis audio: {other:?}")),
                },
            )?;
        // The last packet is cut to the last page's granule position, as the
        // spec and libvorbis do.
        let granule = packet.absgp_page();
        if packet.last_in_stream() {
            // With no page ended yet (all the audio is on this page), what has
            // been decoded so far is where this packet starts.
            let at = absgp.unwrap_or((samples.len() / channels) as u64);
            let keep = granule.saturating_sub(at).min(pcm.num_samples() as u64);
            pcm.truncate(keep as usize);
        }
        if packet.last_in_page() {
            // -1 says no packet ends on the page; a granule must not go back.
            if granule != u64::MAX {
                if absgp.is_some_and(|at| granule < at) {
                    return Err(Error::Bad(
                        "a page's granule position goes backwards".into(),
                    ));
                }
                absgp = Some(granule);
            }
        } else if let Some(at) = absgp.as_mut() {
            *at = at.saturating_add(pcm.num_samples() as u64);
        }
        make_room(&mut samples, pcm.samples.len(), limits)?;
        samples.extend(pcm.samples.iter().map(|&s| i32::from(s)));
        if packet.last_in_stream() {
            ended = true;
            break;
        }
    }
    // A stream with no end-of-stream page was cut at a page boundary.
    if !ended {
        return Err(Error::Truncated);
    }
    Ok(Audio {
        format: Format::Vorbis,
        channels: channels as u16,
        rate: ident.audio_sample_rate,
        bits: 16,
        samples,
        vendor: Some(vendor),
        tags,
        channel_mask: None,
    })
}
