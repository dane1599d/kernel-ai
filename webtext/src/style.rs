//! Whether an element's inline `style` keeps its text from being seen.
//!
//! Read fail-closed: a declaration that might hide is taken to hide. So a
//! style with a CSS escape (`d\isplay`), or a value the page computes
//! (`var(…)`, `calc(…)`) for `display`, `visibility`, `opacity` or
//! `font-size`, hides; a later declaration that would show again is not
//! read as undoing an earlier one that hides. The page's style sheets are
//! not read (see the crate's notes).

/// A distance at least this far, in CSS pixels, moves text off the screen.
const FAR_PX: f32 = 1000.0;

/// Whether `style` hides its element: `display: none`, `visibility: hidden`
/// or `collapse`, `content-visibility: hidden`, `opacity` at most 0.1, a
/// `font-size` under 1px, `color: transparent`, a colour the same as its
/// background, a box at most 1px wide or high that clips what overflows, a
/// `clip` or `clip-path` that leaves nothing, `scale(0)`, or a position,
/// margin, indent or translation 1000px or more off.
pub fn hides(style: &str) -> bool {
    if style.contains('\\') {
        return true;
    }
    let mut small_box = false;
    let mut clips = false;
    let mut color: Option<&str> = None;
    let mut background: Option<&str> = None;
    let cleaned = uncomment(style);
    for decl in cleaned.split(';') {
        let Some((prop, value)) = decl.split_once(':') else {
            continue;
        };
        let prop = prop.trim();
        let value = value.trim();
        let value = value.strip_suffix("!important").unwrap_or(value).trim();
        let computed = ["var(", "calc(", "env(", "attr(", "clamp(", "min(", "max("]
            .iter()
            .any(|f| value.contains(f));
        let hidden = match prop {
            "display" => value == "none" || computed,
            "visibility" => matches!(value, "hidden" | "collapse") || computed,
            "content-visibility" => value == "hidden",
            "opacity" => {
                computed
                    || number(value).is_none_or(
                        |(n, unit)| {
                            if unit == "%" { n <= 10.0 } else { n <= 0.1 }
                        },
                    )
            }
            "font-size" => computed || px(value).is_some_and(|n| n < 1.0),
            "color" | "-webkit-text-fill-color" => {
                if prop == "color" {
                    color = Some(value);
                }
                transparent(value)
            }
            "background" | "background-color" => {
                background = Some(value);
                false
            }
            "width" | "height" | "max-width" | "max-height" => {
                small_box |= px(value).is_some_and(|n| n <= 1.0);
                false
            }
            "overflow" | "overflow-x" | "overflow-y" => {
                clips |= value
                    .split_whitespace()
                    .any(|v| matches!(v, "hidden" | "clip"));
                false
            }
            "clip" => value.starts_with("rect(") && lengths(&value[5..]).all(|n| n <= 1.0),
            "clip-path" => clip_path_hides(value),
            "transform" => transform_hides(value),
            "filter" => value.split("opacity(").skip(1).any(|a| {
                number(a.trim_start())
                    .is_some_and(|(n, unit)| if unit == "%" { n <= 10.0 } else { n <= 0.1 })
            }),
            "left" | "top" | "right" | "bottom" | "inset" | "margin" | "margin-left"
            | "margin-top" | "margin-right" | "text-indent" | "translate" => {
                lengths(value).any(far)
            }
            _ => false,
        };
        if hidden {
            return true;
        }
    }
    if small_box && clips {
        return true;
    }
    matches!((color, background), (Some(c), Some(b)) if c == b)
}

/// `s` ASCII-lowercased, with `/* … */` comments taken out (an unclosed one
/// runs to the end), as CSS reads `display:/**/none`.
fn uncomment(s: &str) -> alloc::string::String {
    let mut out = alloc::string::String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        out.push(' ');
        rest = match rest[start + 2..].find("*/") {
            Some(end) => &rest[start + 2 + end + 2..],
            None => "",
        };
    }
    out.push_str(rest);
    out.make_ascii_lowercase();
    out
}

fn far(n: f32) -> bool {
    n >= FAR_PX || n <= -FAR_PX
}

/// A number and its unit from the start of `s`: `-12.5px` is (-12.5, "px").
fn number(s: &str) -> Option<(f32, &str)> {
    let b = s.as_bytes();
    let mut i = 0;
    let negative = match b.first() {
        Some(b'-') => {
            i = 1;
            true
        }
        Some(b'+') => {
            i = 1;
            false
        }
        _ => false,
    };
    let mut value: f32 = 0.0;
    let mut digits = 0;
    while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
        value = value * 10.0 + f32::from(d - b'0');
        i += 1;
        digits += 1;
    }
    if b.get(i) == Some(&b'.') {
        i += 1;
        let mut scale = 0.1;
        while let Some(d) = b.get(i).filter(|c| c.is_ascii_digit()) {
            value += f32::from(d - b'0') * scale;
            scale /= 10.0;
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    let unit_len = b[i..]
        .iter()
        .take_while(|c| c.is_ascii_alphabetic() || **c == b'%')
        .count();
    Some((if negative { -value } else { value }, &s[i..i + unit_len]))
}

/// A length in CSS pixels, taking `em` and `rem` as 16px; `None` for a
/// keyword or a unit with no fixed size here (`vw`, `%` of an unknown box).
fn px(s: &str) -> Option<f32> {
    let (n, unit) = number(s)?;
    let scale = match unit {
        "" | "px" => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "q" => 96.0 / 101.6,
        "em" | "rem" => 16.0,
        "ex" | "ch" => 8.0,
        // Zero of any unit is zero.
        _ if n == 0.0 => 0.0,
        _ => return None,
    };
    Some(n * scale)
}

/// The lengths in a value, read from each run that starts with a digit or a
/// sign: `rect(0 0 0 0)` gives four, `translate(-9999px, 0)` two.
fn lengths(value: &str) -> impl Iterator<Item = f32> + '_ {
    value
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '(' | ')' | '/'))
        .filter_map(px)
}

/// A colour that draws nothing: `transparent`, or an `rgb`/`hsl` form whose
/// alpha is zero.
fn transparent(value: &str) -> bool {
    if value == "transparent" {
        return true;
    }
    let functional = [
        "rgb(", "rgba(", "hsl(", "hsla(", "hwb(", "lab(", "lch(", "oklab(", "oklch(",
    ];
    if !functional.iter().any(|f| value.starts_with(f)) {
        return false;
    }
    let inner = value.trim_end_matches(')');
    let alpha = match inner.rsplit_once('/') {
        Some((_, a)) => a,
        None if value.starts_with("rgba(") || value.starts_with("hsla(") => {
            inner.rsplit_once(',').map_or("", |(_, a)| a)
        }
        None => return false,
    };
    number(alpha.trim()).is_some_and(|(n, _)| n == 0.0)
}

/// `inset(50%)` or more, or `circle(0)`/`ellipse(0 0)`: nothing is left.
fn clip_path_hides(value: &str) -> bool {
    if let Some(args) = value.strip_prefix("inset(") {
        return args
            .split_whitespace()
            .next()
            .and_then(number)
            .is_some_and(|(n, unit)| unit == "%" && n >= 50.0);
    }
    for shape in ["circle(", "ellipse("] {
        if let Some(args) = value.strip_prefix(shape) {
            return args
                .split_whitespace()
                .next()
                .and_then(px)
                .is_some_and(|n| n == 0.0);
        }
    }
    false
}

/// `scale(0)` in any of its forms, or a translation 1000px or more off.
fn transform_hides(value: &str) -> bool {
    let mut rest = value;
    while let Some(open) = rest.find('(') {
        let name = rest[..open]
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '-')
            .next()
            .unwrap_or("");
        let args = &rest[open + 1..];
        let args = &args[..args.find(')').unwrap_or(args.len())];
        let first = args
            .split(|c: char| c.is_whitespace() || c == ',')
            .find(|a| !a.is_empty());
        let hides = match name {
            "scale" | "scalex" | "scaley" | "scale3d" => {
                first.and_then(number).is_some_and(|(n, _)| n == 0.0)
            }
            "translate" | "translatex" | "translatey" | "translate3d" => lengths(args).any(far),
            _ => false,
        };
        if hides {
            return true;
        }
        rest = &rest[open + 1..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::hides;

    #[test]
    fn every_hiding_form_hides() {
        for style in [
            "display:none",
            "DISPLAY : NONE !important",
            "display:/* x */none",
            "color:red; display: none",
            "d\\isplay:none",
            "display: var(--d)",
            "visibility:hidden",
            "visibility: collapse",
            "content-visibility: hidden",
            "opacity:0",
            "opacity: .05",
            "opacity: 5%",
            "opacity: calc(0)",
            "font-size:0",
            "font-size: 0px",
            "font-size:0.01em",
            "font-size: var(--x)",
            "color: transparent",
            "color: rgba(0,0,0,0)",
            "color: rgb(0 0 0 / 0)",
            "color:#fff;background:#fff",
            "width:0;height:0;overflow:hidden",
            "position:absolute;width:1px;height:1px;overflow:hidden;clip:rect(0 0 0 0)",
            "clip: rect(0, 0, 0, 0)",
            "clip-path: inset(50%)",
            "clip-path: circle(0)",
            "transform: scale(0)",
            "transform: rotate(0) scaleX(0)",
            "transform: translateX(-9999px)",
            "position:absolute; left:-9999px",
            "position:absolute; top: -10000px",
            "text-indent:-9999em",
            "margin-left: -2000px",
            "filter: opacity(0)",
            "filter: blur(1px) opacity(5%)",
        ] {
            assert!(hides(style), "{style}");
        }
    }

    #[test]
    fn ordinary_styles_show() {
        for style in [
            "",
            "color:red",
            "display:block",
            "display: inline-flex",
            "font-size:12px",
            "font-size: small",
            "opacity: 0.9",
            "width:0",
            "overflow:hidden",
            "height:200px; overflow:hidden",
            "margin-left: 20px",
            "left: 50%",
            "transform: translateX(10px) scale(1.5)",
            "color: rgba(0,0,0,0.8)",
            "color:#000;background:#fff",
            "background: url(a.png)",
            "filter: opacity(0.5)",
            "transform: matrix(0, 1, -1, 0, 0, 0)",
        ] {
            assert!(!hides(style), "{style}");
        }
    }
}
