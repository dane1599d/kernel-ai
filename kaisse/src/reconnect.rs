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

/// `Ok` when the stream is to be read. `content_type` is the header value as
/// it came; only its essence (up to `;`, trimmed, any case) is compared.
pub fn check_response(status: u16, content_type: Option<&str>) -> Result<(), Refusal> {
    match status {
        200 => {}
        204 => return Err(Refusal::NoContent),
        s => return Err(Refusal::Status(s)),
    }
    let ct = content_type.ok_or(Refusal::ContentType)?;
    let essence = ct.split(';').next().unwrap_or("");
    let essence = essence.trim_matches(|c| c == ' ' || c == '\t');
    if essence.eq_ignore_ascii_case("text/event-stream") {
        Ok(())
    } else {
        Err(Refusal::ContentType)
    }
}
