//! RFC 5646 tags: the parser and the canonical form.

use crate::{Error, MAX_SUBTAG_LEN, MAX_SUBTAGS, MAX_TAG_LEN};
use alloc::string::String;
use alloc::vec::Vec;

/// What kind of tag it is (RFC 5646 §2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A language tag by the grammar: language first, then the rest.
    Langtag,
    /// One of the grandfathered tags, irregular or regular, kept as written
    /// in the RFC (`i-klingon`, `zh-min-nan`, `en-GB-oed`).
    Grandfathered,
    /// `x-` and private use only.
    PrivateUse,
}

/// One extension: its singleton (`u`, `t`, ...) and its subtags.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Extension {
    pub singleton: char,
    pub subtags: Vec<String>,
}

/// A parsed tag in canonical case. Two tags that differ only in case are equal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LanguageTag {
    text: String,
    kind: Kind,
    language: String,
    extlangs: Vec<String>,
    script: Option<String>,
    region: Option<String>,
    variants: Vec<String>,
    extensions: Vec<Extension>,
    private_use: Vec<String>,
}

/// The grandfathered tags of RFC 5646 §2.2.8, in the case the RFC gives them:
/// the irregular ones, then the regular ones.
const GRANDFATHERED: [&str; 26] = [
    "en-GB-oed",
    "i-ami",
    "i-bnn",
    "i-default",
    "i-enochian",
    "i-hak",
    "i-klingon",
    "i-lux",
    "i-mingo",
    "i-navajo",
    "i-pwn",
    "i-tao",
    "i-tay",
    "i-tsu",
    "sgn-BE-FR",
    "sgn-BE-NL",
    "sgn-CH-DE",
    "art-lojban",
    "cel-gaulish",
    "no-bok",
    "no-nyn",
    "zh-guoyu",
    "zh-hakka",
    "zh-min",
    "zh-min-nan",
    "zh-xiang",
];

/// Checks the bytes of a tag or range, before any allocation: not empty, not
/// too long, ASCII letters, digits and `-` only.
pub(crate) fn check_bytes(input: &str) -> Result<(), Error> {
    if input.is_empty() {
        return Err(Error::Empty);
    }
    if input.len() > MAX_TAG_LEN {
        return Err(Error::TooLong);
    }
    for b in input.bytes() {
        if b >= 0x80 {
            return Err(Error::NonAscii);
        }
        if !(b.is_ascii_alphanumeric() || b == b'-') {
            return Err(Error::BadCharacter);
        }
    }
    Ok(())
}

/// Splits on `-`, refusing empty and over-long subtags and too many of them.
pub(crate) fn split(input: &str) -> Result<Vec<&str>, Error> {
    if input.bytes().filter(|&b| b == b'-').count() >= MAX_SUBTAGS {
        return Err(Error::TooManySubtags);
    }
    let parts: Vec<&str> = input.split('-').collect();
    for p in &parts {
        if p.is_empty() {
            return Err(Error::EmptySubtag);
        }
        if p.len() > MAX_SUBTAG_LEN {
            return Err(Error::SubtagTooLong);
        }
    }
    Ok(parts)
}

fn alpha(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphabetic())
}

fn digits(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

fn lower(s: &str) -> String {
    s.to_ascii_lowercase()
}

fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        out.push(if i == 0 {
            c.to_ascii_uppercase()
        } else {
            c.to_ascii_lowercase()
        });
    }
    out
}

fn is_variant(s: &str) -> bool {
    let n = s.len();
    (5..=8).contains(&n) || (n == 4 && s.as_bytes()[0].is_ascii_digit())
}

impl LanguageTag {
    /// Parses a tag. Case is free; the result is in canonical case.
    pub fn parse(input: &str) -> Result<LanguageTag, Error> {
        check_bytes(input)?;
        let parts = split(input)?;
        if let Some(g) = GRANDFATHERED.iter().find(|g| g.eq_ignore_ascii_case(input)) {
            return Ok(LanguageTag::bare(g, Kind::Grandfathered));
        }
        let mut tag = LanguageTag::bare("", Kind::Langtag);
        let n = parts.len();
        let first = parts[0];
        if first.eq_ignore_ascii_case("x") {
            if n < 2 {
                return Err(Error::EmptyPrivateUse);
            }
            tag.kind = Kind::PrivateUse;
            tag.private_use = parts[1..].iter().map(|p| lower(p)).collect();
            tag.finish();
            return Ok(tag);
        }
        if first.len() < 2 || !alpha(first) {
            return Err(Error::InvalidLanguage);
        }
        tag.language = lower(first);
        let mut i = 1;
        if first.len() <= 3 {
            while i < n && parts[i].len() == 3 && alpha(parts[i]) {
                if tag.extlangs.len() == 3 {
                    return Err(Error::TooManyExtlangs);
                }
                tag.extlangs.push(lower(parts[i]));
                i += 1;
            }
        }
        if i < n && parts[i].len() == 4 && alpha(parts[i]) {
            tag.script = Some(title(parts[i]));
            i += 1;
        }
        if i < n
            && ((parts[i].len() == 2 && alpha(parts[i]))
                || (parts[i].len() == 3 && digits(parts[i])))
        {
            tag.region = Some(parts[i].to_ascii_uppercase());
            i += 1;
        }
        while i < n && is_variant(parts[i]) {
            let v = lower(parts[i]);
            if tag.variants.contains(&v) {
                return Err(Error::DuplicateVariant);
            }
            tag.variants.push(v);
            i += 1;
        }
        while i < n && parts[i].len() == 1 && !parts[i].eq_ignore_ascii_case("x") {
            let singleton = parts[i].as_bytes()[0].to_ascii_lowercase() as char;
            if tag.extensions.iter().any(|e| e.singleton == singleton) {
                return Err(Error::DuplicateExtension);
            }
            i += 1;
            let mut subtags = Vec::new();
            while i < n && parts[i].len() >= 2 {
                subtags.push(lower(parts[i]));
                i += 1;
            }
            if subtags.is_empty() {
                return Err(Error::EmptyExtension);
            }
            tag.extensions.push(Extension { singleton, subtags });
        }
        if i < n && parts[i].eq_ignore_ascii_case("x") {
            if i + 1 >= n {
                return Err(Error::EmptyPrivateUse);
            }
            tag.private_use = parts[i + 1..].iter().map(|p| lower(p)).collect();
            i = n;
        }
        if i < n {
            return Err(Error::UnexpectedSubtag);
        }
        tag.finish();
        Ok(tag)
    }

    fn bare(text: &str, kind: Kind) -> LanguageTag {
        LanguageTag {
            text: String::from(text),
            kind,
            language: String::new(),
            extlangs: Vec::new(),
            script: None,
            region: None,
            variants: Vec::new(),
            extensions: Vec::new(),
            private_use: Vec::new(),
        }
    }

    /// Writes the canonical text from the parts.
    fn finish(&mut self) {
        let mut t = String::new();
        let mut put = |s: &str| {
            if !t.is_empty() {
                t.push('-');
            }
            t.push_str(s);
        };
        if self.kind == Kind::PrivateUse {
            put("x");
        } else {
            put(&self.language);
        }
        for e in &self.extlangs {
            put(e);
        }
        if let Some(s) = &self.script {
            put(s);
        }
        if let Some(r) = &self.region {
            put(r);
        }
        for v in &self.variants {
            put(v);
        }
        for e in &self.extensions {
            let mut one = [0u8; 4];
            put(e.singleton.encode_utf8(&mut one));
            for s in &e.subtags {
                put(s);
            }
        }
        if self.kind != Kind::PrivateUse && !self.private_use.is_empty() {
            put("x");
        }
        for p in &self.private_use {
            put(p);
        }
        self.text = t;
    }

    /// The canonical text.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The primary language subtag, lower case; none for a grandfathered tag
    /// (its parts are not split) and for a private-use-only tag.
    pub fn language(&self) -> Option<&str> {
        (self.kind == Kind::Langtag).then_some(self.language.as_str())
    }

    pub fn extlangs(&self) -> &[String] {
        &self.extlangs
    }

    pub fn script(&self) -> Option<&str> {
        self.script.as_deref()
    }

    pub fn region(&self) -> Option<&str> {
        self.region.as_deref()
    }

    pub fn variants(&self) -> &[String] {
        &self.variants
    }

    pub fn extensions(&self) -> &[Extension] {
        &self.extensions
    }

    /// The subtags after `x`, lower case.
    pub fn private_use(&self) -> &[String] {
        &self.private_use
    }

    /// The subtags of the canonical text, in order.
    pub fn subtags(&self) -> impl Iterator<Item = &str> {
        self.text.split('-')
    }
}

impl core::fmt::Display for LanguageTag {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.text)
    }
}

impl core::str::FromStr for LanguageTag {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self, Error> {
        LanguageTag::parse(s)
    }
}
