//! `RRULE` (RFC 5545 3.3.10): parsed, and the days of each period of a rule
//! worked out, one period at a time, so the caller can stop at the end of the
//! window it was asked for, at `COUNT`, at `UNTIL`, or at its limits.

use crate::Error;
use crate::when::{self, When};
use alloc::vec::Vec;
use tzcore::civil::{civil_from_days, days_from_civil, month_days, weekday};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// A recurrence rule of the kinds this reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub freq: Freq,
    pub interval: u32,
    pub count: Option<u32>,
    pub until: Option<When>,
    pub by_month: Vec<u8>,
    /// 1 to 31, or -1 (the last day) to -31.
    pub by_month_day: Vec<i8>,
    /// An optional ordinal (-53 to 53) and a weekday, 0 for Sunday to 6.
    pub by_day: Vec<(Option<i8>, u8)>,
    pub by_set_pos: Vec<i16>,
    /// The day a week starts on, 0 for Sunday: Monday unless said.
    pub wkst: u8,
}

/// Longest `INTERVAL`: past it the rule is no more than its first instance.
const MAX_INTERVAL: u32 = 1 << 20;

fn weekday_code(s: &str) -> Option<u8> {
    Some(match s {
        "SU" => 0,
        "MO" => 1,
        "TU" => 2,
        "WE" => 3,
        "TH" => 4,
        "FR" => 5,
        "SA" => 6,
        _ => return None,
    })
}

fn numbers<T: core::str::FromStr>(v: &str, line: usize) -> Result<Vec<T>, Error> {
    v.split(',')
        .map(|n| {
            n.strip_prefix('+')
                .unwrap_or(n)
                .parse()
                .map_err(|_| Error::Bad {
                    line,
                    why: "a number in an RRULE that is not one",
                })
        })
        .collect()
}

/// `value` as a rule: `Ok(Err(why))` for a rule this does not read (the event
/// then shows once), and `Err` for one that is malformed. `tzid` is the zone
/// of the event's start, for an `UNTIL` with a clock and no `Z`.
pub fn parse(
    value: &str,
    tzid: Option<&str>,
    line: usize,
) -> Result<Result<Rule, &'static str>, Error> {
    let bad = |why| Error::Bad { line, why };
    let mut rule = Rule {
        freq: Freq::Daily,
        interval: 1,
        count: None,
        until: None,
        by_month: Vec::new(),
        by_month_day: Vec::new(),
        by_day: Vec::new(),
        by_set_pos: Vec::new(),
        wkst: 1,
    };
    let (mut freq, mut unsupported) = (false, None);
    let mut seen: Vec<&str> = Vec::new();
    for part in value.split(';').filter(|p| !p.is_empty()) {
        let (name, v) = part.split_once('=').ok_or(bad("an RRULE part with no ="))?;
        if seen.contains(&name) {
            return Err(bad("an RRULE part given twice"));
        }
        seen.push(name);
        match name {
            "FREQ" => {
                freq = true;
                rule.freq = match v {
                    "DAILY" => Freq::Daily,
                    "WEEKLY" => Freq::Weekly,
                    "MONTHLY" => Freq::Monthly,
                    "YEARLY" => Freq::Yearly,
                    "SECONDLY" | "MINUTELY" | "HOURLY" => {
                        unsupported = Some("a repeat by the hour or less");
                        Freq::Daily
                    }
                    _ => return Err(bad("an RRULE FREQ that is not one")),
                };
            }
            "INTERVAL" => {
                rule.interval = v
                    .parse()
                    .map_err(|_| bad("an INTERVAL that is not a number"))?;
                if rule.interval == 0 || rule.interval > MAX_INTERVAL {
                    return Err(bad("an INTERVAL out of range"));
                }
            }
            "COUNT" => {
                let n: u32 = v.parse().map_err(|_| bad("a COUNT that is not a number"))?;
                if n == 0 {
                    return Err(bad("a COUNT of none"));
                }
                rule.count = Some(n);
            }
            "UNTIL" => {
                rule.until = Some(when::value(v, v.len() == 8, tzid, line)?);
            }
            "BYMONTH" => {
                rule.by_month = numbers(v, line)?;
                if rule.by_month.iter().any(|m| !(1..=12).contains(m)) {
                    return Err(bad("a BYMONTH out of range"));
                }
            }
            "BYMONTHDAY" => {
                rule.by_month_day = numbers(v, line)?;
                if rule
                    .by_month_day
                    .iter()
                    .any(|d| *d == 0 || !(-31..=31).contains(d))
                {
                    return Err(bad("a BYMONTHDAY out of range"));
                }
            }
            "BYSETPOS" => {
                rule.by_set_pos = numbers(v, line)?;
                if rule
                    .by_set_pos
                    .iter()
                    .any(|p| *p == 0 || !(-366..=366).contains(p))
                {
                    return Err(bad("a BYSETPOS out of range"));
                }
            }
            "BYDAY" => {
                for d in v.split(',') {
                    let at = d
                        .len()
                        .checked_sub(2)
                        .ok_or(bad("a BYDAY that is not one"))?;
                    let code = d
                        .get(at..)
                        .and_then(weekday_code)
                        .ok_or(bad("a BYDAY that is not one"))?;
                    let ord = match &d[..at] {
                        "" => None,
                        n => {
                            let n: i8 = n
                                .strip_prefix('+')
                                .unwrap_or(n)
                                .parse()
                                .map_err(|_| bad("a BYDAY ordinal that is not one"))?;
                            if n == 0 || !(-53..=53).contains(&n) {
                                return Err(bad("a BYDAY ordinal out of range"));
                            }
                            Some(n)
                        }
                    };
                    rule.by_day.push((ord, code));
                }
            }
            "WKST" => rule.wkst = weekday_code(v).ok_or(bad("a WKST that is not a day"))?,
            "BYYEARDAY" | "BYWEEKNO" | "BYHOUR" | "BYMINUTE" | "BYSECOND" => {
                unsupported = Some("a repeat by year day, week number or clock")
            }
            _ => unsupported = Some("an RRULE part this does not read"),
        }
    }
    if !freq {
        return Err(bad("an RRULE with no FREQ"));
    }
    if rule.count.is_some() && rule.until.is_some() {
        return Err(bad("an RRULE with both COUNT and UNTIL"));
    }
    Ok(match unsupported {
        Some(why) => Err(why),
        None => Ok(rule),
    })
}

/// One period of a rule: its first day, and the days in it, ascending.
pub struct Period {
    /// Days from the epoch of the period's first day, for the caller to know
    /// when the window is behind it.
    pub first: i64,
    pub days: Vec<i64>,
}

fn week_start(days: i64, wkst: u8) -> i64 {
    days - i64::from((weekday(days) + 7 - wkst) % 7)
}

/// The days of month `m` of `y` the rule picks; `default` is the day of the
/// month the start had, taken when the rule names none.
fn month_set(rule: &Rule, y: i32, m: u8, default: Option<u8>) -> Vec<u8> {
    let n = month_days(y, m);
    let by_md: Vec<u8> = rule
        .by_month_day
        .iter()
        .filter_map(|&d| match d > 0 {
            true => Some(d as u8),
            false => (i16::from(n) + 1 + i16::from(d)).try_into().ok(),
        })
        .filter(|&d| (1..=n).contains(&d))
        .collect();
    let first = weekday(days_from_civil(y, m, 1));
    let by_wd: Vec<u8> = rule
        .by_day
        .iter()
        .flat_map(|&(ord, wd)| {
            let on: Vec<u8> = (1..=n).filter(|&d| (first + d - 1) % 7 == wd).collect();
            match ord {
                None => on,
                Some(o) if o > 0 => on.get(o as usize - 1).copied().into_iter().collect(),
                Some(o) => on
                    .len()
                    .checked_sub(o.unsigned_abs() as usize)
                    .and_then(|i| on.get(i).copied())
                    .into_iter()
                    .collect(),
            }
        })
        .collect();
    let mut days: Vec<u8> = match (rule.by_month_day.is_empty(), rule.by_day.is_empty()) {
        (false, false) => by_md.into_iter().filter(|d| by_wd.contains(d)).collect(),
        (false, true) => by_md,
        (true, false) => by_wd,
        (true, true) => default.filter(|&d| d <= n).into_iter().collect(),
    };
    days.sort_unstable();
    days.dedup();
    days
}

/// Every day of year `y` that the rule's `BYDAY` names (with an ordinal, the
/// n-th such weekday of the year).
fn year_set(rule: &Rule, y: i32) -> Vec<i64> {
    let jan1 = days_from_civil(y, 1, 1);
    let len = days_from_civil(y + 1, 1, 1) - jan1;
    let mut days = Vec::new();
    for &(ord, wd) in &rule.by_day {
        let on: Vec<i64> = (0..len).filter(|d| weekday(jan1 + d) == wd).collect();
        match ord {
            None => days.extend(on),
            Some(o) if o > 0 => days.extend(on.get(o as usize - 1)),
            Some(o) => days.extend(
                on.len()
                    .checked_sub(o.unsigned_abs() as usize)
                    .and_then(|i| on.get(i)),
            ),
        }
    }
    days.into_iter().map(|d| jan1 + d).collect()
}

fn pick_positions(rule: &Rule, mut days: Vec<i64>) -> Vec<i64> {
    days.sort_unstable();
    days.dedup();
    if rule.by_set_pos.is_empty() {
        return days;
    }
    let n = days.len() as i64;
    let mut picked: Vec<i64> = rule
        .by_set_pos
        .iter()
        .filter_map(|&p| {
            let at = match p > 0 {
                true => i64::from(p) - 1,
                false => n + i64::from(p),
            };
            usize::try_from(at)
                .ok()
                .and_then(|at| days.get(at).copied())
        })
        .collect();
    picked.sort_unstable();
    picked.dedup();
    picked
}

/// Period `k` (from 0) of `rule` for a start on `start` days from the epoch.
/// `None` when the period's date is past what the calendar here can write.
pub fn period(rule: &Rule, start: i64, k: u64) -> Option<Period> {
    let step = i64::from(rule.interval).checked_mul(i64::try_from(k).ok()?)?;
    let (sy, sm, sd) = civil_from_days(start);
    let by_month_ok = |days: i64| {
        let (_, m, _) = civil_from_days(days);
        rule.by_month.is_empty() || rule.by_month.contains(&m)
    };
    let by_md_ok = |days: i64| {
        let (y, m, d) = civil_from_days(days);
        let n = i16::from(month_days(y, m));
        rule.by_month_day.is_empty()
            || rule.by_month_day.iter().any(|&b| {
                i16::from(d)
                    == if b > 0 {
                        i16::from(b)
                    } else {
                        n + 1 + i16::from(b)
                    }
            })
    };
    match rule.freq {
        Freq::Daily => {
            let day = start.checked_add(step)?;
            let wd_ok =
                rule.by_day.is_empty() || rule.by_day.iter().any(|&(_, wd)| wd == weekday(day));
            let days = (by_month_ok(day) && by_md_ok(day) && wd_ok)
                .then_some(day)
                .into_iter()
                .collect();
            Some(Period {
                first: day,
                days: pick_positions(rule, days),
            })
        }
        Freq::Weekly => {
            let first = week_start(start, rule.wkst).checked_add(step.checked_mul(7)?)?;
            let days = (first..first + 7)
                .filter(|&d| match rule.by_day.is_empty() {
                    true => weekday(d) == weekday(start),
                    false => rule.by_day.iter().any(|&(_, wd)| wd == weekday(d)),
                })
                .filter(|&d| by_month_ok(d) && by_md_ok(d))
                .collect();
            Some(Period {
                first,
                days: pick_positions(rule, days),
            })
        }
        Freq::Monthly => {
            let months = i64::from(sy) * 12 + i64::from(sm) - 1 + step;
            let y = i32::try_from(months.div_euclid(12)).ok()?;
            let m = months.rem_euclid(12) as u8 + 1;
            if !(-100_000..=100_000).contains(&y) {
                return None;
            }
            let first = days_from_civil(y, m, 1);
            let days = match by_month_ok(first) {
                true => month_set(rule, y, m, Some(sd))
                    .into_iter()
                    .map(|d| days_from_civil(y, m, d))
                    .collect(),
                false => Vec::new(),
            };
            Some(Period {
                first,
                days: pick_positions(rule, days),
            })
        }
        Freq::Yearly => {
            let y = i32::try_from(i64::from(sy).checked_add(step)?).ok()?;
            if !(-100_000..=100_000).contains(&y) {
                return None;
            }
            let first = days_from_civil(y, 1, 1);
            let days: Vec<i64> = if !rule.by_month.is_empty() {
                let plain = rule.by_month_day.is_empty() && rule.by_day.is_empty();
                rule.by_month
                    .iter()
                    .flat_map(|&m| {
                        month_set(rule, y, m, plain.then_some(sd))
                            .into_iter()
                            .map(move |d| days_from_civil(y, m, d))
                    })
                    .collect()
            } else if !rule.by_month_day.is_empty() {
                (1..=12u8)
                    .flat_map(|m| {
                        month_set(rule, y, m, None)
                            .into_iter()
                            .map(move |d| days_from_civil(y, m, d))
                    })
                    .collect()
            } else if !rule.by_day.is_empty() {
                year_set(rule, y)
            } else {
                month_set(rule, y, sm, Some(sd))
                    .into_iter()
                    .map(|d| days_from_civil(y, sm, d))
                    .collect()
            };
            Some(Period {
                first,
                days: pick_positions(rule, days),
            })
        }
    }
}
