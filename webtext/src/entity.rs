//! Character references: numeric ones (`&#233;`, `&#xE9;`) as the WHATWG
//! tokenizer reads them, and named ones from a table of the common names:
//! every name that stands for one ASCII character (`&sol;`, `&colon;`,
//! `&NewLine;`), the 106 names HTML reads without their `;` (the Latin-1
//! set, upper-case `&AMP;` and the rest), the characters that draw nothing
//! (`&ZeroWidthSpace;`, `&NoBreak;`, `&it;`), and common punctuation.
//!
//! The table is not the standard's whole list. A name outside it reads as
//! [`Decoded::Unknown`]: literal in text, where a browser would show a
//! character instead and nothing is decided by it, but in an attribute
//! value it makes the value unreadable ([`crate::tokenize`] marks it cut),
//! so an `href` or a `style` that leans on a name a browser decodes and this
//! does not is refused or taken as hiding, never read wrong.
//!
//! A reference decodes to one character, which the reader then filters like
//! any other: `&zwj;` and `&#8203;` are dropped as characters that draw
//! nothing, `&#1;` as a control.

/// The named references read, sorted by name as bytes. Case matters
/// (`&Eacute;` and `&eacute;` differ), as in HTML.
#[rustfmt::skip]
const NAMED: &[(&str, char)] = &[
    ("AElig", '\u{C6}'), ("AMP", '&'), ("Aacute", '\u{C1}'), ("Acirc", '\u{C2}'),
    ("Agrave", '\u{C0}'), ("ApplyFunction", '\u{2061}'), ("Aring", '\u{C5}'), ("Atilde", '\u{C3}'),
    ("Auml", '\u{C4}'), ("COPY", '\u{A9}'), ("Ccedil", '\u{C7}'), ("Dagger", '\u{2021}'),
    ("DiacriticalGrave", '`'), ("ETH", '\u{D0}'), ("Eacute", '\u{C9}'), ("Ecirc", '\u{CA}'),
    ("Egrave", '\u{C8}'), ("Euml", '\u{CB}'), ("GT", '>'), ("Hat", '^'), ("Iacute", '\u{CD}'),
    ("Icirc", '\u{CE}'), ("Igrave", '\u{CC}'), ("InvisibleComma", '\u{2063}'),
    ("InvisibleTimes", '\u{2062}'), ("Iuml", '\u{CF}'), ("LT", '<'), ("MediumSpace", '\u{205F}'),
    ("NegativeMediumSpace", '\u{200B}'), ("NegativeThickSpace", '\u{200B}'),
    ("NegativeThinSpace", '\u{200B}'), ("NegativeVeryThinSpace", '\u{200B}'), ("NewLine", '\u{A}'),
    ("NoBreak", '\u{2060}'), ("NonBreakingSpace", '\u{A0}'), ("Ntilde", '\u{D1}'),
    ("Oacute", '\u{D3}'), ("Ocirc", '\u{D4}'), ("Ograve", '\u{D2}'), ("Oslash", '\u{D8}'),
    ("Otilde", '\u{D5}'), ("Ouml", '\u{D6}'), ("Prime", '\u{2033}'), ("QUOT", '"'),
    ("REG", '\u{AE}'), ("THORN", '\u{DE}'), ("Tab", '\u{9}'), ("ThinSpace", '\u{2009}'),
    ("Uacute", '\u{DA}'), ("Ucirc", '\u{DB}'), ("Ugrave", '\u{D9}'), ("UnderBar", '_'),
    ("Uuml", '\u{DC}'), ("VerticalLine", '|'), ("VeryThinSpace", '\u{200A}'), ("Yacute", '\u{DD}'),
    ("ZeroWidthSpace", '\u{200B}'), ("aacute", '\u{E1}'), ("acirc", '\u{E2}'), ("acute", '\u{B4}'),
    ("aelig", '\u{E6}'), ("af", '\u{2061}'), ("agrave", '\u{E0}'), ("amp", '&'), ("apos", '\''),
    ("aring", '\u{E5}'), ("ast", '*'), ("atilde", '\u{E3}'), ("auml", '\u{E4}'),
    ("bdquo", '\u{201E}'), ("brvbar", '\u{A6}'), ("bsol", '\\'), ("bull", '\u{2022}'),
    ("ccedil", '\u{E7}'), ("cedil", '\u{B8}'), ("cent", '\u{A2}'), ("colon", ':'), ("comma", ','),
    ("commat", '@'), ("copy", '\u{A9}'), ("curren", '\u{A4}'), ("dagger", '\u{2020}'),
    ("darr", '\u{2193}'), ("deg", '\u{B0}'), ("divide", '\u{F7}'), ("dollar", '$'),
    ("eacute", '\u{E9}'), ("ecirc", '\u{EA}'), ("egrave", '\u{E8}'), ("emsp", '\u{2003}'),
    ("emsp13", '\u{2004}'), ("emsp14", '\u{2005}'), ("ensp", '\u{2002}'), ("equals", '='),
    ("eth", '\u{F0}'), ("euml", '\u{EB}'), ("euro", '\u{20AC}'), ("excl", '!'),
    ("frac12", '\u{BD}'), ("frac14", '\u{BC}'), ("frac34", '\u{BE}'), ("grave", '`'), ("gt", '>'),
    ("hairsp", '\u{200A}'), ("harr", '\u{2194}'), ("hellip", '\u{2026}'), ("iacute", '\u{ED}'),
    ("ic", '\u{2063}'), ("icirc", '\u{EE}'), ("iexcl", '\u{A1}'), ("igrave", '\u{EC}'),
    ("iquest", '\u{BF}'), ("it", '\u{2062}'), ("iuml", '\u{EF}'), ("laquo", '\u{AB}'),
    ("larr", '\u{2190}'), ("lbrace", '{'), ("lbrack", '['), ("lcub", '{'), ("ldquo", '\u{201C}'),
    ("lowbar", '_'), ("lpar", '('), ("lrm", '\u{200E}'), ("lsaquo", '\u{2039}'), ("lsqb", '['),
    ("lsquo", '\u{2018}'), ("lt", '<'), ("macr", '\u{AF}'), ("mdash", '\u{2014}'),
    ("micro", '\u{B5}'), ("midast", '*'), ("middot", '\u{B7}'), ("minus", '\u{2212}'),
    ("nbsp", '\u{A0}'), ("ndash", '\u{2013}'), ("not", '\u{AC}'), ("ntilde", '\u{F1}'),
    ("num", '#'), ("numsp", '\u{2007}'), ("oacute", '\u{F3}'), ("ocirc", '\u{F4}'),
    ("ograve", '\u{F2}'), ("ordf", '\u{AA}'), ("ordm", '\u{BA}'), ("oslash", '\u{F8}'),
    ("otilde", '\u{F5}'), ("ouml", '\u{F6}'), ("para", '\u{B6}'), ("percnt", '%'), ("period", '.'),
    ("permil", '\u{2030}'), ("plus", '+'), ("plusmn", '\u{B1}'), ("pound", '\u{A3}'),
    ("prime", '\u{2032}'), ("puncsp", '\u{2008}'), ("quest", '?'), ("quot", '"'),
    ("raquo", '\u{BB}'), ("rarr", '\u{2192}'), ("rbrace", '}'), ("rbrack", ']'), ("rcub", '}'),
    ("rdquo", '\u{201D}'), ("reg", '\u{AE}'), ("rlm", '\u{200F}'), ("rpar", ')'),
    ("rsaquo", '\u{203A}'), ("rsqb", ']'), ("rsquo", '\u{2019}'), ("sbquo", '\u{201A}'),
    ("sect", '\u{A7}'), ("semi", ';'), ("shy", '\u{AD}'), ("sol", '/'), ("sup1", '\u{B9}'),
    ("sup2", '\u{B2}'), ("sup3", '\u{B3}'), ("szlig", '\u{DF}'), ("thinsp", '\u{2009}'),
    ("thorn", '\u{FE}'), ("times", '\u{D7}'), ("trade", '\u{2122}'), ("uacute", '\u{FA}'),
    ("uarr", '\u{2191}'), ("ucirc", '\u{FB}'), ("ugrave", '\u{F9}'), ("uml", '\u{A8}'),
    ("uuml", '\u{FC}'), ("verbar", '|'), ("vert", '|'), ("yacute", '\u{FD}'), ("yen", '\u{A5}'),
    ("yuml", '\u{FF}'), ("zwj", '\u{200D}'), ("zwnj", '\u{200C}'),
];

/// The names HTML reads without their `;` (`&amp` in `a &amp b`), sorted.
/// In an attribute value one is left literal when a letter, digit or `=`
/// follows, as in `?a=1&copy=2`.
#[rustfmt::skip]
const LEGACY: &[&str] = &[
    "AElig", "AMP", "Aacute", "Acirc", "Agrave", "Aring", "Atilde", "Auml", "COPY", "Ccedil",
    "ETH", "Eacute", "Ecirc", "Egrave", "Euml", "GT", "Iacute", "Icirc", "Igrave", "Iuml",
    "LT", "Ntilde", "Oacute", "Ocirc", "Ograve", "Oslash", "Otilde", "Ouml", "QUOT", "REG",
    "THORN", "Uacute", "Ucirc", "Ugrave", "Uuml", "Yacute", "aacute", "acirc", "acute",
    "aelig", "agrave", "amp", "aring", "atilde", "auml", "brvbar", "ccedil", "cedil", "cent",
    "copy", "curren", "deg", "divide", "eacute", "ecirc", "egrave", "eth", "euml", "frac12",
    "frac14", "frac34", "gt", "iacute", "icirc", "iexcl", "igrave", "iquest", "iuml", "laquo",
    "lt", "macr", "micro", "middot", "nbsp", "not", "ntilde", "oacute", "ocirc", "ograve",
    "ordf", "ordm", "oslash", "otilde", "ouml", "para", "plusmn", "pound", "quot", "raquo",
    "reg", "sect", "shy", "sup1", "sup2", "sup3", "szlig", "thorn", "times", "uacute", "ucirc",
    "ugrave", "uml", "uuml", "yacute", "yen", "yuml",
];

/// What a reference at `&` reads as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decoded {
    /// A character, and the bytes the reference took counting the `&`.
    Char(char, usize),
    /// `&name;` with a name not in the table: left literal.
    Unknown,
    /// Not a reference: the `&` is literal.
    Literal,
}

/// What the reference at `after` (the input just past a `&`) reads as;
/// `in_attr` is true inside an attribute value.
pub fn decode(after: &[u8], in_attr: bool) -> Decoded {
    match after.first() {
        Some(b'#') => {
            numeric(&after[1..]).map_or(Decoded::Literal, |(c, used)| Decoded::Char(c, 2 + used))
        }
        Some(b) if b.is_ascii_alphanumeric() => named(after, in_attr),
        _ => Decoded::Literal,
    }
}

/// `&#…;`: the digits after `#`, decimal or `x` and hex, with an optional
/// `;`. A value past U+10FFFF, a surrogate or zero reads as U+FFFD, and
/// 0x80..=0x9F as windows-1252 reads it, as the WHATWG tokenizer does.
fn numeric(after: &[u8]) -> Option<(char, usize)> {
    let (radix, start) = match after.first() {
        Some(b'x' | b'X') => (16, 1),
        _ => (10, 0),
    };
    let mut value: u32 = 0;
    let mut i = start;
    while let Some(digit) = after.get(i).and_then(|&b| (b as char).to_digit(radix)) {
        // Saturates past the last code point, however many digits follow.
        value = value
            .saturating_mul(radix)
            .saturating_add(digit)
            .min(0x11_0000);
        i += 1;
    }
    if i == start {
        return None;
    }
    if after.get(i) == Some(&b';') {
        i += 1;
    }
    let c = match value {
        0 | 0xD800..=0xDFFF | 0x11_0000.. => '\u{FFFD}',
        0x80..=0x9F => windows_1252(value),
        _ => char::from_u32(value).unwrap_or('\u{FFFD}'),
    };
    Some((c, i))
}

/// The windows-1252 character for a C1 code (0x80..=0x9F), or that control
/// itself for the five it leaves unassigned.
fn windows_1252(value: u32) -> char {
    let mapped = match value {
        0x80 => 0x20AC,
        0x82 => 0x201A,
        0x83 => 0x0192,
        0x84 => 0x201E,
        0x85 => 0x2026,
        0x86 => 0x2020,
        0x87 => 0x2021,
        0x88 => 0x02C6,
        0x89 => 0x2030,
        0x8A => 0x0160,
        0x8B => 0x2039,
        0x8C => 0x0152,
        0x8E => 0x017D,
        0x91 => 0x2018,
        0x92 => 0x2019,
        0x93 => 0x201C,
        0x94 => 0x201D,
        0x95 => 0x2022,
        0x96 => 0x2013,
        0x97 => 0x2014,
        0x98 => 0x02DC,
        0x99 => 0x2122,
        0x9A => 0x0161,
        0x9B => 0x203A,
        0x9C => 0x0153,
        0x9E => 0x017E,
        0x9F => 0x0178,
        other => other,
    };
    char::from_u32(mapped).unwrap_or('\u{FFFD}')
}

/// `&name;` from the table, or the longest of [`LEGACY`] that starts the
/// name, without its `;`; or a name the table does not hold.
fn named(after: &[u8], in_attr: bool) -> Decoded {
    let run = after
        .iter()
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    let name = &after[..run];
    let closed = after.get(run) == Some(&b';');
    if closed && let Ok(at) = NAMED.binary_search_by(|(n, _)| n.as_bytes().cmp(name)) {
        return Decoded::Char(NAMED[at].1, 1 + run + 1);
    }
    let legacy = LEGACY
        .iter()
        .filter(|l| name.starts_with(l.as_bytes()))
        .max_by_key(|l| l.len());
    let Some(legacy) = legacy else {
        return if closed {
            Decoded::Unknown
        } else {
            Decoded::Literal
        };
    };
    let next = after.get(legacy.len());
    if in_attr && next.is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'=') {
        return if closed {
            Decoded::Unknown
        } else {
            Decoded::Literal
        };
    }
    match NAMED.binary_search_by(|(n, _)| n.as_bytes().cmp(legacy.as_bytes())) {
        Ok(at) => Decoded::Char(NAMED[at].1, 1 + legacy.len()),
        Err(_) => Decoded::Literal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Decoded::{Char, Literal, Unknown};

    fn read(s: &str, in_attr: bool) -> Decoded {
        decode(s.as_bytes(), in_attr)
    }

    #[test]
    fn the_tables_are_sorted_for_binary_search_and_legacy_names_are_in_the_table() {
        assert!(
            NAMED
                .windows(2)
                .all(|w| w[0].0.as_bytes() < w[1].0.as_bytes())
        );
        assert!(LEGACY.windows(2).all(|w| w[0].as_bytes() < w[1].as_bytes()));
        assert_eq!(LEGACY.len(), 106);
        for name in LEGACY {
            assert!(NAMED.iter().any(|(n, _)| n == name), "{name}");
        }
    }

    #[test]
    fn numeric_references_read_as_the_whatwg_tokenizer_reads_them() {
        assert_eq!(read("#233;", false), Char('é', 6));
        assert_eq!(read("#xE9;", false), Char('é', 6));
        assert_eq!(read("#XE9", false), Char('é', 5));
        assert_eq!(read("#0;", false), Char('\u{FFFD}', 4));
        assert_eq!(read("#xD800;", false), Char('\u{FFFD}', 8));
        assert_eq!(read("#x110000;", false), Char('\u{FFFD}', 10));
        assert_eq!(read("#150;", false), Char('–', 6));
        assert_eq!(read("#129;", false), Char('\u{81}', 6));
        assert_eq!(read("#;", false), Literal);
        assert_eq!(read("#x;", false), Literal);
        // A flood of digits saturates and is read to its end.
        let long = alloc::format!("#{};", "9".repeat(10_000));
        assert_eq!(read(&long, false), Char('\u{FFFD}', 10_003));
    }

    #[test]
    fn named_references_need_their_semicolon_but_the_legacy_ones() {
        assert_eq!(read("amp;", false), Char('&', 5));
        assert_eq!(read("AMP;", false), Char('&', 5));
        assert_eq!(read("eacute;", false), Char('é', 8));
        assert_eq!(read("Eacute;", false), Char('É', 8));
        assert_eq!(read("eacute", false), Char('é', 7));
        assert_eq!(read("foo;", false), Unknown);
        assert_eq!(read("foo", false), Literal);
        assert_eq!(read("amp b", false), Char('&', 4));
        assert_eq!(read("ampfoo", false), Char('&', 4));
        assert_eq!(read("notit;", false), Char('¬', 4));
        assert_eq!(read("copy=2", true), Literal);
        assert_eq!(read("copyx", true), Literal);
        assert_eq!(read("copy x", true), Char('©', 5));
        assert_eq!(read(" x", false), Literal);
    }

    /// The names a host or a scheme can be spelled with decode, so an
    /// `href` reads as a browser reads it.
    #[test]
    fn ascii_and_invisible_names_decode() {
        for (name, c) in [
            ("sol;", '/'),
            ("bsol;", '\\'),
            ("quest;", '?'),
            ("num;", '#'),
            ("colon;", ':'),
            ("commat;", '@'),
            ("period;", '.'),
            ("NewLine;", '\n'),
            ("Tab;", '\t'),
            ("ZeroWidthSpace;", '\u{200B}'),
            ("NoBreak;", '\u{2060}'),
            ("it;", '\u{2062}'),
        ] {
            assert_eq!(read(name, true), Char(c, name.len() + 1), "{name}");
        }
    }
}
