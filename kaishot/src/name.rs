//! "Screenshot YYYY-MM-DD HHMMSS.png" from the caller's clock.

use crate::Error;

/// Days from 1970-01-01 to a civil date's year, month, day (proleptic
/// Gregorian), the inverse of Hinnant's `days_from_civil`.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// The base name for `utc_secs` shown in the zone `offset_min` minutes east of
/// UTC. Refused: an offset of a day or more either way, and a local time before
/// 1970 or past year 9999.
pub fn file_name(utc_secs: i64, offset_min: i32) -> Result<String, Error> {
    if offset_min.unsigned_abs() >= 24 * 60 {
        return Err(Error::Time);
    }
    let local = utc_secs
        .checked_add(i64::from(offset_min) * 60)
        .filter(|t| *t >= 0)
        .ok_or(Error::Time)?;
    let (y, m, d) = civil(local.div_euclid(86_400));
    if y > 9999 {
        return Err(Error::Time);
    }
    let s = local.rem_euclid(86_400);
    Ok(format!(
        "Screenshot {y:04}-{m:02}-{d:02} {:02}{:02}{:02}.png",
        s / 3600,
        s / 60 % 60,
        s % 60
    ))
}

/// The first of the name, then " (2)" to " (99)" before the `.png`, that
/// `taken` says is free. `taken` is asked at most 99 times; all 99 taken is
/// [`Error::Taken`].
pub fn free_name(
    utc_secs: i64,
    offset_min: i32,
    mut taken: impl FnMut(&str) -> bool,
) -> Result<String, Error> {
    let base = file_name(utc_secs, offset_min)?;
    if !taken(&base) {
        return Ok(base);
    }
    let stem = base.strip_suffix(".png").unwrap_or(&base);
    for n in 2..=99 {
        let name = format!("{stem} ({n}).png");
        if !taken(&name) {
            return Ok(name);
        }
    }
    Err(Error::Taken)
}
