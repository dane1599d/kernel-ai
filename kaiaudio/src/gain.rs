//! ReplayGain from the tags a file already has: `REPLAYGAIN_TRACK_GAIN` and
//! `REPLAYGAIN_ALBUM_GAIN` (`-6.50 dB`), their `_PEAK` tags (`0.988`), and
//! Opus's `R128_TRACK_GAIN` and `R128_ALBUM_GAIN` (a whole number in Q7.8
//! dB), turned into the linear factor a player multiplies its samples by.
//! Pure arithmetic: nothing here reads a file or touches a sample until
//! [`apply`] is asked to.
//!
//! **Reading** is strict, so a tag that is wrong is not guessed at: a number
//! is an optional sign, ASCII digits with an optional `.` and more digits,
//! and for a gain an optional space and `dB` in any case. `+inf dB`, `nan`,
//! `-6,50 dB`, `1e2`, a word, a second number and a value over
//! [`MAX_VALUE_LEN`] bytes are no tag at all (they do not stop the others). A
//! gain is held to [`MIN_GAIN_DB`] to [`MAX_GAIN_DB`] (a tag of `+60 dB` reads
//! as +24 and says it was clamped). A peak must be above 0 and finite; 0, a
//! negative one or one that does not parse is no peak. R128 gains are
//! `i16` in 1/256 dB; they are relative to -23 LUFS, so they are moved up
//! [`R128_TO_REPLAYGAIN_DB`] (5 dB) to the ReplayGain reference (-18 LUFS)
//! before they are used with a preamp as the ReplayGain ones are. R128 has no
//! peak tag.
//!
//! **One rule when both are there:** for each of track and album, a
//! `REPLAYGAIN_` gain wins over an `R128_` one (it comes with a peak), and
//! R128 is used only when the ReplayGain gain for that scope is missing or
//! unreadable.
//!
//! **Choosing:** [`Settings::mode`] picks track or album; with
//! [`Settings::fallback`] the other one is used when the chosen one is
//! missing (a file with only an album gain, played in track mode), and
//! with none the factor is [`Settings::untagged_db`] (0 dB, a factor of 1). The
//! preamp (held to +-[`MAX_PREAMP_DB`]) is added to a tagged gain; to an
//! untagged file it is added too, unless `preamp_untagged` is off. With
//! [`Settings::prevent_clipping`] the factor is cut to `1 / peak` of the scope
//! used when its peak is known, so a loud file is not pushed past full scale.

use crate::Audio;

/// The longest tag value read, in bytes; a longer one is ignored unread.
pub const MAX_VALUE_LEN: usize = 64;
/// The least gain a tag may ask for.
pub const MIN_GAIN_DB: f64 = -60.0;
/// The most gain a tag may ask for.
pub const MAX_GAIN_DB: f64 = 24.0;
/// The most preamp either way.
pub const MAX_PREAMP_DB: f64 = 15.0;
/// What an R128 gain is moved up by, -23 LUFS to ReplayGain's -18.
pub const R128_TO_REPLAYGAIN_DB: f64 = 5.0;

/// A gain in dB and whether it was held to the range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Db {
    pub db: f64,
    pub clamped: bool,
}

/// What a file's tags say.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReplayGain {
    pub track_gain: Option<Db>,
    pub track_peak: Option<f64>,
    pub album_gain: Option<Db>,
    pub album_peak: Option<f64>,
    /// `R128_TRACK_GAIN`, in dB (after the shift to ReplayGain's reference).
    pub r128_track: Option<Db>,
    pub r128_album: Option<Db>,
}

/// Which gain to play by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Track,
    Album,
}

/// How the factor is worked out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    /// Use the other scope's gain when the chosen one is missing.
    pub fallback: bool,
    pub preamp_db: f64,
    /// Whether an untagged file gets the preamp too.
    pub preamp_untagged: bool,
    /// The gain of a file with no usable tag.
    pub untagged_db: f64,
    pub prevent_clipping: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            mode: Mode::Track,
            fallback: true,
            preamp_db: 0.0,
            preamp_untagged: false,
            untagged_db: 0.0,
            prevent_clipping: true,
        }
    }
}

/// Where the gain came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    TrackGain,
    AlbumGain,
    TrackR128,
    AlbumR128,
    /// No usable tag: the untagged gain.
    None,
}

/// The answer: multiply every sample by `factor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Applied {
    pub factor: f64,
    /// The gain `factor` stands for, in dB.
    pub db: f64,
    pub source: Source,
    /// The tag's gain was held to the range.
    pub clamped: bool,
    /// The factor was cut so the peak stays at or under full scale.
    pub limited_by_peak: bool,
}

/// An unsigned decimal `1`, `0.988`, `.5`-less: digits, then optionally a
/// point and digits. None for anything else, including a sign, an exponent,
/// `inf` and `nan`.
fn decimal(s: &str) -> Option<f64> {
    let (int, frac) = match s.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (s, None),
    };
    let digits = |d: &str| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit());
    if !digits(int) || frac.is_some_and(|f| !digits(f)) {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// `-6.50 dB`, `+3.2`, `0.5db`: a gain in dB, held to the range.
fn gain(value: &str) -> Option<Db> {
    if value.len() > MAX_VALUE_LEN {
        return None;
    }
    let s = value.trim_matches([' ', '\t']);
    // The unit, if there is one, goes first.
    let s = match s.len().checked_sub(2).and_then(|i| s.get(i..)) {
        Some(u) if u.eq_ignore_ascii_case("db") => s[..s.len() - 2].trim_end_matches([' ', '\t']),
        _ => s,
    };
    let (neg, body) = match s.as_bytes().first()? {
        b'-' => (true, &s[1..]),
        b'+' => (false, &s[1..]),
        _ => (false, s),
    };
    let v = decimal(body)?;
    let v = if neg { -v } else { v };
    let c = v.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
    Some(Db {
        db: c,
        clamped: c != v,
    })
}

/// A peak: above 0, finite.
fn peak(value: &str) -> Option<f64> {
    if value.len() > MAX_VALUE_LEN {
        return None;
    }
    decimal(value.trim_matches([' ', '\t'])).filter(|&p| p > 0.0)
}

/// `R128_*_GAIN`: a whole `i16` in 1/256 dB, moved to ReplayGain's reference.
fn r128(value: &str) -> Option<Db> {
    if value.len() > MAX_VALUE_LEN {
        return None;
    }
    let s = value.trim_matches([' ', '\t']);
    let body = s.strip_prefix('+').unwrap_or(s);
    // An integer only: `-3`, `256`; not `1.5`, not empty.
    let digits = body.strip_prefix('-').unwrap_or(body);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let q: i16 = body.parse().ok()?;
    let v = f64::from(q) / 256.0 + R128_TO_REPLAYGAIN_DB;
    let c = v.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
    Some(Db {
        db: c,
        clamped: c != v,
    })
}

/// The first tag named `key` (any case) whose value `read` accepts.
fn first<'a, T>(
    tags: impl Iterator<Item = (&'a str, &'a str)>,
    key: &str,
    read: impl Fn(&str) -> Option<T>,
) -> Option<T> {
    tags.filter(|(k, _)| k.eq_ignore_ascii_case(key))
        .find_map(|(_, v)| read(v))
}

impl ReplayGain {
    /// What the tags say: the first tag of each name (any case) that reads.
    pub fn from_tags<'a>(tags: impl Iterator<Item = (&'a str, &'a str)> + Clone) -> Self {
        ReplayGain {
            track_gain: first(tags.clone(), "REPLAYGAIN_TRACK_GAIN", gain),
            track_peak: first(tags.clone(), "REPLAYGAIN_TRACK_PEAK", peak),
            album_gain: first(tags.clone(), "REPLAYGAIN_ALBUM_GAIN", gain),
            album_peak: first(tags.clone(), "REPLAYGAIN_ALBUM_PEAK", peak),
            r128_track: first(tags.clone(), "R128_TRACK_GAIN", r128),
            r128_album: first(tags, "R128_ALBUM_GAIN", r128),
        }
    }

    /// What a decoded file's tags say.
    pub fn from_audio(a: &Audio) -> Self {
        Self::from_tags(a.tags.iter().map(|t| (t.key.as_str(), t.value.as_str())))
    }

    /// The gain and peak of one scope: its `REPLAYGAIN_` gain, else its R128
    /// one (with no peak).
    fn scope(&self, album: bool) -> Option<(Db, Option<f64>, Source)> {
        let (g, p, r, rs, gs) = if album {
            (
                self.album_gain,
                self.album_peak,
                self.r128_album,
                Source::AlbumR128,
                Source::AlbumGain,
            )
        } else {
            (
                self.track_gain,
                self.track_peak,
                self.r128_track,
                Source::TrackR128,
                Source::TrackGain,
            )
        };
        match (g, r) {
            (Some(g), _) => Some((g, p, gs)),
            (None, Some(r)) => Some((r, None, rs)),
            (None, None) => None,
        }
    }

    /// The factor to scale samples by under `settings`.
    pub fn factor(&self, settings: &Settings) -> Applied {
        let album = settings.mode == Mode::Album;
        let preamp = if settings.preamp_db.is_finite() {
            settings.preamp_db.clamp(-MAX_PREAMP_DB, MAX_PREAMP_DB)
        } else {
            0.0
        };
        let chosen = self
            .scope(album)
            .or_else(|| settings.fallback.then(|| self.scope(!album)).flatten());
        let (db, peak, source, clamped) = match chosen {
            Some((g, p, s)) => (g.db + preamp, p, s, g.clamped),
            None => {
                let base = if settings.untagged_db.is_finite() {
                    settings.untagged_db.clamp(MIN_GAIN_DB, MAX_GAIN_DB)
                } else {
                    0.0
                };
                let pre = if settings.preamp_untagged {
                    preamp
                } else {
                    0.0
                };
                (base + pre, None, Source::None, false)
            }
        };
        let mut factor = from_db(db);
        let mut limited = false;
        if settings.prevent_clipping
            && let Some(p) = peak
            && factor * p > 1.0
        {
            factor = 1.0 / p;
            limited = true;
        }
        Applied {
            factor,
            db: 20.0 * log10(factor),
            source,
            clamped,
            limited_by_peak: limited,
        }
    }
}

/// dB to a linear factor.
pub fn from_db(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

fn log10(x: f64) -> f64 {
    x.log10()
}

/// Scales `samples` (as the file has them, `bits` deep) by `factor`, rounded
/// to the nearest and held to the range of `bits`, so a factor over 1 clips
/// rather than wraps. A factor that is not finite or is negative leaves the
/// samples as they are.
pub fn apply(samples: &mut [i32], bits: u8, factor: f64) {
    if !factor.is_finite() || factor < 0.0 || !(1..=32).contains(&bits) {
        return;
    }
    let max = (1i64 << (bits - 1)) - 1;
    let min = -(1i64 << (bits - 1));
    for s in samples {
        let v = (f64::from(*s) * factor).round();
        *s = (v as i64).clamp(min, max) as i32;
    }
}
