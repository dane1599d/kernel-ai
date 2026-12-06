//! Info and Tracks: what the file says about itself and its tracks. The
//! strings and the CodecPrivate bytes are borrowed from the input.

use alloc::vec::Vec;

use crate::ebml::{Elem, Reader, ascii, float, id, language, uint};
use crate::{Error, Limits};

/// The Segment's Info.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Info {
    /// Nanoseconds per tick of every timestamp (default 1,000,000).
    pub timecode_scale: u64,
    /// The duration in ticks, if the file says.
    pub duration: Option<f64>,
}

impl Default for Info {
    fn default() -> Self {
        Info {
            timecode_scale: 1_000_000,
            duration: None,
        }
    }
}

pub(crate) fn parse_info(data: &[u8], e: Elem, work: &mut u64) -> Result<Info, Error> {
    let mut info = Info::default();
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(c) = r.next()? {
        let c = c.known()?;
        match c.id {
            id::TIMECODE_SCALE => {
                info.timecode_scale = uint(c.bytes(data))?;
                if info.timecode_scale == 0 || info.timecode_scale > i64::MAX as u64 {
                    return Err(Error::BadValue);
                }
            }
            id::DURATION => info.duration = Some(float(c.bytes(data))?),
            _ => {}
        }
    }
    *work += r.work;
    Ok(info)
}

/// What a track carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackKind {
    Video,
    Audio,
    Subtitle,
    /// Any other TrackType, with its full value.
    Other(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Video {
    pub width: u32,
    pub height: u32,
    pub display_width: Option<u32>,
    pub display_height: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Audio {
    /// Hertz (default 8000).
    pub sampling_frequency: f64,
    /// Channels (default 1).
    pub channels: u32,
    pub bit_depth: Option<u32>,
}

/// One TrackEntry.
#[derive(Clone, Debug, PartialEq)]
pub struct Track<'a> {
    pub number: u64,
    pub uid: Option<u64>,
    pub kind: TrackKind,
    /// The codec id, such as `V_VP9` or `A_OPUS`. Nothing here decodes it.
    pub codec_id: &'a str,
    pub codec_private: Option<&'a [u8]>,
    pub default_duration_ns: Option<u64>,
    pub codec_delay_ns: Option<u64>,
    pub seek_pre_roll_ns: Option<u64>,
    pub language: Option<&'a str>,
    pub video: Option<Video>,
    pub audio: Option<Audio>,
}

pub(crate) fn parse_tracks<'a>(
    data: &'a [u8],
    e: Elem,
    lim: &Limits,
    work: &mut u64,
) -> Result<Vec<Track<'a>>, Error> {
    let mut tracks: Vec<Track<'a>> = Vec::new();
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(c) = r.next()? {
        let c = c.known()?;
        if c.id != id::TRACK_ENTRY {
            continue;
        }
        if tracks.len() >= lim.max_tracks {
            return Err(Error::TooMany);
        }
        let t = parse_entry(data, c, work)?;
        if tracks.iter().any(|o| o.number == t.number) {
            return Err(Error::DuplicateTrack);
        }
        tracks.push(t);
    }
    *work += r.work;
    Ok(tracks)
}

fn u32_of(b: &[u8]) -> Result<u32, Error> {
    u32::try_from(uint(b)?).map_err(|_| Error::BadValue)
}

fn parse_entry<'a>(data: &'a [u8], e: Elem, work: &mut u64) -> Result<Track<'a>, Error> {
    let (mut number, mut kind, mut codec_id) = (None, None, None);
    let mut t = Track {
        number: 0,
        uid: None,
        kind: TrackKind::Other(0),
        codec_id: "",
        codec_private: None,
        default_duration_ns: None,
        codec_delay_ns: None,
        seek_pre_roll_ns: None,
        language: None,
        video: None,
        audio: None,
    };
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(c) = r.next()? {
        let c = c.known()?;
        let b = c.bytes(data);
        match c.id {
            id::TRACK_NUMBER => number = Some(uint(b)?),
            id::TRACK_UID => t.uid = Some(uint(b)?),
            id::TRACK_TYPE => kind = Some(uint(b)?),
            id::CODEC_ID => codec_id = Some(ascii(b)?),
            id::CODEC_PRIVATE => t.codec_private = Some(b),
            id::DEFAULT_DURATION => t.default_duration_ns = Some(uint(b)?),
            id::CODEC_DELAY => t.codec_delay_ns = Some(uint(b)?),
            id::SEEK_PRE_ROLL => t.seek_pre_roll_ns = Some(uint(b)?),
            id::LANGUAGE => t.language = Some(language(b)?),
            // Compression or encryption of the frames (ContentEncodings):
            // refused, since nothing here undoes either.
            id::CONTENT_ENCODINGS => return Err(Error::Unsupported),
            id::VIDEO => t.video = Some(parse_video(data, c, work)?),
            id::AUDIO => t.audio = Some(parse_audio(data, c, work)?),
            _ => {}
        }
    }
    *work += r.work;
    t.number = number.filter(|n| *n != 0).ok_or(Error::BadTrack)?;
    t.codec_id = codec_id.ok_or(Error::BadTrack)?;
    t.kind = match kind.ok_or(Error::BadTrack)? {
        1 => TrackKind::Video,
        2 => TrackKind::Audio,
        0x11 => TrackKind::Subtitle,
        n => TrackKind::Other(n),
    };
    // The spec gives an audio track its defaults when it has no Audio; a
    // video track has none for its size, so without a Video it has none.
    if t.kind == TrackKind::Audio && t.audio.is_none() {
        t.audio = Some(Audio {
            sampling_frequency: 8000.0,
            channels: 1,
            bit_depth: None,
        });
    }
    Ok(t)
}

fn parse_video(data: &[u8], e: Elem, work: &mut u64) -> Result<Video, Error> {
    let (mut w, mut h) = (None, None);
    let mut v = Video {
        width: 0,
        height: 0,
        display_width: None,
        display_height: None,
    };
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(c) = r.next()? {
        let c = c.known()?;
        let b = c.bytes(data);
        match c.id {
            id::PIXEL_WIDTH => w = Some(u32_of(b)?),
            id::PIXEL_HEIGHT => h = Some(u32_of(b)?),
            id::DISPLAY_WIDTH => v.display_width = Some(u32_of(b)?),
            id::DISPLAY_HEIGHT => v.display_height = Some(u32_of(b)?),
            _ => {}
        }
    }
    *work += r.work;
    v.width = w.filter(|n| *n != 0).ok_or(Error::BadTrack)?;
    v.height = h.filter(|n| *n != 0).ok_or(Error::BadTrack)?;
    Ok(v)
}

fn parse_audio(data: &[u8], e: Elem, work: &mut u64) -> Result<Audio, Error> {
    let mut a = Audio {
        sampling_frequency: 8000.0,
        channels: 1,
        bit_depth: None,
    };
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(c) = r.next()? {
        let c = c.known()?;
        let b = c.bytes(data);
        match c.id {
            id::SAMPLING_FREQUENCY => a.sampling_frequency = float(b)?,
            id::CHANNELS => a.channels = u32_of(b)?,
            id::BIT_DEPTH => a.bit_depth = Some(u32_of(b)?),
            _ => {}
        }
    }
    *work += r.work;
    if a.channels == 0 || a.sampling_frequency <= 0.0 {
        return Err(Error::BadTrack);
    }
    Ok(a)
}
