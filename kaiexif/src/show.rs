//! Display strings for the Photos info panel, formatted from what the reader
//! parsed: nothing here reads a file or parses a tag. All the arithmetic is
//! integer, so a string is the same on every machine, and every function is
//! total: a value that cannot be shown (a zero denominator, a latitude past
//! 90) is `None`, never a made-up string and never a panic.
//!
//! - Exposure: `1/250 s`, `0.3 s`, `1 s`, `2.5 s`, `30 s`.
//! - Aperture: `f/2.8`, `f/8`. Focal length: `35 mm`, `4.2 mm (26 mm
//!   equivalent)` when the 35 mm equivalent is given (it is a tag
//!   [`Exif`] does not carry, so the caller passes it). `ISO 400`.
//! - The date as `2024-03-10 14:05:09`, with its UTC offset as `+01:00`
//!   when there is one.
//! - GPS as `51°30′26″ N, 0°7′39″ W` and as decimals `51.507222, -0.127500`,
//!   the altitude in metres, `120 m` or `-12.5 m`.

use crate::{DateTime, Exif, Gps, Rational};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// `num / den` to `places` decimals, rounded half up, trailing zeros (and a
/// bare point) cut. `den` must not be 0.
fn decimal(num: u128, den: u128, places: u32) -> String {
    let scale = 10u128.pow(places);
    let scaled = (num * scale * 2 + den) / (2 * den);
    let (int, frac) = (scaled / scale, scaled % scale);
    if frac == 0 {
        return format!("{int}");
    }
    let mut f = format!("{frac:0width$}", width = places as usize);
    while f.ends_with('0') {
        f.pop();
    }
    format!("{int}.{f}")
}

/// The exposure time: `1/250 s` for a fast one, a decimal for a long one
/// (`0.4 s`, `2.5 s`), whole seconds as `30 s`. None for a zero denominator.
pub fn exposure_time(t: Rational) -> Option<String> {
    if t.den == 0 {
        return None;
    }
    let (n, d) = (u128::from(t.num), u128::from(t.den));
    if n == 0 {
        return Some("0 s".into());
    }
    if n >= d {
        return Some(format!("{} s", decimal(n, d, 2)));
    }
    // Under a second: one over a whole number when it is one (1/250, 1/3),
    // else a decimal from a quarter of a second up (0.4 s), else one over the
    // nearest whole number (13/100 is 1/8).
    if d % n == 0 {
        return Some(format!("1/{} s", d / n));
    }
    if n * 4 >= d {
        return Some(format!("{} s", decimal(n, d, 2)));
    }
    Some(format!("1/{} s", (d * 2 + n) / (2 * n)))
}

/// The aperture: `f/2.8`, `f/8`. None for a zero denominator or 0.
pub fn f_number(f: Rational) -> Option<String> {
    if f.den == 0 || f.num == 0 {
        return None;
    }
    Some(format!(
        "f/{}",
        decimal(u128::from(f.num), u128::from(f.den), 1)
    ))
}

/// The focal length in millimetres, with the 35 mm equivalent after it when
/// there is one (0 is none). None for a zero denominator or 0.
pub fn focal_length(f: Rational, equivalent_35mm: Option<u32>) -> Option<String> {
    if f.den == 0 || f.num == 0 {
        return None;
    }
    let mm = decimal(u128::from(f.num), u128::from(f.den), 1);
    Some(match equivalent_35mm.filter(|&e| e > 0) {
        Some(e) => format!("{mm} mm ({e} mm equivalent)"),
        None => format!("{mm} mm"),
    })
}

/// `ISO 400`.
pub fn iso(n: u32) -> String {
    format!("ISO {n}")
}

/// A UTC offset in minutes as `+01:00`, `-03:30`, `+00:00`.
pub fn offset(minutes: i16) -> String {
    let m = i32::from(minutes).unsigned_abs();
    let sign = if minutes < 0 { '-' } else { '+' };
    format!("{sign}{:02}:{:02}", m / 60, m % 60)
}

/// The date as `2024-03-10 14:05:09`, then ` +01:00` if the offset is known.
pub fn date_time(dt: DateTime, offset_minutes: Option<i16>) -> String {
    let base = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second
    );
    match offset_minutes {
        Some(o) => format!("{base} {}", offset(o)),
        None => base,
    }
}

/// An angle in millionths of a degree as `51°30′26″` (seconds rounded to the
/// nearest, carried into the minute and the degree).
fn dms(micro: u64) -> String {
    let secs = (micro * 3600 + 500_000) / 1_000_000;
    format!("{}°{}′{}″", secs / 3600, secs % 3600 / 60, secs % 60)
}

/// A latitude in millionths of a degree, north positive: `51°30′26″ N`. None
/// past 90 degrees. 0 is `0°0′0″ N`.
pub fn latitude(micro: i32) -> Option<String> {
    let a = i64::from(micro).unsigned_abs();
    (a <= 90_000_000).then(|| format!("{} {}", dms(a), if micro < 0 { 'S' } else { 'N' }))
}

/// A longitude in millionths of a degree, east positive: `0°7′39″ W`. None
/// past 180 degrees. 0 is `0°0′0″ E`.
pub fn longitude(micro: i32) -> Option<String> {
    let a = i64::from(micro).unsigned_abs();
    (a <= 180_000_000).then(|| format!("{} {}", dms(a), if micro < 0 { 'W' } else { 'E' }))
}

/// Millionths of a degree as a signed decimal with six places: `-0.127500`.
fn micro_decimal(micro: i32) -> String {
    let a = i64::from(micro).unsigned_abs();
    let sign = if micro < 0 { "-" } else { "" };
    format!("{sign}{}.{:06}", a / 1_000_000, a % 1_000_000)
}

/// `51°30′26″ N, 0°7′39″ W`: None unless both are there and in range.
pub fn coordinates(g: &Gps) -> Option<String> {
    Some(format!(
        "{}, {}",
        latitude(g.latitude_micro?)?,
        longitude(g.longitude_micro?)?
    ))
}

/// `51.507222, -0.127500`: the same place as signed decimals.
pub fn coordinates_decimal(g: &Gps) -> Option<String> {
    let (lat, lon) = (g.latitude_micro?, g.longitude_micro?);
    (i64::from(lat).abs() <= 90_000_000 && i64::from(lon).abs() <= 180_000_000)
        .then(|| format!("{}, {}", micro_decimal(lat), micro_decimal(lon)))
}

/// The altitude in metres from thousandths, to a tenth: `120 m`, `-12.5 m`.
pub fn altitude(milli: i64) -> String {
    let body = decimal(i128::from(milli).unsigned_abs(), 1000, 1);
    // Under half a tenth below is a zero, with no sign.
    if milli < 0 && body != "0" {
        format!("-{body} m")
    } else {
        format!("{body} m")
    }
}

/// `4032 × 3024`.
pub fn dimensions(x: u32, y: u32) -> String {
    format!("{x} × {y}")
}

/// The camera: make and model, the make left out when the model starts with
/// it (`Canon` and `Canon EOS R5` is `Canon EOS R5`).
pub fn camera(make: Option<&str>, model: Option<&str>) -> Option<String> {
    let make = make.map(str::trim).filter(|s| !s.is_empty());
    let model = model.map(str::trim).filter(|s| !s.is_empty());
    match (make, model) {
        (Some(a), Some(b)) => {
            let starts = b.len() >= a.len()
                && b.is_char_boundary(a.len())
                && b[..a.len()].eq_ignore_ascii_case(a);
            Some(if starts { b.into() } else { format!("{a} {b}") })
        }
        (Some(s), None) | (None, Some(s)) => Some(s.into()),
        (None, None) => None,
    }
}

/// One line of the info panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub label: &'static str,
    pub value: String,
}

/// The panel for `exif`, in the order it is shown, leaving out what is missing
/// or cannot be shown: Camera, Taken, Size, Exposure, Aperture, ISO, Focal
/// length, Location, Coordinates, Altitude. `equivalent_35mm` is the 35 mm
/// focal length tag, which the caller reads.
pub fn panel(exif: &Exif, equivalent_35mm: Option<u32>) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut put = |label, value: Option<String>| {
        if let Some(value) = value {
            rows.push(Row { label, value });
        }
    };
    put(
        "Camera",
        camera(exif.make.as_deref(), exif.model.as_deref()),
    );
    put(
        "Taken",
        exif.date_time_original
            .map(|d| date_time(d, exif.offset_minutes)),
    );
    put(
        "Size",
        exif.pixel_x
            .zip(exif.pixel_y)
            .map(|(x, y)| dimensions(x, y)),
    );
    put("Exposure", exif.exposure.time.and_then(exposure_time));
    put("Aperture", exif.exposure.f_number.and_then(f_number));
    put("ISO", exif.exposure.iso.map(iso));
    put(
        "Focal length",
        exif.exposure
            .focal_length
            .and_then(|f| focal_length(f, equivalent_35mm)),
    );
    if let Some(g) = &exif.gps {
        put("Location", coordinates(g));
        put("Coordinates", coordinates_decimal(g));
        put("Altitude", g.altitude_milli.map(altitude));
    }
    rows
}
