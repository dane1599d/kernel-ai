//! Character references: numeric ones (`&#233;`, `&#xE9;`) as the WHATWG
//! tokenizer reads them, and the common named ones, written by hand. A name
//! not in [`NAMED`] stays literal, so `&foo;` reads as `&foo;`.
//!
//! A reference decodes to one character, which the reader then filters like
//! any other: `&zwj;` and `&#8203;` are dropped as characters that draw
//! nothing, `&#1;` as a control.

/// The named references read, each one character. Case matters (`&Eacute;`
/// and `&eacute;` differ), as in HTML.
const NAMED: &[(&str, char)] = &[
    ("AElig", 'Æ'),
    ("Aacute", 'Á'),
    ("Acirc", 'Â'),
    ("Agrave", 'À'),
    ("Aring", 'Å'),
    ("Auml", 'Ä'),
    ("Ccedil", 'Ç'),
    ("Dagger", '‡'),
    ("Eacute", 'É'),
    ("Egrave", 'È'),
    ("Iacute", 'Í'),
    ("Ntilde", 'Ñ'),
    ("Oacute", 'Ó'),
    ("Ouml", 'Ö'),
    ("Prime", '″'),
    ("Uacute", 'Ú'),
    ("Uuml", 'Ü'),
    ("aacute", 'á'),
    ("acirc", 'â'),
    ("aelig", 'æ'),
    ("agrave", 'à'),
    ("amp", '&'),
    ("apos", '\''),
    ("aring", 'å'),
    ("auml", 'ä'),
    ("bdquo", '„'),
    ("bull", '•'),
    ("ccedil", 'ç'),
    ("cent", '¢'),
    ("copy", '©'),
    ("dagger", '†'),
    ("darr", '↓'),
    ("deg", '°'),
    ("divide", '÷'),
    ("eacute", 'é'),
    ("ecirc", 'ê'),
    ("egrave", 'è'),
    ("emsp", '\u{2003}'),
    ("ensp", '\u{2002}'),
    ("euml", 'ë'),
    ("euro", '€'),
    ("frac12", '½'),
    ("frac14", '¼'),
    ("frac34", '¾'),
    ("gt", '>'),
    ("harr", '↔'),
    ("hellip", '…'),
    ("iacute", 'í'),
    ("icirc", 'î'),
    ("iexcl", '¡'),
    ("iquest", '¿'),
    ("iuml", 'ï'),
    ("laquo", '«'),
    ("larr", '←'),
    ("ldquo", '“'),
    ("lrm", '\u{200E}'),
    ("lsaquo", '‹'),
    ("lsquo", '‘'),
    ("lt", '<'),
    ("mdash", '—'),
    ("micro", 'µ'),
    ("middot", '·'),
    ("minus", '−'),
    ("nbsp", '\u{A0}'),
    ("ndash", '–'),
    ("ntilde", 'ñ'),
    ("oacute", 'ó'),
    ("ocirc", 'ô'),
    ("ograve", 'ò'),
    ("oslash", 'ø'),
    ("ouml", 'ö'),
    ("para", '¶'),
    ("permil", '‰'),
    ("plusmn", '±'),
    ("pound", '£'),
    ("prime", '′'),
    ("quot", '"'),
    ("raquo", '»'),
    ("rarr", '→'),
    ("rdquo", '”'),
    ("reg", '®'),
    ("rlm", '\u{200F}'),
    ("rsaquo", '›'),
    ("rsquo", '’'),
    ("sbquo", '‚'),
    ("sect", '§'),
    ("shy", '\u{AD}'),
    ("sup2", '²'),
    ("sup3", '³'),
    ("szlig", 'ß'),
    ("thinsp", '\u{2009}'),
    ("times", '×'),
    ("trade", '™'),
    ("uacute", 'ú'),
    ("uarr", '↑'),
    ("ucirc", 'û'),
    ("ugrave", 'ù'),
    ("uuml", 'ü'),
    ("yen", '¥'),
    ("zwj", '\u{200D}'),
    ("zwnj", '\u{200C}'),
];

/// The names HTML still reads without their `;` (`&amp` in `a &amp b`). In
/// an attribute value one is left literal when a letter, digit or `=`
/// follows, as in `?a=1&copy=2`.
const LEGACY: &[&str] = &["amp", "copy", "gt", "lt", "nbsp", "quot", "reg"];

/// The longest name in [`NAMED`] is 6 bytes; a run is read up to this.
const MAX_RUN: usize = 32;

/// The character a reference at `after` decodes to, with the bytes it took
/// counting the `&`, or `None` to leave the `&` literal. `after` is the input
/// just past the `&`; `in_attr` is true inside an attribute value.
pub fn decode(after: &[u8], in_attr: bool) -> Option<(char, usize)> {
    match after.first()? {
        b'#' => numeric(&after[1..]).map(|(c, used)| (c, 2 + used)),
        b if b.is_ascii_alphanumeric() => named(after, in_attr),
        _ => None,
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

/// `&name;`, or one of [`LEGACY`] without its `;`.
fn named(after: &[u8], in_attr: bool) -> Option<(char, usize)> {
    let run = after
        .iter()
        .take(MAX_RUN)
        .take_while(|b| b.is_ascii_alphanumeric())
        .count();
    let name = &after[..run];
    if after.get(run) == Some(&b';')
        && let Some(&(_, c)) = NAMED.iter().find(|(n, _)| n.as_bytes() == name)
    {
        return Some((c, 1 + run + 1));
    }
    let legacy = LEGACY.iter().find(|l| name.starts_with(l.as_bytes()))?;
    let next = after.get(legacy.len());
    if in_attr && next.is_some_and(|&b| b.is_ascii_alphanumeric() || b == b'=') {
        return None;
    }
    let &(_, c) = NAMED.iter().find(|(n, _)| n == legacy)?;
    Some((c, 1 + legacy.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str, in_attr: bool) -> Option<(char, usize)> {
        decode(s.as_bytes(), in_attr)
    }

    #[test]
    fn numeric_references_read_as_the_whatwg_tokenizer_reads_them() {
        assert_eq!(read("#233;", false), Some(('é', 6)));
        assert_eq!(read("#xE9;", false), Some(('é', 6)));
        assert_eq!(read("#XE9", false), Some(('é', 5)));
        assert_eq!(read("#0;", false), Some(('\u{FFFD}', 4)));
        assert_eq!(read("#xD800;", false), Some(('\u{FFFD}', 8)));
        assert_eq!(read("#x110000;", false), Some(('\u{FFFD}', 10)));
        assert_eq!(read("#150;", false), Some(('–', 6)));
        assert_eq!(read("#129;", false), Some(('\u{81}', 6)));
        assert_eq!(read("#;", false), None);
        assert_eq!(read("#x;", false), None);
        // A flood of digits saturates and is read to its end.
        let long = alloc::format!("#{};", "9".repeat(10_000));
        assert_eq!(read(&long, false), Some(('\u{FFFD}', 10_003)));
    }

    #[test]
    fn named_references_need_their_semicolon_but_the_legacy_few() {
        assert_eq!(read("amp;", false), Some(('&', 5)));
        assert_eq!(read("eacute;", false), Some(('é', 8)));
        assert_eq!(read("Eacute;", false), Some(('É', 8)));
        assert_eq!(read("eacute", false), None);
        assert_eq!(read("foo;", false), None);
        assert_eq!(read("amp b", false), Some(('&', 4)));
        assert_eq!(read("ampfoo", false), Some(('&', 4)));
        assert_eq!(read("copy=2", true), None);
        assert_eq!(read("copyx", true), None);
        assert_eq!(read("copy x", true), Some(('©', 5)));
        assert_eq!(read(" x", false), None);
    }
}
