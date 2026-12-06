//! Cue settings: `vertical`, `line`, `position`, `size`, `align`, `region`.
//! A setting that is not understood is ignored, as the spec has it, and the
//! rest are still read; the last of a repeated setting wins.

use alloc::string::String;

/// A percentage in thousandths of a percent: 50% is 50,000.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Percent(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vertical {
    /// Lines grow right to left.
    Rl,
    /// Lines grow left to right.
    Lr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Auto,
    /// A line number; negative counts from the bottom.
    Number(i32),
    Percent(Percent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineAlign {
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Position {
    Auto,
    At(Percent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PositionAlign {
    Auto,
    LineLeft,
    Center,
    LineRight,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    Center,
    End,
    Left,
    Right,
}

/// A cue's settings; `Default` is what the spec says a cue has with none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `None`: horizontal text.
    pub vertical: Option<Vertical>,
    pub line: Line,
    pub line_align: LineAlign,
    pub position: Position,
    pub position_align: PositionAlign,
    pub size: Percent,
    pub align: Align,
    pub region: Option<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            vertical: None,
            line: Line::Auto,
            line_align: LineAlign::Start,
            position: Position::Auto,
            position_align: PositionAlign::Auto,
            size: Percent(100_000),
            align: Align::Center,
            region: None,
        }
    }
}

/// `12%`, `0.5%`, `100%`: at most 100, digits kept to thousandths.
fn percent(v: &str) -> Option<Percent> {
    let body = v.strip_suffix('%')?;
    let (int, frac) = match body.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (body, None),
    };
    let all = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let significant = int.trim_start_matches('0');
    if int.is_empty() || significant.len() > 3 || !all(int) {
        return None;
    }
    let whole: u32 = if significant.is_empty() {
        0
    } else {
        significant.parse().ok()?
    };
    let mut milli = whole * 1000;
    if let Some(f) = frac {
        if f.is_empty() || !all(f) {
            return None;
        }
        let kept = f.bytes().take(3).enumerate();
        milli += kept
            .map(|(i, b)| (b - b'0') as u32 * [100, 10, 1][i])
            .sum::<u32>();
        // Anything past 100 is out, however far down the digit is.
        if whole == 100 && f.bytes().any(|b| b != b'0') {
            return None;
        }
    }
    (milli <= 100_000).then_some(Percent(milli))
}

fn number(v: &str) -> Option<i32> {
    let digits = v.strip_prefix('-').unwrap_or(v);
    if digits.is_empty() || digits.len() > 9 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse().ok()
}

pub(crate) fn parse(text: &str) -> Settings {
    let mut out = Settings::default();
    for token in text.split([' ', '\t', '\u{c}']).filter(|t| !t.is_empty()) {
        let Some((name, value)) = token.split_once(':') else {
            continue;
        };
        if value.is_empty() {
            continue;
        }
        let (main, align) = match value.split_once(',') {
            Some((m, a)) => (m, Some(a)),
            None => (value, None),
        };
        match name {
            "vertical" => match value {
                "rl" => out.vertical = Some(Vertical::Rl),
                "lr" => out.vertical = Some(Vertical::Lr),
                _ => {}
            },
            "line" => {
                let line = match percent(main) {
                    Some(p) => Some(Line::Percent(p)),
                    None => number(main).map(Line::Number),
                };
                let align = match align {
                    None => Some(out.line_align),
                    Some("start") => Some(LineAlign::Start),
                    Some("center") => Some(LineAlign::Center),
                    Some("end") => Some(LineAlign::End),
                    Some(_) => None,
                };
                if let (Some(line), Some(align)) = (line, align) {
                    (out.line, out.line_align) = (line, align);
                }
            }
            "position" => {
                let align = match align {
                    None => Some(out.position_align),
                    Some("line-left") => Some(PositionAlign::LineLeft),
                    Some("center") => Some(PositionAlign::Center),
                    Some("line-right") => Some(PositionAlign::LineRight),
                    Some(_) => None,
                };
                if let (Some(p), Some(align)) = (percent(main), align) {
                    (out.position, out.position_align) = (Position::At(p), align);
                }
            }
            "size" => {
                if let Some(p) = percent(value) {
                    out.size = p;
                }
            }
            "align" => {
                out.align = match value {
                    "start" => Align::Start,
                    "center" => Align::Center,
                    "end" => Align::End,
                    "left" => Align::Left,
                    "right" => Align::Right,
                    _ => out.align,
                };
            }
            "region" => out.region = Some(String::from(value)),
            _ => {}
        }
    }
    out
}
