//! The standard's reply check.

/// Why a reply does not open an event stream; none of them reconnects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 204: the server says to stop.
    NoContent,
    /// Any status but 200 (and 204).
    Status(u16),
    /// A 200 whose `Content-Type` is missing or not `text/event-stream`.
    ContentType,
}

fn token(t: &str) -> bool {
    !t.is_empty()
        && t.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// The essence of one entry of a `Content-Type` value, if it is a type.
fn essence(entry: &str) -> Option<&str> {
    let e = entry
        .split(';')
        .next()?
        .trim_matches(|c| c == ' ' || c == '\t');
    let (t, s) = e.split_once('/')?;
    (token(t) && token(s) && e != "*/*").then_some(e)
}

/// `Ok` when the stream is to be read. `content_type` is the header value as
/// it came; as Fetch extracts a type from it, the last comma-separated entry
/// that is a type counts (so a repeated header, joined by the HTTP layer,
/// works), and only its essence (up to `;`, trimmed, any case) is compared.
/// A comma inside a quoted parameter is read as a split: only a repeat of
/// the whole header matters here.
pub fn check_response(status: u16, content_type: Option<&str>) -> Result<(), Refusal> {
    match status {
        200 => {}
        204 => return Err(Refusal::NoContent),
        s => return Err(Refusal::Status(s)),
    }
    let ct = content_type.ok_or(Refusal::ContentType)?;
    match ct.split(',').filter_map(essence).next_back() {
        Some(e) if e.eq_ignore_ascii_case("text/event-stream") => Ok(()),
        _ => Err(Refusal::ContentType),
    }
}
