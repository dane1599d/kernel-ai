//! CSS and HTML colours, read far enough to tell text drawn in its own
//! background's colour: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`,
//! `rgba()`, `hsl()`, `hsla()` (commas or spaces, an alpha after `/` or as a
//! fourth value), `transparent`, and the basic names. Anything else is not
//! read ([`parse`] gives `None`), and the colour around it stands.

use crate::style::css_ws;

/// A colour as drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Rgb(u8, u8, u8),
    /// Alpha zero: draws nothing.
    Clear,
}

/// The colour `value` names, ASCII case aside.
pub fn parse(value: &str) -> Option<Paint> {
    let value = value.trim_matches(css_ws).to_ascii_lowercase();
    let value = value.as_str();
    if value == "transparent" {
        return Some(Paint::Clear);
    }
    if let Some(hex) = value.strip_prefix('#') {
        return hex_color(hex);
    }
    for (prefix, hsl) in [
        ("rgba(", false),
        ("rgb(", false),
        ("hsla(", true),
        ("hsl(", true),
    ] {
        if let Some(args) = value.strip_prefix(prefix) {
            return functional(args.strip_suffix(')')?, hsl);
        }
    }
    named(value)
}

/// The first colour in a `background` shorthand: a function, a `#` value or
/// a name among its words. A gradient or image is not read.
pub fn find(value: &str) -> Option<Paint> {
    find_token(value).and_then(parse)
}

/// The colour token in a `background` shorthand, as written: a function, a
/// `#` value or a name among its words. None in a gradient or image.
pub fn find_token(value: &str) -> Option<&str> {
    let lower = value.to_ascii_lowercase();
    if lower.contains("gradient(") {
        return None;
    }
    for f in ["rgba(", "rgb(", "hsla(", "hsl("] {
        if let Some(at) = lower.find(f) {
            let end = lower[at..].find(')')?;
            return Some(&value[at..=at + end]);
        }
    }
    value.split_whitespace().find(|w| parse(w).is_some())
}

/// Whether `value` is a colour drawn partly see-through: an alpha over 0.1
/// (which is clear) and under 1, in `#rgba`, `#rrggbbaa`, `rgba()`,
/// `hsla()` or after a `/`.
pub fn translucent(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    let alpha = if let Some(hex) = value.strip_prefix('#') {
        match hex.len() {
            4 => u8::from_str_radix(&hex[3..4], 16)
                .ok()
                .map(|a| f32::from(a * 17) / 255.0),
            8 => u8::from_str_radix(&hex[6..8], 16)
                .ok()
                .map(|a| f32::from(a) / 255.0),
            _ => None,
        }
    } else if value.ends_with(')') && value.contains('(') {
        let inner = &value[value.find('(').unwrap_or(0) + 1..value.len() - 1];
        let parts: alloc::vec::Vec<&str> = inner
            .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
            .filter(|p| !p.is_empty())
            .collect();
        parts.get(3).and_then(|a| amount(a, 1.0))
    } else {
        None
    };
    alpha.is_some_and(|a| a > 0.1 && a < 1.0)
}

/// A colour in an HTML attribute (`<font color>`, `bgcolor`), as a browser
/// reads a legacy colour value: a name or `#rgb`, or else any text made into
/// hex digits and split in three (`ffffff`, `chucknorris`). `None` only for
/// an empty value or `transparent`.
pub fn legacy(value: &str) -> Option<Paint> {
    // ASCII whitespace only: U+00A0 and U+3000 are part of the value.
    let value = value.trim_matches(|c: char| c.is_ascii_whitespace());
    if value.is_empty() || value.eq_ignore_ascii_case("transparent") {
        return None;
    }
    if let Some(paint) = named(&value.to_ascii_lowercase()) {
        return Some(paint);
    }
    let short = value.strip_prefix('#').filter(|h| h.len() == 3);
    if let Some(hex) = short.filter(|h| h.bytes().all(|b| b.is_ascii_hexdigit())) {
        return hex_color(hex);
    }
    // In the standard's order: characters past U+FFFF become `00`, the
    // value is cut to 128, a leading `#` goes, and the rest become digits.
    let mut chars: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    for c in value.chars() {
        if chars.len() >= 128 {
            break;
        }
        match u32::from(c) {
            0x1_0000.. => chars.extend_from_slice(b"00"),
            _ if c.is_ascii() => chars.push(c as u8),
            _ => chars.push(b'x'),
        }
    }
    chars.truncate(128);
    let text = chars.strip_prefix(b"#").unwrap_or(&chars);
    let mut digits: alloc::vec::Vec<u8> = text
        .iter()
        .map(|&b| if b.is_ascii_hexdigit() { b } else { b'0' })
        .collect();
    while digits.is_empty() || !digits.len().is_multiple_of(3) {
        digits.push(b'0');
    }
    let third = digits.len() / 3;
    let mut parts: [&[u8]; 3] = [
        &digits[..third],
        &digits[third..2 * third],
        &digits[2 * third..],
    ];
    if third > 8 {
        parts = parts.map(|p| &p[p.len() - 8..]);
    }
    while parts[0].len() > 2 && parts.iter().all(|p| p[0] == b'0') {
        parts = parts.map(|p| &p[1..]);
    }
    let channel = |p: &[u8]| {
        let p = &p[..p.len().min(2)];
        u8::from_str_radix(core::str::from_utf8(p).ok()?, 16).ok()
    };
    Some(Paint::Rgb(
        channel(parts[0])?,
        channel(parts[1])?,
        channel(parts[2])?,
    ))
}

/// Whether two colours are close enough that text in one on the other
/// cannot be read: within 48 summed over the channels.
pub fn near(a: (u8, u8, u8), b: (u8, u8, u8)) -> bool {
    let d = |x: u8, y: u8| u32::from(x.abs_diff(y));
    d(a.0, b.0) + d(a.1, b.1) + d(a.2, b.2) <= 48
}

fn hex_color(hex: &str) -> Option<Paint> {
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let digit = |i: usize| u8::from_str_radix(&hex[i..=i], 16).ok();
    let pair = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    let (r, g, b, a) = match hex.len() {
        3 => (digit(0)? * 17, digit(1)? * 17, digit(2)? * 17, 255),
        4 => (
            digit(0)? * 17,
            digit(1)? * 17,
            digit(2)? * 17,
            digit(3)? * 17,
        ),
        6 => (pair(0)?, pair(2)?, pair(4)?, 255),
        8 => (pair(0)?, pair(2)?, pair(4)?, pair(6)?),
        _ => return None,
    };
    Some(if a <= 25 {
        Paint::Clear
    } else {
        Paint::Rgb(r, g, b)
    })
}

/// A number, with `%` read as a share of `full`.
fn amount(arg: &str, full: f32) -> Option<f32> {
    match arg.strip_suffix('%') {
        Some(p) => p.parse::<f32>().ok().map(|p| p / 100.0 * full),
        None => arg.trim_end_matches("deg").parse::<f32>().ok(),
    }
}

fn functional(args: &str, hsl: bool) -> Option<Paint> {
    // One strict form: commas between all values, or CSS whitespace with an
    // optional `/ alpha`; channels all percentages or all numbers. Other
    // spaces (no-break, ideographic) separate nothing, and a `/` has no
    // place in the comma form.
    let comma = args.contains(',');
    if comma {
        let fields: alloc::vec::Vec<&str> =
            args.split(',').map(|f| f.trim_matches(css_ws)).collect();
        if !(3..=4).contains(&fields.len())
            || args.contains('/')
            || fields.iter().any(|f| f.is_empty() || f.contains(css_ws))
        {
            return None;
        }
        if !hsl
            && fields[..3]
                .iter()
                .map(|f| f.ends_with('%'))
                .collect::<alloc::vec::Vec<_>>()
                .windows(2)
                .any(|w| w[0] != w[1])
        {
            return None;
        }
    } else {
        let (channels, alpha) = match args.split_once('/') {
            Some((c, a)) => (c, Some(a)),
            None => (args, None),
        };
        let words = |s: &str| s.split(css_ws).filter(|w| !w.is_empty()).count();
        if words(channels) != 3 || alpha.is_some_and(|a| words(a) != 1) {
            return None;
        }
    }
    let parts: alloc::vec::Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || css_ws(c))
        .filter(|p| !p.is_empty())
        .collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    if let Some(alpha) = parts.get(3)
        && amount(alpha, 1.0)? <= 0.1
    {
        return Some(Paint::Clear);
    }
    let channel = |v: f32| v.clamp(0.0, 255.0) as u8;
    if !hsl {
        let c = |i: usize| amount(parts[i], 255.0).map(channel);
        return Some(Paint::Rgb(c(0)?, c(1)?, c(2)?));
    }
    let wrap = |v: f32, by: f32| {
        let r = v % by;
        if r < 0.0 { r + by } else { r }
    };
    let abs = |v: f32| if v < 0.0 { -v } else { v };
    let h = wrap(amount(parts[0], 360.0)?, 360.0) / 60.0;
    // Saturation and lightness: percentages; bare numbers are percentages
    // in the space form, and drop the colour in the comma form.
    let comma = args.contains(',');
    let share = |p: &str| match p.strip_suffix('%') {
        Some(_) => amount(p, 1.0),
        None if comma => None,
        None => p.parse::<f32>().ok().map(|n| n / 100.0),
    };
    let s = share(parts[1])?.clamp(0.0, 1.0);
    let l = share(parts[2])?.clamp(0.0, 1.0);
    let c = (1.0 - abs(2.0 * l - 1.0)) * s;
    let x = c * (1.0 - abs(wrap(h, 2.0) - 1.0));
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f32| channel((v + m) * 255.0 + 0.5);
    Some(Paint::Rgb(to(r), to(g), to(b)))
}

/// The CSS named colours, all 148, sorted for a binary search. Their
/// values were read from a browser engine's computed styles.
#[rustfmt::skip]
const NAMED: &[(&str, (u8, u8, u8))] = &[
    ("aliceblue", (240, 248, 255)), ("antiquewhite", (250, 235, 215)), ("aqua", (0, 255, 255)),
    ("aquamarine", (127, 255, 212)), ("azure", (240, 255, 255)), ("beige", (245, 245, 220)),
    ("bisque", (255, 228, 196)), ("black", (0, 0, 0)), ("blanchedalmond", (255, 235, 205)),
    ("blue", (0, 0, 255)), ("blueviolet", (138, 43, 226)), ("brown", (165, 42, 42)),
    ("burlywood", (222, 184, 135)), ("cadetblue", (95, 158, 160)), ("chartreuse", (127, 255, 0)),
    ("chocolate", (210, 105, 30)), ("coral", (255, 127, 80)), ("cornflowerblue", (100, 149, 237)),
    ("cornsilk", (255, 248, 220)), ("crimson", (220, 20, 60)), ("cyan", (0, 255, 255)),
    ("darkblue", (0, 0, 139)), ("darkcyan", (0, 139, 139)), ("darkgoldenrod", (184, 134, 11)),
    ("darkgray", (169, 169, 169)), ("darkgreen", (0, 100, 0)), ("darkgrey", (169, 169, 169)),
    ("darkkhaki", (189, 183, 107)), ("darkmagenta", (139, 0, 139)),
    ("darkolivegreen", (85, 107, 47)), ("darkorange", (255, 140, 0)),
    ("darkorchid", (153, 50, 204)), ("darkred", (139, 0, 0)), ("darksalmon", (233, 150, 122)),
    ("darkseagreen", (143, 188, 143)), ("darkslateblue", (72, 61, 139)),
    ("darkslategray", (47, 79, 79)), ("darkslategrey", (47, 79, 79)),
    ("darkturquoise", (0, 206, 209)), ("darkviolet", (148, 0, 211)), ("deeppink", (255, 20, 147)),
    ("deepskyblue", (0, 191, 255)), ("dimgray", (105, 105, 105)), ("dimgrey", (105, 105, 105)),
    ("dodgerblue", (30, 144, 255)), ("firebrick", (178, 34, 34)), ("floralwhite", (255, 250, 240)),
    ("forestgreen", (34, 139, 34)), ("fuchsia", (255, 0, 255)), ("gainsboro", (220, 220, 220)),
    ("ghostwhite", (248, 248, 255)), ("gold", (255, 215, 0)), ("goldenrod", (218, 165, 32)),
    ("gray", (128, 128, 128)), ("green", (0, 128, 0)), ("greenyellow", (173, 255, 47)),
    ("grey", (128, 128, 128)), ("honeydew", (240, 255, 240)), ("hotpink", (255, 105, 180)),
    ("indianred", (205, 92, 92)), ("indigo", (75, 0, 130)), ("ivory", (255, 255, 240)),
    ("khaki", (240, 230, 140)), ("lavender", (230, 230, 250)), ("lavenderblush", (255, 240, 245)),
    ("lawngreen", (124, 252, 0)), ("lemonchiffon", (255, 250, 205)),
    ("lightblue", (173, 216, 230)), ("lightcoral", (240, 128, 128)),
    ("lightcyan", (224, 255, 255)), ("lightgoldenrodyellow", (250, 250, 210)),
    ("lightgray", (211, 211, 211)), ("lightgreen", (144, 238, 144)),
    ("lightgrey", (211, 211, 211)), ("lightpink", (255, 182, 193)),
    ("lightsalmon", (255, 160, 122)), ("lightseagreen", (32, 178, 170)),
    ("lightskyblue", (135, 206, 250)), ("lightslategray", (119, 136, 153)),
    ("lightslategrey", (119, 136, 153)), ("lightsteelblue", (176, 196, 222)),
    ("lightyellow", (255, 255, 224)), ("lime", (0, 255, 0)), ("limegreen", (50, 205, 50)),
    ("linen", (250, 240, 230)), ("magenta", (255, 0, 255)), ("maroon", (128, 0, 0)),
    ("mediumaquamarine", (102, 205, 170)), ("mediumblue", (0, 0, 205)),
    ("mediumorchid", (186, 85, 211)), ("mediumpurple", (147, 112, 219)),
    ("mediumseagreen", (60, 179, 113)), ("mediumslateblue", (123, 104, 238)),
    ("mediumspringgreen", (0, 250, 154)), ("mediumturquoise", (72, 209, 204)),
    ("mediumvioletred", (199, 21, 133)), ("midnightblue", (25, 25, 112)),
    ("mintcream", (245, 255, 250)), ("mistyrose", (255, 228, 225)), ("moccasin", (255, 228, 181)),
    ("navajowhite", (255, 222, 173)), ("navy", (0, 0, 128)), ("oldlace", (253, 245, 230)),
    ("olive", (128, 128, 0)), ("olivedrab", (107, 142, 35)), ("orange", (255, 165, 0)),
    ("orangered", (255, 69, 0)), ("orchid", (218, 112, 214)), ("palegoldenrod", (238, 232, 170)),
    ("palegreen", (152, 251, 152)), ("paleturquoise", (175, 238, 238)),
    ("palevioletred", (219, 112, 147)), ("papayawhip", (255, 239, 213)),
    ("peachpuff", (255, 218, 185)), ("peru", (205, 133, 63)), ("pink", (255, 192, 203)),
    ("plum", (221, 160, 221)), ("powderblue", (176, 224, 230)), ("purple", (128, 0, 128)),
    ("rebeccapurple", (102, 51, 153)), ("red", (255, 0, 0)), ("rosybrown", (188, 143, 143)),
    ("royalblue", (65, 105, 225)), ("saddlebrown", (139, 69, 19)), ("salmon", (250, 128, 114)),
    ("sandybrown", (244, 164, 96)), ("seagreen", (46, 139, 87)), ("seashell", (255, 245, 238)),
    ("sienna", (160, 82, 45)), ("silver", (192, 192, 192)), ("skyblue", (135, 206, 235)),
    ("slateblue", (106, 90, 205)), ("slategray", (112, 128, 144)), ("slategrey", (112, 128, 144)),
    ("snow", (255, 250, 250)), ("springgreen", (0, 255, 127)), ("steelblue", (70, 130, 180)),
    ("tan", (210, 180, 140)), ("teal", (0, 128, 128)), ("thistle", (216, 191, 216)),
    ("tomato", (255, 99, 71)), ("turquoise", (64, 224, 208)), ("violet", (238, 130, 238)),
    ("wheat", (245, 222, 179)), ("white", (255, 255, 255)), ("whitesmoke", (245, 245, 245)),
    ("yellow", (255, 255, 0)), ("yellowgreen", (154, 205, 50)),
];

fn named(name: &str) -> Option<Paint> {
    let at = NAMED
        .binary_search_by(|(n, _)| n.as_bytes().cmp(name.as_bytes()))
        .ok()?;
    let (r, g, b) = NAMED[at].1;
    Some(Paint::Rgb(r, g, b))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_in_their_forms() {
        let white = Some(Paint::Rgb(255, 255, 255));
        for v in [
            "#fff",
            "#FFFFFF",
            "#ffff",
            "#ffffffff",
            "white",
            "rgb(255, 255, 255)",
            "rgb(255 255 255)",
            "rgb(100%,100%,100%)",
            "rgba(255,255,255,1)",
            "hsl(0, 0%, 100%)",
            "hsl(0 0% 100% / 1)",
        ] {
            assert_eq!(parse(v), white, "{v}");
        }
        for v in [
            "transparent",
            "#0000",
            "#00000000",
            "rgba(0,0,0,0)",
            "rgb(0 0 0 / 0)",
            "rgb(1,2,3,0%)",
            "hsla(0,0%,0%,0)",
        ] {
            assert_eq!(parse(v), Some(Paint::Clear), "{v}");
        }
        assert_eq!(parse("hsl(120, 100%, 25%)"), Some(Paint::Rgb(0, 128, 0)));
        // Bare numbers are percentages in the space form, and void in the
        // comma form.
        assert_eq!(parse("hsl(0 0 1)"), Some(Paint::Rgb(3, 3, 3)));
        assert_eq!(parse("hsl(0, 0, 100)"), None);
        assert!(translucent("rgba(0,0,0,.5)") && translucent("#0008") && !translucent("#000"));
        // Forms browsers reject are not read.
        for v in ["rgb(0 0 0 1)", "rgb(0%, 0, 0)", "rgb(0, 0 0)"] {
            assert_eq!(parse(v), None, "{v}");
        }
        for v in ["#ggg", "#12345", "var(--x)", "currentcolor", "rgb(1,2)", ""] {
            assert_eq!(parse(v), None, "{v}");
        }
        assert_eq!(find("url(a.png) #000 no-repeat"), Some(Paint::Rgb(0, 0, 0)));
        assert_eq!(find("rgb(0, 0, 0) url(a.png)"), Some(Paint::Rgb(0, 0, 0)));
        assert_eq!(find("linear-gradient(#fff, #fff)"), None);
        assert!(near((255, 255, 255), (250, 250, 240)));
        assert_eq!(parse("rgba(0,0,0,0.05)"), Some(Paint::Clear));
        assert_eq!(parse("ghostwhite"), Some(Paint::Rgb(248, 248, 255)));
    }

    /// As the WHATWG's rules for parsing a legacy colour value read them.
    #[test]
    fn legacy_colours_read_as_a_browser_reads_them() {
        let rgb = |r, g, b| Some(Paint::Rgb(r, g, b));
        assert_eq!(legacy("ffffff"), rgb(255, 255, 255));
        assert_eq!(legacy("#fff"), rgb(255, 255, 255));
        assert_eq!(legacy("White"), rgb(255, 255, 255));
        assert_eq!(legacy("chucknorris"), rgb(0xC0, 0, 0));
        assert_eq!(legacy("#ffffffff"), rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(legacy("fffffg"), rgb(0xFF, 0xFF, 0xF0));
        assert_eq!(legacy(""), None);
        assert_eq!(legacy("transparent"), None);
        assert_eq!(legacy("lightcyan"), rgb(224, 255, 255));
        assert_eq!(legacy("darkblue"), rgb(0, 0, 139));
        // U+00A0 is no whitespace here: it becomes a digit.
        assert_eq!(legacy("\u{A0}white"), rgb(0, 0, 0x0E));
        // Characters past U+FFFF are `00` before the cut at 128.
        let astral = alloc::format!("{}{}", "\u{1F600}".repeat(64), "f".repeat(64));
        assert_eq!(legacy(&astral), rgb(0, 0, 0));
        assert!(!near((255, 255, 255), (200, 200, 200)));
    }
}
