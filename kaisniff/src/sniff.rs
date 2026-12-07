//! The algorithm.

use crate::mime::Mime;
use crate::{Error, Limits, patterns};

/// What the content is taken to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The supplied type, as it was.
    Supplied(Mime),
    /// A type from the bytes.
    Sniffed(&'static str),
}

impl Verdict {
    /// `type/subtype`.
    pub fn essence(&self) -> alloc::string::String {
        match self {
            Verdict::Supplied(m) => m.essence(),
            Verdict::Sniffed(s) => alloc::string::String::from(*s),
        }
    }
}

/// An `X-Content-Type-Options` value: `nosniff` as its first item, in any
/// case, white space around it ignored.
pub fn parse_nosniff(value: &[u8]) -> bool {
    let first = value.split(|&b| b == b',').next().unwrap_or(&[]);
    let t: &[u8] = {
        let mut t = first;
        while let [f, r @ ..] = t {
            if matches!(f, b'\t' | b'\n' | b'\r' | b' ') {
                t = r
            } else {
                break;
            }
        }
        while let [r @ .., l] = t {
            if matches!(l, b'\t' | b'\n' | b'\r' | b' ') {
                t = r
            } else {
                break;
            }
        }
        t
    };
    t.eq_ignore_ascii_case(b"nosniff")
}

/// The four `Content-Type`s an old Apache sends for files it does not know.
fn apache_bug(raw: &[u8]) -> bool {
    [
        &b"text/plain"[..],
        b"text/plain; charset=ISO-8859-1",
        b"text/plain; charset=iso-8859-1",
        b"text/plain; charset=UTF-8",
    ]
    .contains(&raw)
}

fn is_unknown(m: &Mime) -> bool {
    m.essence_is("unknown/unknown") || m.essence_is("application/unknown") || m.essence_is("*/*")
}

/// An unknown type, from the bytes. `scriptable` is off under `nosniff`.
fn unknown(h: &[u8], scriptable: bool) -> &'static str {
    if scriptable && let Some(t) = patterns::scriptable(h) {
        return t;
    }
    patterns::bom(h)
        .or_else(|| patterns::image(h))
        .or_else(|| patterns::audio_video(h))
        .or_else(|| patterns::archive(h))
        // A font begins with bytes that text may too (`wOFF`), so it takes a
        // byte that text does not have.
        .or_else(|| patterns::font(h).filter(|_| patterns::has_binary(h)))
        .unwrap_or_else(|| patterns::text_or_binary(h))
}

/// A font from its bytes, whatever the type said.
pub fn sniff_font(content: &[u8], l: &Limits) -> Option<&'static str> {
    patterns::font(&content[..content.len().min(l.max_header)])
}

/// The type of a resource. `content_type` is the value of the last
/// `Content-Type` header, as it came (the caller does not split a comma
/// list), and `content` is its first bytes (the standard's
/// patterns read `Limits::max_header` of them; the zip refinement reads up
/// to `Limits::max_zip`), and `nosniff` whether `X-Content-Type-Options` said so.
/// A `Content-Type` that does not parse is taken as unknown.
pub fn sniff(content: &[u8], content_type: Option<&[u8]>, nosniff: bool, l: &Limits) -> Verdict {
    let h = &content[..content.len().min(l.max_header)];
    let verdict = classify(h, content_type, nosniff, l);
    match verdict {
        Verdict::Sniffed("application/zip") => {
            let z = &content[..content.len().min(l.max_zip)];
            Verdict::Sniffed(crate::zipsniff::refine_zip(z, l).unwrap_or("application/zip"))
        }
        v => v,
    }
}

fn classify(h: &[u8], content_type: Option<&[u8]>, nosniff: bool, l: &Limits) -> Verdict {
    let m = match content_type.map(|c| Mime::parse(c, l)) {
        Some(Ok(m)) if !is_unknown(&m) => m,
        // A type too long to read at all may have been text/plain or an image
        // under padding: not one to find script in.
        Some(Err(Error::TooLong)) => return Verdict::Sniffed(unknown(h, false)),
        // None, unknown, or a type that does not parse: the standard's
        // unknown.
        _ => return Verdict::Sniffed(unknown(h, !nosniff)),
    };
    if nosniff {
        return Verdict::Supplied(m);
    }
    if content_type.is_some_and(apache_bug) {
        return Verdict::Sniffed(patterns::text_or_binary(h));
    }
    if m.is_xml() || m.is_html() {
        return Verdict::Supplied(m);
    }
    // Only an image may become another image, and only a sound or a video
    // another of those.
    if m.is_image()
        && !m.essence_is("image/svg+xml")
        && let Some(t) = patterns::image(h)
    {
        return Verdict::Sniffed(t);
    }
    if m.is_audio_or_video()
        && let Some(t) = patterns::audio_video(h)
    {
        return Verdict::Sniffed(t);
    }
    Verdict::Supplied(m)
}
