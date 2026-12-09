//! Text from a bookmark file or a page: character references decoded, titles
//! cut to plain text, URLs cleaned and sorted by scheme. Every buffer here is
//! bounded as it fills, so a huge input never becomes a huge string.

use alloc::string::String;

/// Calls `out` with every character of `bytes`, with character references
/// (`&amp;`, `&#38;`, `&#x26;`) decoded and bytes that aren't UTF-8 as
/// U+FFFD. Named references need their `;`; numeric ones may omit it. One that
/// isn't recognised is kept as written.
pub(crate) fn decode(bytes: &[u8], out: &mut impl FnMut(char)) {
    for chunk in bytes.utf8_chunks() {
        let mut s = chunk.valid();
        while let Some(at) = s.find('&') {
            s[..at].chars().for_each(&mut *out);
            let rest = &s[at + 1..];
            match reference(rest) {
                Some((c, used)) => {
                    out(c);
                    s = &rest[used..];
                }
                None => {
                    out('&');
                    s = rest;
                }
            }
        }
        s.chars().for_each(&mut *out);
        if !chunk.invalid().is_empty() {
            out(char::REPLACEMENT_CHARACTER);
        }
    }
}

/// The reference at the start of `s` (just after its `&`), and the bytes it
/// took.
///
/// Numeric references are read as HTML reads them: leading zeros skipped,
/// the C1 range mapped through windows-1252, `&#0;`, surrogates and values
/// past U+10FFFF as U+FFFD. Named references are the few a bookmark file
/// uses, each with its `;`; any other name is kept as written.
fn reference(s: &str) -> Option<(char, usize)> {
    if let Some(num) = s.strip_prefix('#') {
        let (digits, radix, skip) = match num.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16, 2),
            None => (num, 10, 1),
        };
        let zeros = digits.bytes().take_while(|b| *b == b'0').count();
        let rest = &digits[zeros..];
        let len = rest
            .bytes()
            .take_while(|b| (*b as char).is_digit(radix))
            .count();
        if zeros + len == 0 {
            return None;
        }
        // Past eight significant digits the value is out of range however it
        // goes on, so the digits are counted, not added up.
        let value = match len {
            0 => 0,
            1..=8 => u32::from_str_radix(&rest[..len], radix).ok()?,
            _ => u32::MAX,
        };
        let semi = usize::from(rest[len..].starts_with(';'));
        return Some((numeric(value), skip + zeros + len + semi));
    }
    NAMED
        .iter()
        .find(|(name, _)| s.starts_with(name))
        .map(|(name, c)| (*c, name.len()))
}

/// The named references read: the legacy ones in both cases, and those a
/// bookmark title is likely to hold.
const NAMED: [(&str, char); 26] = [
    ("amp;", '&'),
    ("AMP;", '&'),
    ("lt;", '<'),
    ("LT;", '<'),
    ("gt;", '>'),
    ("GT;", '>'),
    ("quot;", '"'),
    ("QUOT;", '"'),
    ("apos;", '\''),
    ("nbsp;", '\u{A0}'),
    ("copy;", '\u{A9}'),
    ("COPY;", '\u{A9}'),
    ("reg;", '\u{AE}'),
    ("REG;", '\u{AE}'),
    ("trade;", '\u{2122}'),
    ("hellip;", '\u{2026}'),
    ("mdash;", '\u{2014}'),
    ("ndash;", '\u{2013}'),
    ("lsquo;", '\u{2018}'),
    ("rsquo;", '\u{2019}'),
    ("ldquo;", '\u{201C}'),
    ("rdquo;", '\u{201D}'),
    ("laquo;", '\u{AB}'),
    ("raquo;", '\u{BB}'),
    ("middot;", '\u{B7}'),
    ("euro;", '\u{20AC}'),
];

/// A numeric reference's character, as HTML maps it.
fn numeric(value: u32) -> char {
    // HTML's table for 0x80..0x9F: what windows-1252 puts there. The five
    // it leaves undefined stay as the C1 controls.
    const C1: [u16; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160,
        0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013,
        0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    match value {
        0 => char::REPLACEMENT_CHARACTER,
        0x80..=0x9F => char::from_u32(u32::from(C1[(value - 0x80) as usize]))
            .unwrap_or(char::REPLACEMENT_CHARACTER),
        v => char::from_u32(v).unwrap_or(char::REPLACEMENT_CHARACTER),
    }
}

/// Characters a title drops: controls, and every character textsafe says
/// draws nothing or reorders the text around it (zero-width characters,
/// bidi controls and marks, the tag characters, U+FEFF, the soft hyphen ...).
fn hidden(c: char) -> bool {
    c.is_control() || textsafe::draws_nothing(c)
}

/// A title as it is built: plain text, with runs of white space (and line
/// breaks) as one space, trimmed, and at most `max` characters.
pub(crate) struct Title {
    text: String,
    chars: usize,
    max: usize,
    space: bool,
}

impl Title {
    pub(crate) fn new(max: usize) -> Self {
        Title {
            text: String::new(),
            chars: 0,
            max,
            space: false,
        }
    }

    pub(crate) fn push(&mut self, c: char) {
        if c.is_whitespace() {
            self.space = !self.text.is_empty();
            return;
        }
        if hidden(c) || self.chars >= self.max {
            return;
        }
        if self.space {
            if self.chars + 2 > self.max {
                // No room for a space and a character: the title ends here.
                self.chars = self.max;
                return;
            }
            self.text.push(' ');
            self.chars += 1;
        }
        self.space = false;
        self.text.push(c);
        self.chars += 1;
    }

    pub(crate) fn finish(self) -> String {
        self.text
    }
}

/// `raw` as a title, cleaned as [`Title`] does.
pub fn clean_title(raw: &str, max: usize) -> String {
    let mut t = Title::new(max);
    raw.chars().for_each(|c| t.push(c));
    t.finish()
}

/// Why a URL was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// `javascript:`, which would run in whatever page opened it.
    Javascript,
    /// `data:`.
    Data,
    /// `file:`.
    File,
    /// Another scheme (`ftp:`, `chrome:`, `place:`, `about:` ...).
    Scheme,
    /// No scheme, an empty URL, a control character, or longer than the cap.
    Invalid,
}

/// A URL as it is built: tabs and line breaks dropped, as a URL parser drops
/// them, and at most `max` bytes.
pub(crate) struct Url {
    text: String,
    max: usize,
    long: bool,
}

impl Url {
    pub(crate) fn new(max: usize) -> Self {
        Url {
            text: String::new(),
            max,
            long: false,
        }
    }

    pub(crate) fn push(&mut self, c: char) {
        if matches!(c, '\t' | '\n' | '\r') || self.long {
            return;
        }
        if self.text.len() + c.len_utf8() > self.max {
            self.long = true;
            self.text = String::new();
            return;
        }
        self.text.push(c);
    }

    /// The URL, if it is http or https: leading and trailing spaces and C0
    /// controls trimmed, as a URL parser trims them.
    pub(crate) fn finish(self) -> Result<String, Refused> {
        if self.long {
            return Err(Refused::Invalid);
        }
        let trim = |c: char| c <= ' ';
        let s = self.text.trim_matches(trim);
        if s.chars().any(char::is_control) {
            return Err(Refused::Invalid);
        }
        let scheme = scheme(s).ok_or(Refused::Invalid)?;
        let refused = [
            ("http", None),
            ("https", None),
            ("javascript", Some(Refused::Javascript)),
            ("data", Some(Refused::Data)),
            ("file", Some(Refused::File)),
        ]
        .iter()
        .find(|(name, _)| scheme.eq_ignore_ascii_case(name))
        .map_or(Some(Refused::Scheme), |(_, r)| *r);
        if let Some(r) = refused {
            return Err(r);
        }
        if s.len() == scheme.len() + 1 {
            return Err(Refused::Invalid);
        }
        let mut s = String::from(s);
        s[..scheme.len()].make_ascii_lowercase();
        Ok(s)
    }
}

/// The scheme of `s`: ASCII letters, then letters, digits, `+`, `-` or `.`,
/// up to the first `:`.
fn scheme(s: &str) -> Option<&str> {
    let (scheme, _) = s.split_once(':')?;
    let mut bytes = scheme.bytes();
    let first = bytes.next()?;
    let ok = first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    ok.then_some(scheme)
}

/// `raw` as a kept URL, cleaned as [`Url`] does.
pub fn clean_url(raw: &str, max: usize) -> Result<String, Refused> {
    let mut u = Url::new(max);
    raw.chars().for_each(|c| u.push(c));
    u.finish()
}

/// The host of an http or https URL, lowercased, without user info, port or a
/// trailing dot. Rough on purpose: URLs here are opaque, and this only picks
/// history entries for "delete this site".
pub(crate) fn host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let end = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let hostport = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let host = match hostport.strip_prefix('[') {
        Some(v6) => &hostport[..v6.find(']').map_or(hostport.len(), |i| i + 2)],
        None => hostport.split(':').next().unwrap_or(""),
    };
    let mut host = String::from(host.trim_end_matches('.'));
    host.make_ascii_lowercase();
    Some(host)
}

/// Whether `url` (already cleaned, with its scheme lowercased) is an http
/// or https URL as a URL parser serializes it: `//` and a host, ASCII only,
/// no `\`, space or control anywhere, and in the host no `%` and no
/// capital letter. Spellings a parser would map to another host
/// (`https:/x`, `https:\\x`, `https:///x`, `%65`, U+3002, `İ`) are not.
pub(crate) fn serialized(url: &str) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    if !url.is_ascii() || url.bytes().any(|b| b <= b' ' || b == b'\\' || b == 0x7F) {
        return false;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    !host.is_empty()
        && !host.starts_with(':')
        && !host.contains('%')
        && !host.bytes().any(|b| b.is_ascii_uppercase())
}

/// Whether `host` is `site` or under it.
pub(crate) fn on_site(host: &str, site: &str) -> bool {
    match host.strip_suffix(site) {
        Some("") => true,
        Some(head) => head.ends_with('.'),
        None => false,
    }
}
