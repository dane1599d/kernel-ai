//! The magic-number tables, as code.

/// Leading white space the standard skips: TAB, LF, FF, CR, SP.
fn skip_ws(h: &[u8]) -> &[u8] {
    let n = h
        .iter()
        .take_while(|&&b| matches!(b, b'\t' | b'\n' | 0x0c | b'\r' | b' '))
        .count();
    &h[n..]
}

/// A tag at the start (after white space): the name in either case, then a
/// space or `>`.
fn tag(h: &[u8], name: &[u8]) -> bool {
    let h = skip_ws(h);
    h.len() > name.len()
        && h[..name.len()].eq_ignore_ascii_case(name)
        && matches!(h[name.len()], b' ' | b'>')
}

/// The patterns that can run script when a browser takes them for what they
/// look like: HTML, XML, PDF and PostScript.
pub fn scriptable(h: &[u8]) -> Option<&'static str> {
    const HTML: [&[u8]; 17] = [
        b"<!DOCTYPE HTML",
        b"<HTML",
        b"<HEAD",
        b"<SCRIPT",
        b"<IFRAME",
        b"<H1",
        b"<DIV",
        b"<FONT",
        b"<TABLE",
        b"<A",
        b"<STYLE",
        b"<TITLE",
        b"<B",
        b"<BODY",
        b"<BR",
        b"<P",
        b"<!--",
    ];
    if HTML.iter().any(|t| tag(h, t)) {
        return Some("text/html");
    }
    if skip_ws(h).starts_with(b"<?xml") {
        return Some("text/xml");
    }
    if h.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if h.starts_with(b"%!PS-Adobe-") {
        return Some("application/postscript");
    }
    None
}

/// A UTF-16 or UTF-8 byte order mark, with at least a byte after it (a file
/// of four bytes or more).
pub fn bom(h: &[u8]) -> Option<&'static str> {
    if h.len() < 4 {
        return None;
    }
    if h.starts_with(&[0xfe, 0xff])
        || h.starts_with(&[0xff, 0xfe])
        || h.starts_with(&[0xef, 0xbb, 0xbf])
    {
        Some("text/plain")
    } else {
        None
    }
}

pub fn image(h: &[u8]) -> Option<&'static str> {
    if h.starts_with(&[0, 0, 1, 0]) || h.starts_with(&[0, 0, 2, 0]) {
        return Some("image/x-icon");
    }
    if h.starts_with(b"BM") {
        return Some("image/bmp");
    }
    if h.starts_with(b"GIF87a") || h.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if h.len() >= 14 && &h[..4] == b"RIFF" && &h[8..14] == b"WEBPVP" {
        return Some("image/webp");
    }
    if h.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        return Some("image/png");
    }
    if h.starts_with(&[0xff, 0xd8, 0xff]) {
        return Some("image/jpeg");
    }
    None
}

/// The standard's MP4 test: a `ftyp` box whose brands include one that begins
/// `mp4`.
fn is_mp4(h: &[u8]) -> bool {
    if h.len() < 12 {
        return false;
    }
    let size = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as usize;
    if h.len() < size || !size.is_multiple_of(4) || &h[4..8] != b"ftyp" {
        return false;
    }
    if &h[8..11] == b"mp4" {
        return true;
    }
    let mut at = 16;
    while at < size {
        if h.get(at..at + 3) == Some(b"mp4") {
            return true;
        }
        at += 4;
    }
    false
}

/// An EBML variable-length integer at `at`: the value (the length marker
/// kept when `keep`) and its length.
fn vint(h: &[u8], at: usize, keep: bool) -> Option<(u64, usize)> {
    let first = *h.get(at)?;
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return None;
    }
    let mut v = if keep {
        first as u64
    } else {
        (first as u64) & ((1u64 << (8 - len)) - 1)
    };
    for i in 1..len {
        v = (v << 8) | *h.get(at + i)? as u64;
    }
    Some((v, len))
}

/// A WebM file: the EBML magic and a `DocType` of `webm` in the header.
fn is_webm(h: &[u8]) -> bool {
    if !h.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        return false;
    }
    let Some((size, n)) = vint(h, 4, false) else {
        return false;
    };
    let end = (4 + n).saturating_add(size as usize).min(h.len());
    let mut at = 4 + n;
    while at < end {
        let Some((id, il)) = vint(h, at, true) else {
            return false;
        };
        let Some((len, sl)) = vint(h, at + il, false) else {
            return false;
        };
        let body = at + il + sl;
        if id == 0x4282 {
            return h.get(body..body.saturating_add(len as usize)) == Some(b"webm");
        }
        at = body.saturating_add(len as usize);
    }
    false
}

/// One MPEG audio layer III frame header at `at`: its length.
fn mp3_frame(h: &[u8], at: usize) -> Option<usize> {
    let hd = h.get(at..at.checked_add(4)?)?;
    if hd[0] != 0xff || hd[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (hd[1] >> 3) & 3;
    if version == 1 || (hd[1] >> 1) & 3 != 1 {
        return None;
    }
    const V1: [u32; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let br = hd[2] >> 4;
    let sr = (hd[2] >> 2) & 3;
    if br == 0 || br == 15 || sr == 3 {
        return None;
    }
    let (rate, kbps, k) = match version {
        3 => ([44100u32, 48000, 32000][sr as usize], V1[br as usize], 144),
        2 => ([22050u32, 24000, 16000][sr as usize], V2[br as usize], 72),
        _ => ([11025u32, 12000, 8000][sr as usize], V2[br as usize], 72),
    };
    Some((k * kbps * 1000 / rate + ((hd[2] as u32 >> 1) & 1)) as usize)
}

/// A frame at the start and, when the bytes reach it, another after it.
fn is_mp3(h: &[u8]) -> bool {
    match mp3_frame(h, 0) {
        Some(n) => h.len() < n + 4 || mp3_frame(h, n).is_some(),
        None => false,
    }
}

pub fn audio_video(h: &[u8]) -> Option<&'static str> {
    if h.len() >= 12 && &h[..4] == b"FORM" && &h[8..12] == b"AIFF" {
        return Some("audio/aiff");
    }
    if h.starts_with(b"ID3") {
        return Some("audio/mpeg");
    }
    if h.starts_with(b"OggS\0") {
        return Some("application/ogg");
    }
    if h.starts_with(&[b'M', b'T', b'h', b'd', 0, 0, 0, 6]) {
        return Some("audio/midi");
    }
    if h.len() >= 12 && &h[..4] == b"RIFF" {
        if &h[8..12] == b"AVI " {
            return Some("video/avi");
        }
        if &h[8..12] == b"WAVE" {
            return Some("audio/wave");
        }
    }
    if h.starts_with(b"fLaC") {
        return Some("audio/flac");
    }
    if is_mp4(h) {
        return Some("video/mp4");
    }
    if is_webm(h) {
        return Some("video/webm");
    }
    if is_mp3(h) {
        return Some("audio/mpeg");
    }
    None
}

pub fn archive(h: &[u8]) -> Option<&'static str> {
    if h.starts_with(&[0x1f, 0x8b, 0x08]) {
        return Some("application/x-gzip");
    }
    if h.starts_with(b"PK\x03\x04") {
        return Some("application/zip");
    }
    if h.starts_with(b"Rar!\x1a\x07\x00") {
        return Some("application/x-rar-compressed");
    }
    None
}

pub fn font(h: &[u8]) -> Option<&'static str> {
    // Embedded OpenType: a `LP` at 34 and one of three version words at 8.
    if h.len() >= 36 && &h[34..36] == b"LP" {
        let v = &h[8..11];
        if v == [0, 0, 1] || v == [1, 0, 2] || v == [2, 0, 2] {
            return Some("application/vnd.ms-fontobject");
        }
    }
    if h.starts_with(&[0, 1, 0, 0]) {
        return Some("font/ttf");
    }
    if h.starts_with(b"OTTO") {
        return Some("font/otf");
    }
    if h.starts_with(b"ttcf") {
        return Some("font/collection");
    }
    if h.starts_with(b"wOFF") {
        return Some("font/woff");
    }
    if h.starts_with(b"wOF2") {
        return Some("font/woff2");
    }
    None
}

/// A byte that text does not have.
pub fn has_binary(h: &[u8]) -> bool {
    h.iter()
        .any(|&b| matches!(b, 0x00..=0x08 | 0x0b | 0x0e..=0x1a | 0x1c..=0x1f))
}

/// Text unless a byte that text does not have is there.
pub fn text_or_binary(h: &[u8]) -> &'static str {
    if bom(h).is_some() {
        return "text/plain";
    }
    if has_binary(h) {
        "application/octet-stream"
    } else {
        "text/plain"
    }
}
