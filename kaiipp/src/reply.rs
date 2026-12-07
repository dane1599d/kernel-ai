//! Reading a reply (RFC 8011 4.1.4): the status, the echoed request id, and
//! the printer's and the job's attributes as plain structs.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{
    Error, GroupTag, JobState, Message, Operation, PrinterState, Resolution, Status, Value,
};

/// A reply that has been checked against the request that asked for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: Status,
    /// The `status-message` the printer gave, if any.
    pub status_message: Option<String>,
    pub message: Message,
}

/// Read a reply to the request with this id and give back what follows it.
/// It must echo the id, and its first group must be the operation attributes
/// with `attributes-charset` and `attributes-natural-language` first and
/// second. An error status is still a reply: read `status`.
pub fn parse_reply(buf: &[u8], request_id: u32) -> Result<(Reply, &[u8]), Error> {
    let (message, rest) = Message::decode(buf)?;
    if message.request_id != request_id {
        return Err(Error::Mismatch);
    }
    let g = message
        .groups
        .first()
        .filter(|g| g.tag == GroupTag::OPERATION)
        .ok_or(Error::BadReply)?;
    let charset = g
        .attributes
        .first()
        .filter(|a| a.name == "attributes-charset");
    let language = g
        .attributes
        .get(1)
        .filter(|a| a.name == "attributes-natural-language");
    if !matches!(charset.and_then(|a| a.first()), Some(Value::Charset(_)))
        || !matches!(language.and_then(|a| a.first()), Some(Value::Language(_)))
    {
        return Err(Error::BadReply);
    }
    let status_message = g
        .get("status-message")
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .map(String::from);
    let status = Status(message.code);
    Ok((
        Reply {
            status,
            status_message,
            message,
        },
        rest,
    ))
}

impl Reply {
    /// The printer attributes of a Get-Printer-Attributes reply.
    pub fn printer(&self) -> PrinterInfo {
        PrinterInfo::from_message(&self.message)
    }
    /// The job attributes of a Print-Job or Get-Job-Attributes reply.
    pub fn job(&self) -> JobInfo {
        JobInfo::from_message(&self.message)
    }
}

fn strings(m: &Message, tag: GroupTag, name: &str) -> Vec<String> {
    m.find(tag, name)
        .map(|a| a.strs().map(String::from).collect())
        .unwrap_or_default()
}

fn one_string(m: &Message, tag: GroupTag, name: &str) -> Option<String> {
    m.find(tag, name)?.first()?.as_str().map(String::from)
}

fn one_int(m: &Message, tag: GroupTag, name: &str) -> Option<i32> {
    m.find(tag, name)?.first()?.as_i32()
}

/// What a printer says about itself.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PrinterInfo {
    pub name: Option<String>,
    pub info: Option<String>,
    pub make_and_model: Option<String>,
    pub location: Option<String>,
    pub device_id: Option<String>,
    pub state: Option<PrinterState>,
    pub state_reasons: Vec<String>,
    pub accepting_jobs: Option<bool>,
    pub uris: Vec<String>,
    pub uri_security: Vec<String>,
    pub uri_authentication: Vec<String>,
    pub versions: Vec<String>,
    pub features: Vec<String>,
    pub operations: Vec<u16>,
    pub formats: Vec<String>,
    pub format_default: Option<String>,
    pub media_default: Option<String>,
    pub media: Vec<String>,
    pub sides: Vec<String>,
    pub color_modes: Vec<String>,
    pub resolutions: Vec<Resolution>,
    pub pwg_raster_resolutions: Vec<Resolution>,
    pub urf: Vec<String>,
}

impl PrinterInfo {
    pub fn from_message(m: &Message) -> Self {
        let p = GroupTag::PRINTER;
        let resolutions = |name: &str| -> Vec<Resolution> {
            m.find(p, name)
                .map(|a| {
                    a.values
                        .iter()
                        .filter_map(|v| {
                            if let Value::Resolution(r) = v {
                                Some(*r)
                            } else {
                                None
                            }
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        PrinterInfo {
            name: one_string(m, p, "printer-name"),
            info: one_string(m, p, "printer-info"),
            make_and_model: one_string(m, p, "printer-make-and-model"),
            location: one_string(m, p, "printer-location"),
            device_id: one_string(m, p, "printer-device-id"),
            state: one_int(m, p, "printer-state").map(PrinterState::from_i32),
            state_reasons: strings(m, p, "printer-state-reasons"),
            accepting_jobs: m
                .find(p, "printer-is-accepting-jobs")
                .and_then(|a| a.first()?.as_bool()),
            uris: strings(m, p, "printer-uri-supported"),
            uri_security: strings(m, p, "uri-security-supported"),
            uri_authentication: strings(m, p, "uri-authentication-supported"),
            versions: strings(m, p, "ipp-versions-supported"),
            features: strings(m, p, "ipp-features-supported"),
            operations: m
                .find(p, "operations-supported")
                .map(|a| a.ints().filter_map(|n| u16::try_from(n).ok()).collect())
                .unwrap_or_default(),
            formats: strings(m, p, "document-format-supported"),
            format_default: one_string(m, p, "document-format-default"),
            media_default: one_string(m, p, "media-default"),
            media: strings(m, p, "media-supported"),
            sides: strings(m, p, "sides-supported"),
            color_modes: strings(m, p, "print-color-mode-supported"),
            resolutions: resolutions("printer-resolution-supported"),
            pwg_raster_resolutions: resolutions("pwg-raster-document-resolution-supported"),
            urf: strings(m, p, "urf-supported"),
        }
    }

    /// The printer says it is an IPP Everywhere printer.
    pub fn is_everywhere(&self) -> bool {
        self.features.iter().any(|f| f == "ipp-everywhere")
    }
    pub fn supports_format(&self, mime: &str) -> bool {
        self.formats.iter().any(|f| f == mime)
    }
    pub fn supports_operation(&self, op: Operation) -> bool {
        self.operations.contains(&op.0)
    }
    /// Idle or processing, and taking jobs (an unstated `accepting_jobs` is
    /// not taken as a yes).
    pub fn ready(&self) -> bool {
        self.accepting_jobs == Some(true)
            && matches!(
                self.state,
                Some(PrinterState::Idle | PrinterState::Processing)
            )
    }
}

/// What a printer says about a job.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobInfo {
    pub id: Option<i32>,
    pub uri: Option<String>,
    pub state: Option<JobState>,
    pub state_reasons: Vec<String>,
    pub state_message: Option<String>,
    pub printer_uri: Option<String>,
}

impl JobInfo {
    pub fn from_message(m: &Message) -> Self {
        let j = GroupTag::JOB;
        JobInfo {
            id: one_int(m, j, "job-id"),
            uri: one_string(m, j, "job-uri"),
            state: one_int(m, j, "job-state").map(JobState::from_i32),
            state_reasons: strings(m, j, "job-state-reasons"),
            state_message: one_string(m, j, "job-state-message"),
            printer_uri: one_string(m, j, "job-printer-uri"),
        }
    }
}
