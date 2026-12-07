//! iCalendar (RFC 5545): the events of a `.ics` file, and their instances over
//! a window, with `RRULE`, `RDATE`, `EXDATE` and `RECURRENCE-ID` applied.

use crate::lines::{self, Prop};
use crate::rrule::{self, Rule};
use crate::when::{self, When, Zones, resolve};
use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;
use tzcore::DateTime;
use tzcore::civil::{DAY, civil_from_days, days_from_civil};

/// How long an event lasts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// Nothing said: a day for an all-day event, no time for a timed one.
    None,
    /// `DTEND`.
    At(When),
    /// `DURATION`: whole days (nominal) and seconds.
    Duration { days: i64, secs: i64 },
}

/// One `VEVENT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    /// The line its `BEGIN:VEVENT` is on.
    pub line: usize,
    pub uid: String,
    pub summary: String,
    pub description: String,
    pub location: String,
    pub start: When,
    pub end: End,
    pub rule: Option<Rule>,
    /// Why its `RRULE` is not read, when it is not: the event then shows its
    /// first occurrence (and `RDATE`s) only.
    pub unsupported: Option<&'static str>,
    pub rdates: Vec<When>,
    pub exdates: Vec<When>,
    /// This event stands in for one instance of the series `uid` names.
    pub recurrence_id: Option<When>,
}

/// A parsed `.ics` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Calendar {
    pub name: Option<String>,
    pub events: Vec<Event>,
}

/// The span of time asked about, UTC seconds from the epoch: `from` up to
/// but not including `to`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    pub from: i64,
    pub to: i64,
}

/// One occurrence of an event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instance {
    /// An index into [`Calendar::events`].
    pub event: usize,
    /// UTC seconds from the epoch.
    pub start: i64,
    pub end: i64,
    pub all_day: bool,
}

/// What [`Calendar::expand`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expansion {
    /// Ascending by start.
    pub instances: Vec<Instance>,
    /// Events left out for something about that event alone (an unknown
    /// zone), by index.
    pub skipped: Vec<(usize, Error)>,
}

impl Calendar {
    /// Reads a `.ics` file.
    pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Calendar, Error> {
        let text = lines::text(bytes, limits)?;
        let props = lines::read(&text, limits)?;
        let mut stack: Vec<&str> = Vec::new();
        let mut calendar = Calendar {
            name: None,
            events: Vec::new(),
        };
        let mut seen_calendar = false;
        let mut current: Option<(usize, Vec<&Prop>)> = None;
        for prop in &props {
            match prop.name.as_str() {
                "BEGIN" => {
                    if stack.len() == limits.max_depth {
                        return Err(Error::TooDeep { line: prop.line });
                    }
                    let name = prop.value.as_str();
                    if stack.is_empty() && !name.eq_ignore_ascii_case("VCALENDAR") {
                        return Err(Error::Bad {
                            line: prop.line,
                            why: "a file that is not a VCALENDAR",
                        });
                    }
                    seen_calendar = true;
                    if stack.len() == 1 && name.eq_ignore_ascii_case("VEVENT") {
                        if calendar.events.len() + usize::from(current.is_some())
                            == limits.max_items
                        {
                            return Err(Error::TooMany {
                                what: "events",
                                max: limits.max_items,
                            });
                        }
                        current = Some((prop.line, Vec::new()));
                    }
                    stack.push(name);
                }
                "END" => {
                    let top = stack.pop();
                    if !top.is_some_and(|t| t.eq_ignore_ascii_case(&prop.value)) {
                        return Err(Error::Unbalanced { line: prop.line });
                    }
                    if stack.len() == 1
                        && prop.value.eq_ignore_ascii_case("VEVENT")
                        && let Some((line, props)) = current.take()
                    {
                        calendar.events.push(event(line, &props)?);
                    }
                }
                _ if stack.is_empty() => {
                    return Err(Error::Bad {
                        line: prop.line,
                        why: "a line outside any VCALENDAR",
                    });
                }
                "X-WR-CALNAME" if stack.len() == 1 => calendar.name = Some(prop.text()?),
                _ if stack.len() == 2 => {
                    if let Some((_, props)) = current.as_mut() {
                        props.push(prop);
                    }
                }
                _ => {}
            }
        }
        if !stack.is_empty() {
            return Err(Error::Unbalanced {
                line: props.last().map_or(1, |p| p.line),
            });
        }
        if !seen_calendar {
            return Err(Error::Bad {
                line: 1,
                why: "no VCALENDAR",
            });
        }
        Ok(calendar)
    }

    /// The instances of every event that touch `window`.
    pub fn expand(
        &self,
        window: Window,
        zones: &dyn Zones,
        limits: &Limits,
    ) -> Result<Expansion, Error> {
        let mut out = Expansion {
            instances: Vec::new(),
            skipped: Vec::new(),
        };
        if window.to <= window.from {
            return Ok(out);
        }
        // The instances a `RECURRENCE-ID` event stands in for.
        let replaced: Vec<(&str, i64)> = self
            .events
            .iter()
            .filter_map(|e| Some((e.uid.as_str(), e.recurrence_id.as_ref()?.utc(zones).ok()?)))
            .collect();
        for (i, event) in self.events.iter().enumerate() {
            match instances(i, event, window, zones, limits, &replaced) {
                Ok(found) => {
                    if out.instances.len() + found.len() > limits.max_instances {
                        return Err(Error::TooMany {
                            what: "instances",
                            max: limits.max_instances,
                        });
                    }
                    out.instances.extend(found);
                }
                Err(e @ Error::UnknownZone(_)) => out.skipped.push((i, e)),
                Err(e) => return Err(e),
            }
        }
        out.instances.sort_by_key(|n| (n.start, n.event));
        Ok(out)
    }
}

fn one<'a>(props: &[&'a Prop], name: &str) -> Option<&'a Prop> {
    props.iter().find(|p| p.name == name).copied()
}

fn text_of(props: &[&Prop], name: &str) -> Result<String, Error> {
    Ok(match one(props, name) {
        Some(p) => p.text()?,
        None => String::new(),
    })
}

fn when_of(p: &Prop) -> Result<When, Error> {
    let date = p.param("VALUE") == Some("DATE");
    when::value(p.value.trim(), date, p.param("TZID"), p.line)
}

/// A comma-separated list of dates or times (`RDATE`, `EXDATE`); a period
/// (`start/end`) is not read.
fn when_list(props: &[&Prop], name: &str) -> Result<Vec<When>, Error> {
    let mut out = Vec::new();
    for p in props.iter().filter(|p| p.name == name) {
        let date = p.param("VALUE") == Some("DATE");
        for v in p.value.split(',').filter(|v| !v.is_empty()) {
            if v.contains('/') {
                continue;
            }
            out.push(when::value(v.trim(), date, p.param("TZID"), p.line)?);
        }
    }
    Ok(out)
}

fn event(line: usize, props: &[&Prop]) -> Result<Event, Error> {
    let start = one(props, "DTSTART").ok_or(Error::Bad {
        line,
        why: "an event with no DTSTART",
    })?;
    let tzid = start.param("TZID");
    let (rule, unsupported) = match one(props, "RRULE") {
        Some(p) => match rrule::parse(p.value.trim(), tzid, p.line)? {
            Ok(rule) => (Some(rule), None),
            Err(why) => (None, Some(why)),
        },
        None => (None, None),
    };
    let end = match (one(props, "DTEND"), one(props, "DURATION")) {
        (Some(p), _) => End::At(when_of(p)?),
        (None, Some(p)) => {
            let (days, secs) = when::duration(p.value.trim(), p.line)?;
            End::Duration { days, secs }
        }
        (None, None) => End::None,
    };
    Ok(Event {
        line,
        uid: text_of(props, "UID")?,
        summary: text_of(props, "SUMMARY")?,
        description: text_of(props, "DESCRIPTION")?,
        location: text_of(props, "LOCATION")?,
        start: when_of(start)?,
        end,
        rule,
        unsupported,
        rdates: when_list(props, "RDATE")?,
        exdates: when_list(props, "EXDATE")?,
        recurrence_id: one(props, "RECURRENCE-ID").map(when_of).transpose()?,
    })
}

/// How long one instance lasts: whole days (nominal) and seconds.
fn length(event: &Event, zones: &dyn Zones) -> Result<(i64, i64), Error> {
    let all_day = event.start.all_day();
    Ok(match &event.end {
        End::Duration { days, secs } => (*days, *secs),
        End::None if all_day => (1, 0),
        End::None => (0, 0),
        End::At(end) if all_day && end.all_day() => (
            (end.wall().seconds() - event.start.wall().seconds()).div_euclid(DAY),
            0,
        ),
        End::At(end) => (0, end.utc(zones)? - event.start.utc(zones)?),
    })
}

fn instances(
    index: usize,
    event: &Event,
    window: Window,
    zones: &dyn Zones,
    limits: &Limits,
    replaced: &[(&str, i64)],
) -> Result<Vec<Instance>, Error> {
    let tz = event.start.tz();
    let all_day = event.start.all_day();
    let (days, secs) = length(event, zones)?;
    let start_wall = event.start.wall();
    let clock = (start_wall.hour, start_wall.minute, start_wall.second);
    let exdates: Vec<i64> = event
        .exdates
        .iter()
        .map(|w| w.utc(zones))
        .collect::<Result<_, _>>()?;
    let make = |wall: DateTime| -> Result<Instance, Error> {
        let start = resolve(&tz, wall, zones)?;
        let end = resolve(&tz, when::plus_days(wall, days), zones)? + secs;
        Ok(Instance {
            event: index,
            start,
            end,
            all_day,
        })
    };
    let touches =
        |n: &Instance| n.start < window.to && (n.end > window.from || n.start >= window.from);
    let mut found: Vec<Instance> = Vec::new();
    let keep = |n: Instance, found: &mut Vec<Instance>| -> Result<(), Error> {
        let standing_in =
            event.recurrence_id.is_none() && replaced.contains(&(event.uid.as_str(), n.start));
        if touches(&n) && !exdates.contains(&n.start) && !standing_in {
            found.push(n);
            if found.len() > limits.max_instances {
                return Err(Error::TooMany {
                    what: "instances",
                    max: limits.max_instances,
                });
            }
        }
        Ok(())
    };
    match (&event.rule, event.recurrence_id.is_some()) {
        (Some(rule), false) => {
            let until = match &rule.until {
                Some(When::Date(d)) => Some(resolve(&tz, d.at(23, 59, 59), zones)?),
                Some(w) => Some(w.utc(zones)?),
                None => None,
            };
            let start_days = days_from_civil(start_wall.year, start_wall.month, start_wall.day);
            let last_day = window.to.div_euclid(DAY) + 2;
            let mut count = 0u32;
            'periods: for k in 0..limits.max_periods as u64 + 1 {
                if k == limits.max_periods as u64 {
                    return Err(Error::Endless {
                        uid: event.uid.clone(),
                    });
                }
                let Some(period) = rrule::period(rule, start_days, k) else {
                    break;
                };
                if period.first > last_day {
                    break;
                }
                for day in period.days.into_iter().filter(|&d| d >= start_days) {
                    let (y, m, d) = civil_from_days(day);
                    let wall = DateTime::date(y, m, d).at(clock.0, clock.1, clock.2);
                    let n = make(wall)?;
                    if until.is_some_and(|u| n.start > u) {
                        break 'periods;
                    }
                    count += 1;
                    if rule.count.is_some_and(|c| count > c) {
                        break 'periods;
                    }
                    if n.start >= window.to + 2 * DAY {
                        break 'periods;
                    }
                    keep(n, &mut found)?;
                }
            }
        }
        _ => keep(make(start_wall)?, &mut found)?,
    }
    if event.recurrence_id.is_none() {
        for rdate in &event.rdates {
            let mut wall = rdate.wall();
            if all_day != rdate.all_day() {
                wall =
                    DateTime::date(wall.year, wall.month, wall.day).at(clock.0, clock.1, clock.2);
            }
            keep(make(wall)?, &mut found)?;
        }
    }
    Ok(found)
}
