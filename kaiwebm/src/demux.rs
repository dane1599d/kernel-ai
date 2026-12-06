//! The demuxer: one linear scan at open for Info, Tracks, Cues and where the
//! Clusters are, then a walk through the Clusters for the frames.

use alloc::vec::Vec;

use crate::ebml::{Elem, Reader, ascii, id, read_id, read_vint, sint, uint};
use crate::lace::{Lacing, split};
use crate::meta::{parse_info, parse_tracks};
use crate::{Error, Info, Limits, Track};

/// One entry of the Cues: a time, a track, and where that track's cluster is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CuePoint {
    /// In ticks of [`Info::timecode_scale`].
    pub time: u64,
    pub track: u64,
    /// Bytes from the start of the Segment's body to the Cluster.
    pub cluster_position: u64,
}

/// One frame. It borrows its bytes from the input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    pub track: u64,
    /// Nanoseconds. A laced frame is placed after the one before it by the
    /// track's default duration, when the track has one.
    pub timestamp_ns: i64,
    pub keyframe: bool,
    pub invisible: bool,
    pub discardable: bool,
    /// The block's duration, else the track's default duration.
    pub duration_ns: Option<u64>,
    pub data: &'a [u8],
}

#[derive(Clone, Copy)]
struct Span {
    start: usize,
    body: usize,
    end: usize,
}

#[derive(Clone, Copy)]
struct Cur {
    pos: usize,
    end: usize,
    timecode: Option<u64>,
}

struct Pend {
    start: usize,
    len: usize,
    track: u64,
    ns: i64,
    keyframe: bool,
    invisible: bool,
    discardable: bool,
    duration: Option<u64>,
}

pub struct Demuxer<'a> {
    data: &'a [u8],
    lim: Limits,
    info: Info,
    tracks: Vec<Track<'a>>,
    by_number: Vec<(u64, usize)>,
    cues: Vec<CuePoint>,
    spans: Vec<Span>,
    seg_body: usize,
    next_cluster: usize,
    cur: Option<Cur>,
    pending: Vec<Pend>,
    pend_i: usize,
    frames: u64,
    work: u64,
}

impl<'a> Demuxer<'a> {
    pub fn new(data: &'a [u8]) -> Result<Self, Error> {
        Self::with_limits(data, Limits::default())
    }

    pub fn with_limits(data: &'a [u8], lim: Limits) -> Result<Self, Error> {
        let mut work = 0u64;
        let mut top = Reader::new(data, 0, data.len());
        let head = top.next()?.ok_or(Error::BadHeader)?;
        if head.id != id::EBML {
            return Err(Error::BadHeader);
        }
        check_header(data, head.known()?, &mut work)?;
        let mut seg = None;
        while let Some(e) = top.next()? {
            if e.id == id::SEGMENT {
                seg = Some(e);
                break;
            }
            e.known()?;
        }
        work += top.work;
        let seg = seg.ok_or(Error::NoSegment)?;

        let (mut info, mut tracks, mut cues) = (None, None, None);
        let mut spans: Vec<Span> = Vec::new();
        let mut r = Reader::new(data, seg.body, seg.end);
        while let Some(mut c) = r.next()? {
            match c.id {
                id::INFO => {
                    if info
                        .replace(parse_info(data, c.known()?, &mut work)?)
                        .is_some()
                    {
                        return Err(Error::Duplicate);
                    }
                }
                id::TRACKS => {
                    if tracks
                        .replace(parse_tracks(data, c.known()?, &lim, &mut work)?)
                        .is_some()
                    {
                        return Err(Error::Duplicate);
                    }
                }
                id::CUES => {
                    if cues
                        .replace(parse_cues(data, c.known()?, &lim, &mut work)?)
                        .is_some()
                    {
                        return Err(Error::Duplicate);
                    }
                }
                id::CLUSTER => {
                    if c.unknown {
                        c.end = cluster_end(data, c.body, seg.end, &mut work)?;
                        r.pos = c.end;
                    }
                    if spans.len() >= lim.max_clusters {
                        return Err(Error::TooMany);
                    }
                    spans.push(Span {
                        start: c.start,
                        body: c.body,
                        end: c.end,
                    });
                }
                _ => {
                    c.known()?;
                }
            }
        }
        work += r.work;

        let tracks = tracks.filter(|t| !t.is_empty()).ok_or(Error::NoTracks)?;
        let mut by_number: Vec<(u64, usize)> = tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.number, i))
            .collect();
        by_number.sort_unstable();
        let cues = cues.unwrap_or_default();
        let seg_len = (seg.end - seg.body) as u64;
        for c in &cues {
            if c.cluster_position >= seg_len
                || by_number.binary_search_by_key(&c.track, |p| p.0).is_err()
            {
                return Err(Error::BadCue);
            }
        }
        Ok(Demuxer {
            data,
            lim,
            info: info.unwrap_or_default(),
            tracks,
            by_number,
            cues,
            spans,
            seg_body: seg.body,
            next_cluster: 0,
            cur: None,
            pending: Vec::new(),
            pend_i: 0,
            frames: 0,
            work,
        })
    }

    pub fn info(&self) -> &Info {
        &self.info
    }
    pub fn tracks(&self) -> &[Track<'a>] {
        &self.tracks
    }
    pub fn cues(&self) -> &[CuePoint] {
        &self.cues
    }
    pub fn cluster_count(&self) -> usize {
        self.spans.len()
    }
    /// Element headers, lace bytes and frames handled so far: at most about
    /// three times the input's length, however hostile the input. (A Xiph
    /// block of 255 empty frames is 263 bytes and counts about 770; the
    /// children of an unknown-size Cluster are looked at twice, once to find
    /// its end and once to read them.)
    pub fn work(&self) -> u64 {
        self.work
    }

    /// Start again from the first cluster.
    pub fn rewind(&mut self) {
        self.goto(0);
    }

    fn goto(&mut self, cluster: usize) {
        self.next_cluster = cluster;
        self.cur = None;
        self.pending.clear();
        self.pend_i = 0;
        self.frames = 0;
    }

    /// Go to the cluster the Cues name for `ns` nanoseconds: of the Cue
    /// points (for one track, if given) the latest at or before it, or the
    /// earliest if all are after it. The next frames come from the start of
    /// that cluster; the caller drops the ones before its target.
    pub fn seek(&mut self, ns: i64, track: Option<u64>) -> Result<CuePoint, Error> {
        let target = if ns < 0 {
            0
        } else {
            ns as u64 / self.info.timecode_scale
        };
        let mut at_or_before: Option<CuePoint> = None;
        let mut earliest: Option<CuePoint> = None;
        for c in self
            .cues
            .iter()
            .filter(|c| track.is_none_or(|t| c.track == t))
        {
            if c.time <= target && at_or_before.is_none_or(|b| c.time > b.time) {
                at_or_before = Some(*c);
            }
            if earliest.is_none_or(|b| c.time < b.time) {
                earliest = Some(*c);
            }
        }
        self.work += self.cues.len() as u64;
        let cue = at_or_before.or(earliest).ok_or(Error::NoCues)?;
        let at = usize::try_from(cue.cluster_position)
            .ok()
            .and_then(|p| self.seg_body.checked_add(p))
            .ok_or(Error::BadCue)?;
        let i = self
            .spans
            .binary_search_by_key(&at, |s| s.start)
            .map_err(|_| Error::BadCue)?;
        self.goto(i);
        Ok(cue)
    }

    /// The next frame, or `None` at the end. After an error there are no
    /// more frames, until [`Demuxer::seek`] or [`Demuxer::rewind`] starts
    /// again.
    pub fn next_frame(&mut self) -> Result<Option<Frame<'a>>, Error> {
        match self.step() {
            Err(e) => {
                self.goto(self.spans.len());
                Err(e)
            }
            ok => ok,
        }
    }

    fn step(&mut self) -> Result<Option<Frame<'a>>, Error> {
        let data = self.data;
        loop {
            if let Some(p) = self.pending.get(self.pend_i) {
                self.pend_i += 1;
                return Ok(Some(Frame {
                    track: p.track,
                    timestamp_ns: p.ns,
                    keyframe: p.keyframe,
                    invisible: p.invisible,
                    discardable: p.discardable,
                    duration_ns: p.duration,
                    data: &data[p.start..p.start + p.len],
                }));
            }
            let Some(mut cur) = self.cur else {
                let Some(s) = self.spans.get(self.next_cluster) else {
                    return Ok(None);
                };
                self.cur = Some(Cur {
                    pos: s.body,
                    end: s.end,
                    timecode: None,
                });
                self.next_cluster += 1;
                continue;
            };
            let mut r = Reader::new(data, cur.pos, cur.end);
            let child = r.next()?;
            self.work += r.work;
            cur.pos = r.pos;
            self.cur = Some(cur);
            let Some(c) = child else {
                self.cur = None;
                continue;
            };
            let c = c.known()?;
            match c.id {
                id::TIMECODE => {
                    if let Some(cur) = self.cur.as_mut() {
                        cur.timecode = Some(uint(c.bytes(data))?);
                    }
                }
                id::SIMPLE_BLOCK => self.block(c, true, true, None, cur.timecode)?,
                id::BLOCK_GROUP => self.group(c, cur.timecode)?,
                _ => {}
            }
        }
    }

    fn group(&mut self, e: Elem, timecode: Option<u64>) -> Result<(), Error> {
        let data = self.data;
        let (mut block, mut referenced, mut duration) = (None, false, None);
        let mut r = Reader::new(data, e.body, e.end);
        while let Some(c) = r.next()? {
            let c = c.known()?;
            match c.id {
                id::BLOCK if block.is_none() => block = Some(c),
                id::BLOCK => return Err(Error::BadBlock),
                id::REFERENCE_BLOCK => {
                    sint(c.bytes(data))?;
                    referenced = true;
                }
                id::BLOCK_DURATION => duration = Some(uint(c.bytes(data))?),
                _ => {}
            }
        }
        self.work += r.work;
        let b = block.ok_or(Error::BadBlock)?;
        self.block(b, false, !referenced, duration, timecode)
    }

    /// Queue the frames of one Block or SimpleBlock.
    fn block(
        &mut self,
        e: Elem,
        simple: bool,
        key: bool,
        duration: Option<u64>,
        timecode: Option<u64>,
    ) -> Result<(), Error> {
        let b = e.bytes(self.data);
        let cluster_tc = timecode.ok_or(Error::BadBlock)?;
        let (number, n, _) = read_vint(b).map_err(|_| Error::BadBlock)?;
        let head = b.get(n..n + 3).ok_or(Error::BadBlock)?;
        let rel = i16::from_be_bytes([head[0], head[1]]);
        let flags = head[2];
        let payload = &b[n + 3..];
        let ti = self
            .by_number
            .binary_search_by_key(&number, |p| p.0)
            .map_err(|_| Error::BadBlock)?;
        let track = &self.tracks[self.by_number[ti].1];

        let lace = split(
            Lacing::from_flags(flags),
            payload,
            self.lim.max_lace,
            &mut self.work,
        )?;
        self.frames = self.frames.saturating_add(lace.len() as u64);
        if self.frames > self.lim.max_frames {
            return Err(Error::TooMany);
        }
        let scale = i64::try_from(self.info.timecode_scale).map_err(|_| Error::Overflow)?;
        let ticks = i64::try_from(cluster_tc)
            .map_err(|_| Error::Overflow)?
            .checked_add(rel as i64)
            .ok_or(Error::Overflow)?;
        let base = ticks.checked_mul(scale).ok_or(Error::Overflow)?;
        // The default duration is converted only when a lace needs it to
        // space its frames; a huge one does not trouble an unlaced block.
        let step = match track.default_duration_ns {
            Some(d) if lace.len() > 1 => Some(i64::try_from(d).map_err(|_| Error::Overflow)?),
            _ => None,
        };
        let own = match (lace.len(), duration) {
            (1, Some(d)) => Some(
                d.checked_mul(self.info.timecode_scale)
                    .ok_or(Error::Overflow)?,
            ),
            _ => track.default_duration_ns,
        };
        let (number, base_off) = (track.number, e.body + n + 3);
        self.pending.clear();
        self.pend_i = 0;
        for (i, (off, len)) in lace.into_iter().enumerate() {
            let ns = match step {
                Some(s) => base
                    .checked_add(s.checked_mul(i as i64).ok_or(Error::Overflow)?)
                    .ok_or(Error::Overflow)?,
                None => base,
            };
            self.pending.push(Pend {
                start: base_off + off,
                len,
                track: number,
                ns,
                keyframe: if simple { flags & 0x80 != 0 } else { key },
                invisible: flags & 0x08 != 0,
                discardable: simple && flags & 0x01 != 0,
                duration: own,
            });
        }
        self.work += self.pending.len() as u64;
        Ok(())
    }
}

/// The EBML header: a DocType of `webm` or `matroska` and nothing refused.
fn check_header(data: &[u8], e: Elem, work: &mut u64) -> Result<(), Error> {
    let mut doc = None;
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(c) = r.next()? {
        let c = c.known()?;
        if c.id == id::DOC_TYPE {
            doc = Some(ascii(c.bytes(data)).map_err(|_| Error::BadHeader)?);
        }
    }
    *work += r.work;
    match doc {
        Some("webm" | "matroska") => Ok(()),
        _ => Err(Error::BadHeader),
    }
}

/// Where a Cluster of unknown size ends: at the first element that cannot
/// sit inside a Cluster, or at the end of the parent.
fn cluster_end(data: &[u8], body: usize, limit: usize, work: &mut u64) -> Result<usize, Error> {
    let mut pos = body;
    while pos < limit {
        *work += 1;
        let rest = &data[pos..limit];
        let (eid, n) = read_id(rest)?;
        if !id::in_cluster(eid) {
            return Ok(pos);
        }
        let (size, m, unknown) = read_vint(&rest[n..])?;
        if unknown {
            return Err(Error::UnknownSize);
        }
        if size > (rest.len() - n - m) as u64 {
            return Err(Error::PastEnd);
        }
        pos += n + m + size as usize;
    }
    Ok(limit)
}

fn parse_cues(data: &[u8], e: Elem, lim: &Limits, work: &mut u64) -> Result<Vec<CuePoint>, Error> {
    let mut cues: Vec<CuePoint> = Vec::new();
    let mut r = Reader::new(data, e.body, e.end);
    while let Some(p) = r.next()? {
        let p = p.known()?;
        if p.id != id::CUE_POINT {
            continue;
        }
        let mut time = None;
        let mut at: Vec<(u64, u64)> = Vec::new();
        let mut pr = Reader::new(data, p.body, p.end);
        while let Some(c) = pr.next()? {
            let c = c.known()?;
            match c.id {
                id::CUE_TIME => time = Some(uint(c.bytes(data))?),
                id::CUE_TRACK_POSITIONS => {
                    let (mut track, mut pos) = (None, None);
                    let mut tr = Reader::new(data, c.body, c.end);
                    while let Some(f) = tr.next()? {
                        let f = f.known()?;
                        match f.id {
                            id::CUE_TRACK => track = Some(uint(f.bytes(data))?),
                            id::CUE_CLUSTER_POSITION => pos = Some(uint(f.bytes(data))?),
                            _ => {}
                        }
                    }
                    *work += tr.work;
                    at.push((track.ok_or(Error::BadCue)?, pos.ok_or(Error::BadCue)?));
                    if cues.len() + at.len() > lim.max_cues {
                        return Err(Error::TooMany);
                    }
                }
                _ => {}
            }
        }
        *work += pr.work;
        let time = time.ok_or(Error::BadCue)?;
        cues.extend(at.into_iter().map(|(track, cluster_position)| CuePoint {
            time,
            track,
            cluster_position,
        }));
    }
    *work += r.work;
    Ok(cues)
}
