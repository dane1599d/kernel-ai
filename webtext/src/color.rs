//! CSS and HTML colours, read far enough to tell text drawn in its own
//! background's colour: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`,
//! `rgba()`, `hsl()`, `hsla()` (commas or spaces, an alpha after `/` or as a
//! fourth value), `transparent`, and the basic names. Anything else is not
//! read ([`parse`] gives `None`), and the colour around it stands.

/// A colour as drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Rgb(u8, u8, u8),
    /// Alpha zero: draws nothing.
    Clear,
}

/// The colour `value` names, ASCII case aside.
pub fn parse(value: &str) -> Option<Paint> {
    let value = value.trim().to_ascii_lowercase();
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
    let lower = value.to_ascii_lowercase();
    if lower.contains("gradient(") {
        return None;
    }
    for f in ["rgba(", "rgb(", "hsla(", "hsl("] {
        if let Some(at) = lower.find(f) {
            let end = lower[at..].find(')')?;
            return parse(&lower[at..=at + end]);
        }
    }
    lower.split_whitespace().find_map(parse)
}

/// A colour in an HTML attribute (`<font color>`, `bgcolor`), as a browser
/// reads a legacy colour value: a name or `#rgb`, or else any text made into
/// hex digits and split in three (`ffffff`, `chucknorris`). `None` only for
/// an empty value or `transparent`.
pub fn legacy(value: &str) -> Option<Paint> {
    let value = value.trim();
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
    let text = value.strip_prefix('#').unwrap_or(value);
    let mut digits: alloc::vec::Vec<u8> = alloc::vec::Vec::new();
    for c in text.chars().take(128) {
        if u32::from(c) > 0xFFFF {
            digits.extend_from_slice(b"00");
        } else {
            digits.push(if c.is_ascii_hexdigit() { c as u8 } else { b'0' });
        }
    }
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
    let parts: alloc::vec::Vec<&str> = args
        .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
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
    let s = amount(parts[1], 1.0)?.clamp(0.0, 1.0);
    let l = amount(parts[2], 1.0)?.clamp(0.0, 1.0);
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

fn named(name: &str) -> Option<Paint> {
    let (r, g, b) = match name {
        "white" => (255, 255, 255),
        "black" => (0, 0, 0),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "blue" => (0, 0, 255),
        "navy" => (0, 0, 128),
        "yellow" => (255, 255, 0),
        "orange" => (255, 165, 0),
        "gray" | "grey" => (128, 128, 128),
        "silver" => (192, 192, 192),
        "maroon" => (128, 0, 0),
        "purple" => (128, 0, 128),
        "fuchsia" | "magenta" => (255, 0, 255),
        "olive" => (128, 128, 0),
        "teal" => (0, 128, 128),
        "aqua" | "cyan" => (0, 255, 255),
        "whitesmoke" => (245, 245, 245),
        "snow" => (255, 250, 250),
        "ivory" => (255, 255, 240),
        "ghostwhite" => (248, 248, 255),
        "mintcream" => (245, 255, 250),
        "aliceblue" => (240, 248, 255),
        "azure" => (240, 255, 255),
        "honeydew" => (240, 255, 240),
        "seashell" => (255, 245, 238),
        "floralwhite" => (255, 250, 240),
        "oldlace" => (253, 245, 230),
        "linen" => (250, 240, 230),
        "lavenderblush" => (255, 240, 245),
        "beige" => (245, 245, 220),
        "cornsilk" => (255, 248, 220),
        "lightyellow" => (255, 255, 224),
        "lemonchiffon" => (255, 250, 205),
        "mistyrose" => (255, 228, 225),
        "gainsboro" => (220, 220, 220),
        "lightgray" | "lightgrey" => (211, 211, 211),
        "darkgray" | "darkgrey" => (169, 169, 169),
        "dimgray" | "dimgrey" => (105, 105, 105),
        _ => return None,
    };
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
        assert!(!near((255, 255, 255), (200, 200, 200)));
    }
}
