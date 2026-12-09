//! Writing `.ics` and `.vcf` (RFC 5545 and RFC 6350), for export now and for
//! CalDAV and CardDAV `PUT` later.
//!
//! A [`Writer`] makes content lines: every name is checked as an iana token
//! (letters, digits and `-`), TEXT values are escaped, parameter values are
//! quoted when they hold `:`, `;` or `,`, and lines are folded at 75 octets,
//! never inside a UTF-8 sequence, each ended by CRLF. Nothing a caller gives
//! can start a line of its own: a line break in TEXT is written `\n`, and a
//! parameter value or a non-TEXT value with a control character in it (a
//! DQUOTE, too, for a parameter) is refused.
//!
//! The writer holds itself to the reader's [`Limits`]: no line past
//! `max_line`, no file past `max_bytes`, no more lines, events or cards, or
//! deeper nesting, than the reader takes. So whatever it writes, kaical reads
//! back, and a value too large (10 MB of description) is refused before it is
//! copied.
//!
//! [`ics`] and [`vcf`] write the reader's own [`Event`] and [`Contact`]. The
//! caller gives each event's `UID` (in the event) and the `DTSTAMP`; neither is
//! made up here.

use crate::Limits;
use crate::ical::{End, Event};
use crate::rrule::{Freq, Rule};
use crate::vcard::Contact;
use crate::when::When;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;
use tzcore::DateTime;
use tzcore::civil::month_days;

/// The octets of a folded line, CRLF aside (RFC 5545 3.1).
pub const FOLD: usize = 75;

/// A parameter: its name and its values (more than one is written with
/// commas between).
pub type Param<'a> = (&'a str, &'a [&'a str]);

/// Why a file could not be written. A [`Writer`] call that fails writes
/// nothing, so the writer is as it was before it; [`ics`], [`vcf`],
/// [`event`] and [`card`] give no file at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// A property, parameter or block name that is not an iana token, or a
    /// property called `BEGIN` or `END` (blocks are opened with
    /// [`Writer::begin`]).
    Name(String),
    /// A parameter value of `name` with a DQUOTE or a control character.
    Param(String),
    /// A control character in a value of `name` that is not TEXT, or one
    /// other than a tab or a line break in TEXT.
    Control(String),
    /// A line of `name` past [`Limits::max_line`] unfolded.
    TooLong(String),
    /// The file past [`Limits::max_bytes`].
    TooBig { max: usize },
    /// More than the reader takes of this: `what`.
    TooMany { what: &'static str, max: usize },
    /// Blocks nested past [`Limits::max_depth`].
    TooDeep,
    /// An `END` with no block open, a property outside every block, or a
    /// file finished with a block still open.
    Unbalanced,
    /// A value of `name` this can't write: a date out of range, an event with
    /// no UID, a vCard version other than 3 or 4.
    Bad { name: String, why: &'static str },
}

/// Whether `name` is an iana token or an x-name: letters, digits and `-`.
fn token(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// A control character as RFC 5545 counts them: C0 but the tab, and DEL.
fn control(c: char) -> bool {
    (c < ' ' && c != '\t') || c == '\x7f'
}

/// Content lines, folded and checked, into one file.
pub struct Writer {
    limits: Limits,
    out: String,
    /// The blocks open, outermost first.
    open: Vec<String>,
    lines: usize,
    items: usize,
    /// Writing a vCard 4.0 card: its TEXT has no `\;` escape outside
    /// compound values (RFC 6350 3.4).
    vcard4: bool,
}

impl Writer {
    pub fn new(limits: Limits) -> Self {
        Writer {
            limits,
            out: String::new(),
            open: Vec::new(),
            lines: 0,
            items: 0,
            vcard4: false,
        }
    }

    /// Opens a block: `BEGIN:name`.
    pub fn begin(&mut self, name: &str) -> Result<(), WriteError> {
        if !token(name) {
            return Err(WriteError::Name(name.into()));
        }
        if self.open.len() >= self.limits.max_depth {
            return Err(WriteError::TooDeep);
        }
        let item = name.eq_ignore_ascii_case("VEVENT") || name.eq_ignore_ascii_case("VCARD");
        if item && self.items >= self.limits.max_items {
            return Err(WriteError::TooMany {
                what: "events or cards",
                max: self.limits.max_items,
            });
        }
        self.emit("BEGIN", &[], name)?;
        self.items += usize::from(item);
        self.open.push(name.into());
        Ok(())
    }

    /// Closes the innermost block: `END:name`.
    pub fn end(&mut self) -> Result<(), WriteError> {
        let name = self.open.last().cloned().ok_or(WriteError::Unbalanced)?;
        self.emit("END", &[], &name)?;
        self.open.pop();
        Ok(())
    }

    /// A TEXT property: `\`, `;`, `,` and line breaks (CRLF, a lone CR or
    /// LF, each `\n`) escaped.
    pub fn text(
        &mut self,
        name: &str,
        params: &[Param<'_>],
        value: &str,
    ) -> Result<(), WriteError> {
        let escaped = self.escape(name, value, String::new(), !self.vcard4)?;
        self.property(name, params, &escaped)
    }

    /// A structured TEXT property (`N`, `ADR`, `ORG`): each part escaped as
    /// [`text`](Self::text) escapes it, `,` in a part too, joined by `sep`.
    pub fn texts(
        &mut self,
        name: &str,
        params: &[Param<'_>],
        parts: &[&str],
        sep: char,
    ) -> Result<(), WriteError> {
        if sep != ';' && sep != ',' {
            return Err(WriteError::Bad {
                name: name.into(),
                why: "a separator other than ; or ,",
            });
        }
        let mut escaped = String::new();
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                escaped.push(sep);
            }
            escaped = self.escape(name, part, escaped, true)?;
        }
        self.property(name, params, &escaped)
    }

    /// A property whose value is not TEXT (a date, a URI, a rule), written
    /// as given: it may hold no control character.
    pub fn raw(&mut self, name: &str, params: &[Param<'_>], value: &str) -> Result<(), WriteError> {
        if value.chars().any(control) {
            return Err(WriteError::Control(name.into()));
        }
        self.property(name, params, value)
    }

    /// The file, if every block is closed.
    pub fn finish(self) -> Result<String, WriteError> {
        if !self.open.is_empty() {
            return Err(WriteError::Unbalanced);
        }
        Ok(self.out)
    }

    /// `value` escaped as TEXT onto `out`, `;` too when `semicolon`. Its
    /// escaped length is counted first, without copying, so a value that
    /// can't fit is refused before any of it is copied, and one that can is
    /// copied once.
    fn escape(
        &self,
        name: &str,
        value: &str,
        mut out: String,
        semicolon: bool,
    ) -> Result<String, WriteError> {
        let max = self.limits.max_line;
        if out.len() + value.len() > max {
            return Err(WriteError::TooLong(name.into()));
        }
        let mut len = 0;
        let mut chars = value.chars().peekable();
        while let Some(c) = chars.next() {
            len += match c {
                '\\' | ',' | '\n' => 2,
                ';' if semicolon => 2,
                '\r' => {
                    chars.next_if_eq(&'\n');
                    2
                }
                c if control(c) => return Err(WriteError::Control(name.into())),
                c => c.len_utf8(),
            };
        }
        if out.len() + len > max {
            return Err(WriteError::TooLong(name.into()));
        }
        out.reserve_exact(len);
        let mut chars = value.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' | ',' => {
                    out.push('\\');
                    out.push(c);
                }
                ';' if semicolon => out.push_str("\\;"),
                '\r' => {
                    chars.next_if_eq(&'\n');
                    out.push_str("\\n");
                }
                '\n' => out.push_str("\\n"),
                c => out.push(c),
            }
        }
        Ok(out)
    }

    fn property(
        &mut self,
        name: &str,
        params: &[Param<'_>],
        value: &str,
    ) -> Result<(), WriteError> {
        if !token(name) || name.eq_ignore_ascii_case("BEGIN") || name.eq_ignore_ascii_case("END") {
            return Err(WriteError::Name(name.into()));
        }
        if self.open.is_empty() {
            return Err(WriteError::Unbalanced);
        }
        self.emit(name, params, value)
    }

    /// One content line, folded onto the file.
    fn emit(&mut self, name: &str, params: &[Param<'_>], value: &str) -> Result<(), WriteError> {
        let mut line = String::from(name);
        for (pname, values) in params {
            if !token(pname) {
                return Err(WriteError::Name((*pname).into()));
            }
            line.push(';');
            line.push_str(pname);
            line.push('=');
            for (i, v) in values.iter().enumerate() {
                // Checked before the value is scanned or copied, so a huge
                // parameter costs nothing.
                if line.len() + v.len() > self.limits.max_line {
                    return Err(WriteError::TooLong(name.into()));
                }
                if v.chars().any(|c| c == '"' || control(c)) {
                    return Err(WriteError::Param((*pname).into()));
                }
                if i > 0 {
                    line.push(',');
                }
                if v.contains([':', ';', ',']) {
                    line.push('"');
                    line.push_str(v);
                    line.push('"');
                } else {
                    line.push_str(v);
                }
            }
        }
        line.push(':');
        if line.len() + value.len() > self.limits.max_line {
            return Err(WriteError::TooLong(name.into()));
        }
        line.push_str(value);
        if self.lines >= self.limits.max_properties {
            return Err(WriteError::TooMany {
                what: "lines",
                max: self.limits.max_properties,
            });
        }
        let folded = fold(&line);
        if self.out.len() + folded.len() > self.limits.max_bytes {
            return Err(WriteError::TooBig {
                max: self.limits.max_bytes,
            });
        }
        self.out.push_str(&folded);
        self.lines += 1;
        Ok(())
    }
}

/// `line` folded: at most [`FOLD`] octets to a physical line, a fold only
/// between characters, each continuation starting with a space, and every
/// physical line ended by CRLF.
pub fn fold(line: &str) -> String {
    let mut out = String::with_capacity(line.len() + line.len() / (FOLD - 1) * 3 + 2);
    let mut rest = line;
    let mut room = FOLD;
    loop {
        let mut cut = rest.len().min(room);
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        out.push_str(&rest[..cut]);
        out.push_str("\r\n");
        rest = &rest[cut..];
        if rest.is_empty() {
            return out;
        }
        out.push(' ');
        room = FOLD - 1;
    }
}

/// `YYYYMMDD`, or `YYYYMMDDTHHMMSS`, if `t` is a date and time the reader
/// takes back.
fn stamp(name: &str, t: &DateTime, date: bool) -> Result<String, WriteError> {
    let valid = (0..=9999).contains(&t.year)
        && (1..=12).contains(&t.month)
        && t.day >= 1
        && t.day <= month_days(t.year, t.month)
        && t.hour < 24
        && t.minute < 60
        && t.second < 60;
    if !valid {
        return Err(WriteError::Bad {
            name: name.into(),
            why: "a date or time out of range",
        });
    }
    let mut s = String::new();
    let _ = write!(s, "{:04}{:02}{:02}", t.year, t.month, t.day);
    if !date {
        let _ = write!(s, "T{:02}{:02}{:02}", t.hour, t.minute, t.second);
    }
    Ok(s)
}

/// A `When` as a value and its parameters: `VALUE=DATE`, `TZID`, or `Z`.
fn when(w: &mut Writer, name: &str, at: &When) -> Result<(), WriteError> {
    match at {
        When::Date(d) => w.raw(name, &[("VALUE", &["DATE"])], &stamp(name, d, true)?),
        When::Floating(t) => w.raw(name, &[], &stamp(name, t, false)?),
        When::Utc(t) => w.raw(name, &[], &(stamp(name, t, false)? + "Z")),
        When::Zoned { tzid, wall } => w.raw(name, &[("TZID", &[tzid])], &stamp(name, wall, false)?),
    }
}

/// A `DURATION`: whole days, then hours, minutes and seconds, one sign.
fn duration(days: i64, secs: i64) -> Result<String, WriteError> {
    if (days < 0 && secs > 0) || (days > 0 && secs < 0) {
        return Err(WriteError::Bad {
            name: "DURATION".into(),
            why: "a duration with two signs",
        });
    }
    let mut s = String::from(if days < 0 || secs < 0 { "-P" } else { "P" });
    let (days, secs) = (days.unsigned_abs(), secs.unsigned_abs());
    // The reader holds each number to 2^40; past it the value would change.
    if days > 1 << 40 || secs / 3600 > 1 << 40 {
        return Err(WriteError::Bad {
            name: "DURATION".into(),
            why: "a duration past what is read back",
        });
    }
    if days > 0 || secs == 0 {
        let _ = write!(s, "{days}D");
    }
    if secs > 0 {
        s.push('T');
        let (h, m, sec) = (secs / 3600, secs / 60 % 60, secs % 60);
        if h > 0 {
            let _ = write!(s, "{h}H");
        }
        if m > 0 {
            let _ = write!(s, "{m}M");
        }
        if sec > 0 {
            let _ = write!(s, "{sec}S");
        }
    }
    Ok(s)
}

const DAYS: [&str; 7] = ["SU", "MO", "TU", "WE", "TH", "FR", "SA"];

/// An `RRULE` value, if every part is in the range the reader takes.
fn rule(r: &Rule, start: &When) -> Result<String, WriteError> {
    let bad = |why| WriteError::Bad {
        name: "RRULE".into(),
        why,
    };
    let freq = match r.freq {
        Freq::Daily => "DAILY",
        Freq::Weekly => "WEEKLY",
        Freq::Monthly => "MONTHLY",
        Freq::Yearly => "YEARLY",
    };
    let mut s = String::from("FREQ=");
    s.push_str(freq);
    if !(1..=1 << 20).contains(&r.interval) {
        return Err(bad("an INTERVAL out of range"));
    }
    if r.interval != 1 {
        let _ = write!(s, ";INTERVAL={}", r.interval);
    }
    match r.count {
        Some(0) => return Err(bad("a COUNT of none")),
        Some(n) => {
            let _ = write!(s, ";COUNT={n}");
        }
        None => {}
    }
    if r.count.is_some() && r.until.is_some() {
        return Err(bad("an RRULE with both COUNT and UNTIL"));
    }
    if let Some(until) = &r.until {
        // RFC 5545 3.3.10: a DATE when DTSTART is one, UTC when DTSTART is
        // UTC or has a TZID, and floating only when DTSTART is. Converting a
        // wall clock to UTC needs the zone, which the caller has, not this.
        let fits = matches!(
            (until, start),
            (When::Date(_), When::Date(_))
                | (When::Utc(_), When::Utc(_) | When::Zoned { .. })
                | (When::Floating(_), When::Floating(_))
        );
        if !fits {
            return Err(bad(
                "an UNTIL that is not a DATE for a DATE start, UTC for a UTC or zoned one, or floating for a floating one",
            ));
        }
        let value = match until {
            When::Date(d) => stamp("RRULE", d, true)?,
            When::Utc(t) => stamp("RRULE", t, false)? + "Z",
            When::Floating(t) | When::Zoned { wall: t, .. } => stamp("RRULE", t, false)?,
        };
        let _ = write!(s, ";UNTIL={value}");
    }
    let list = |s: &mut String, part: &str, items: &mut dyn Iterator<Item = String>| {
        let items: Vec<String> = items.collect();
        if !items.is_empty() {
            let _ = write!(s, ";{part}={}", items.join(","));
        }
    };
    if r.by_month.iter().any(|m| !(1..=12).contains(m)) {
        return Err(bad("a BYMONTH out of range"));
    }
    list(
        &mut s,
        "BYMONTH",
        &mut r.by_month.iter().map(|m| m.to_string()),
    );
    if r.by_month_day
        .iter()
        .any(|d| *d == 0 || !(-31..=31).contains(d))
    {
        return Err(bad("a BYMONTHDAY out of range"));
    }
    list(
        &mut s,
        "BYMONTHDAY",
        &mut r.by_month_day.iter().map(|d| d.to_string()),
    );
    if r.by_day
        .iter()
        .any(|(n, d)| *d > 6 || n.is_some_and(|n| n == 0 || !(-53..=53).contains(&n)))
    {
        return Err(bad("a BYDAY out of range"));
    }
    list(
        &mut s,
        "BYDAY",
        &mut r.by_day.iter().map(|(n, d)| match n {
            Some(n) => alloc::format!("{n}{}", DAYS[usize::from(*d)]),
            None => String::from(DAYS[usize::from(*d)]),
        }),
    );
    if r.by_set_pos
        .iter()
        .any(|p| *p == 0 || !(-366..=366).contains(p))
    {
        return Err(bad("a BYSETPOS out of range"));
    }
    list(
        &mut s,
        "BYSETPOS",
        &mut r.by_set_pos.iter().map(|p| p.to_string()),
    );
    if r.wkst > 6 {
        return Err(bad("a WKST that is not a day"));
    }
    if r.wkst != 1 {
        let _ = write!(s, ";WKST={}", DAYS[usize::from(r.wkst)]);
    }
    Ok(s)
}

/// One `VEVENT`, stamped `dtstamp` (UTC). Its `UID` must not be empty. A
/// rule the reader didn't read ([`Event::unsupported`]) can't be written
/// back, and is left out.
pub fn event(w: &mut Writer, e: &Event, dtstamp: &DateTime) -> Result<(), WriteError> {
    if e.uid.is_empty() {
        return Err(WriteError::Bad {
            name: "UID".into(),
            why: "an event with no UID",
        });
    }
    w.begin("VEVENT")?;
    w.text("UID", &[], &e.uid)?;
    w.raw("DTSTAMP", &[], &(stamp("DTSTAMP", dtstamp, false)? + "Z"))?;
    when(w, "DTSTART", &e.start)?;
    match &e.end {
        End::None => {}
        End::At(at) => when(w, "DTEND", at)?,
        End::Duration { days, secs } => w.raw("DURATION", &[], &duration(*days, *secs)?)?,
    }
    for (name, value) in [
        ("SUMMARY", &e.summary),
        ("DESCRIPTION", &e.description),
        ("LOCATION", &e.location),
    ] {
        if !value.is_empty() {
            w.text(name, &[], value)?;
        }
    }
    if let Some(r) = &e.rule {
        w.raw("RRULE", &[], &rule(r, &e.start)?)?;
    }
    for at in &e.rdates {
        when(w, "RDATE", at)?;
    }
    for at in &e.exdates {
        when(w, "EXDATE", at)?;
    }
    if let Some(at) = &e.recurrence_id {
        when(w, "RECURRENCE-ID", at)?;
    }
    w.end()
}

/// A `.ics` file: a `VCALENDAR` from `prodid`, named `name` if given, holding
/// `events`, each stamped `dtstamp`.
pub fn ics(
    prodid: &str,
    name: Option<&str>,
    events: &[Event],
    dtstamp: &DateTime,
    limits: &Limits,
) -> Result<String, WriteError> {
    let mut w = Writer::new(*limits);
    w.begin("VCALENDAR")?;
    w.raw("VERSION", &[], "2.0")?;
    w.text("PRODID", &[], prodid)?;
    if let Some(name) = name {
        w.text("X-WR-CALNAME", &[], name)?;
    }
    for e in events {
        event(&mut w, e, dtstamp)?;
    }
    w.end()?;
    w.finish()
}

/// A card's kinds as `TYPE` values: lowercased, as the reader reads them
/// back. An empty kind, or one with a `,` (which the reader would split),
/// is refused.
fn kinds(name: &str, kinds: &[String]) -> Result<Vec<String>, WriteError> {
    kinds
        .iter()
        .map(|k| {
            if k.is_empty() || k.contains(',') {
                return Err(WriteError::Bad {
                    name: name.into(),
                    why: "a TYPE that is empty or holds a comma",
                });
            }
            Ok(k.to_ascii_lowercase())
        })
        .collect()
}

/// One `VCARD`, in its own version (3 or 4).
///
/// - An empty `FN` is written as the reader would make it from `N`, and a
///   3.0 card always has an `N` (RFC 2426 asks for one), `N:;;;;` if empty.
/// - Kinds are written lowercase, and `URL` and `BDAY` trimmed, as the
///   reader reads them back.
/// - In 4.0, TEXT has no `\;` outside compound values, and a `TEL` that is a
///   `tel:` URI is written as one (`VALUE=uri`); other numbers stay text.
pub fn card(w: &mut Writer, c: &Contact) -> Result<(), WriteError> {
    let version = match c.version {
        3 => "3.0",
        4 => "4.0",
        _ => {
            return Err(WriteError::Bad {
                name: "VERSION".into(),
                why: "a vCard other than 3.0 or 4.0",
            });
        }
    };
    let was = w.vcard4;
    w.vcard4 = c.version == 4;
    let written = card_body(w, c, version);
    w.vcard4 = was;
    written
}

fn card_body(w: &mut Writer, c: &Contact, version: &str) -> Result<(), WriteError> {
    w.begin("VCARD")?;
    w.raw("VERSION", &[], version)?;
    if !c.uid.is_empty() {
        w.text("UID", &[], &c.uid)?;
    }
    let name = if c.name.is_empty() {
        [&c.prefix, &c.given, &c.additional, &c.family]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.as_str())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        c.name.clone()
    };
    w.text("FN", &[], &name)?;
    let n = [
        &*c.family,
        &*c.given,
        &*c.additional,
        &*c.prefix,
        &*c.suffix,
    ];
    if c.version == 3 || n.iter().any(|p| !p.is_empty()) {
        w.texts("N", &[], &n, ';')?;
    }
    if !c.org.is_empty() {
        let org: Vec<&str> = c.org.iter().map(String::as_str).collect();
        w.texts("ORG", &[], &org, ';')?;
    }
    if !c.title.is_empty() {
        w.text("TITLE", &[], &c.title)?;
    }
    for (prop, list) in [("EMAIL", &c.emails), ("TEL", &c.phones), ("URL", &c.urls)] {
        for l in list {
            let k = kinds(prop, &l.kind)?;
            let k: Vec<&str> = k.iter().map(String::as_str).collect();
            let mut params: Vec<Param<'_>> = Vec::new();
            if !k.is_empty() {
                params.push(("TYPE", &k));
            }
            let uri = prop == "TEL"
                && c.version == 4
                && l.value
                    .get(..4)
                    .is_some_and(|s| s.eq_ignore_ascii_case("tel:"));
            if prop == "URL" || uri {
                // A URI is not escaped; the reader unescapes TEL as text, so
                // a backslash in one would not come back.
                if uri && l.value.contains('\\') {
                    return Err(WriteError::Bad {
                        name: prop.into(),
                        why: "a tel: URI with a backslash",
                    });
                }
                if uri {
                    params.push(("VALUE", &["uri"]));
                }
                w.raw(prop, &params, l.value.trim())?;
            } else {
                w.text(prop, &params, &l.value)?;
            }
        }
    }
    for a in &c.addresses {
        let k = kinds("ADR", &a.kind)?;
        let k: Vec<&str> = k.iter().map(String::as_str).collect();
        let params: &[Param<'_>] = if k.is_empty() { &[] } else { &[("TYPE", &k)] };
        let parts = [
            &*a.po_box,
            &*a.extended,
            &*a.street,
            &*a.locality,
            &*a.region,
            &*a.postal_code,
            &*a.country,
        ];
        w.texts("ADR", params, &parts, ';')?;
    }
    if let Some(b) = &c.birthday {
        w.raw("BDAY", &[], b.trim())?;
    }
    if !c.note.is_empty() {
        w.text("NOTE", &[], &c.note)?;
    }
    w.end()
}

/// A `.vcf` file of `contacts`.
pub fn vcf(contacts: &[Contact], limits: &Limits) -> Result<String, WriteError> {
    let mut w = Writer::new(*limits);
    for c in contacts {
        card(&mut w, c)?;
    }
    w.finish()
}
