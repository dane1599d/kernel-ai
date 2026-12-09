//! Text: ST_Xstring escapes, and skipping `mc:Fallback`.

use alloc::borrow::Cow;
use alloc::string::String;
use kaidoc::xml::{Event, Ns};

/// `_xHHHH_` read as the UTF-16 unit it says (`_x005F_` is `_`, `_x000D_` a
/// carriage return), pairs of surrogates joined and a half alone U+FFFD. The
/// escapes only shrink the text. Excel writes one for each control character
/// and for a literal `_xHHHH_`.
pub(crate) fn xstring(s: &str) -> Cow<'_, str> {
    if !s.contains("_x") {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut high: Option<u16> = None;
    let flush = |high: &mut Option<u16>, out: &mut String| {
        if high.take().is_some() {
            out.push(char::REPLACEMENT_CHARACTER);
        }
    };
    let mut rest = s;
    while !rest.is_empty() {
        let unit = rest
            .strip_prefix("_x")
            .and_then(|r| r.get(..5).map(|h| (h, &r[5..])))
            .and_then(|(h, after)| {
                let (digits, close) = h.split_at(4);
                let hex = digits.bytes().all(|b| b.is_ascii_hexdigit());
                (close == "_" && hex)
                    .then(|| u16::from_str_radix(digits, 16).ok())
                    .flatten()
                    .map(|u| (u, after))
            });
        match unit {
            Some((u, after)) => {
                rest = after;
                match (high, u) {
                    (Some(h), 0xDC00..=0xDFFF) => {
                        let c = 0x10000 + ((u32::from(h) - 0xD800) << 10) + (u32::from(u) - 0xDC00);
                        out.push(char::from_u32(c).unwrap_or(char::REPLACEMENT_CHARACTER));
                        high = None;
                    }
                    (_, 0xD800..=0xDBFF) => {
                        flush(&mut high, &mut out);
                        high = Some(u);
                    }
                    _ => {
                        flush(&mut high, &mut out);
                        out.push(
                            char::from_u32(u32::from(u)).unwrap_or(char::REPLACEMENT_CHARACTER),
                        );
                    }
                }
            }
            None => {
                flush(&mut high, &mut out);
                let c = rest.chars().next().unwrap_or_default();
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    flush(&mut high, &mut out);
    Cow::Owned(out)
}

/// Skips the subtree of each `mc:Fallback`, which repeats what its
/// `mc:Choice` says in older terms: every reader asks of each event whether to
/// ignore it.
#[derive(Default)]
pub(crate) struct Skip(usize);

impl Skip {
    pub(crate) fn skips(&mut self, event: &Event) -> bool {
        if self.0 > 0 {
            match event {
                Event::Start(_) => self.0 += 1,
                Event::End(..) => self.0 -= 1,
                Event::Text(_) => {}
            }
            return true;
        }
        if let Event::Start(tag) = event
            && tag.ns == Ns::Mc
            && tag.local == "Fallback"
        {
            self.0 = 1;
            return true;
        }
        false
    }
}
