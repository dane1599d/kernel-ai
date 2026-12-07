//! The requests a client sends (RFC 8011 4.2) with the attributes IPP
//! Everywhere (PWG 5100.14) has it set and ask for. Each builder returns a
//! [`Message`]; its [`Message::encode_head`] is the request, and for Print-Job
//! the document follows it.

use alloc::string::String;
use alloc::vec::Vec;

use crate::{Attribute, Error, Group, GroupTag, Message, Operation, Resolution, Value};

/// What every request carries: the version, the natural language, the id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Context {
    pub version: (u8, u8),
    pub language: String,
    /// 1 to 2^31-1; a reply echoes it.
    pub request_id: u32,
}

impl Context {
    /// IPP 2.0, English.
    pub fn new(request_id: u32) -> Self {
        Context {
            version: (2, 0),
            language: "en".into(),
            request_id,
        }
    }
}

/// The attributes an IPP Everywhere client asks a printer for.
pub const EVERYWHERE_ATTRIBUTES: &[&str] = &[
    "printer-name",
    "printer-info",
    "printer-make-and-model",
    "printer-location",
    "printer-device-id",
    "printer-state",
    "printer-state-reasons",
    "printer-is-accepting-jobs",
    "printer-uri-supported",
    "uri-security-supported",
    "uri-authentication-supported",
    "ipp-versions-supported",
    "ipp-features-supported",
    "operations-supported",
    "document-format-supported",
    "document-format-default",
    "media-default",
    "media-supported",
    "sides-supported",
    "print-color-mode-supported",
    "print-quality-supported",
    "orientation-requested-supported",
    "printer-resolution-supported",
    "pwg-raster-document-resolution-supported",
    "urf-supported",
    "copies-supported",
];

/// The `sides` keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sides {
    OneSided,
    TwoSidedLongEdge,
    TwoSidedShortEdge,
}

impl Sides {
    pub fn keyword(self) -> &'static str {
        match self {
            Sides::OneSided => "one-sided",
            Sides::TwoSidedLongEdge => "two-sided-long-edge",
            Sides::TwoSidedShortEdge => "two-sided-short-edge",
        }
    }
}

/// The `print-color-mode` keyword.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorMode {
    Auto,
    Color,
    Monochrome,
}

impl ColorMode {
    pub fn keyword(self) -> &'static str {
        match self {
            ColorMode::Auto => "auto",
            ColorMode::Color => "color",
            ColorMode::Monochrome => "monochrome",
        }
    }
}

/// The `print-quality` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Draft = 3,
    Normal = 4,
    High = 5,
}

/// The `orientation-requested` enum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait = 3,
    Landscape = 4,
    ReverseLandscape = 5,
    ReversePortrait = 6,
}

/// The job template attributes a client sets; each `None` is left to the
/// printer's default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct JobOptions {
    pub copies: Option<i32>,
    pub sides: Option<Sides>,
    pub color: Option<ColorMode>,
    pub quality: Option<Quality>,
    pub orientation: Option<Orientation>,
    pub resolution: Option<Resolution>,
    /// A PWG media name, such as `iso_a4_210x297mm`.
    pub media: Option<String>,
}

impl JobOptions {
    fn group(&self) -> Result<Option<Group>, Error> {
        let mut g = Group::new(GroupTag::JOB);
        if let Some(n) = self.copies {
            if n < 1 {
                return Err(Error::BadValue);
            }
            g.push(Attribute::one("copies", Value::Integer(n)));
        }
        if let Some(s) = self.sides {
            g.push(Attribute::one("sides", Value::Keyword(s.keyword().into())));
        }
        if let Some(c) = self.color {
            g.push(Attribute::one(
                "print-color-mode",
                Value::Keyword(c.keyword().into()),
            ));
        }
        if let Some(q) = self.quality {
            g.push(Attribute::one("print-quality", Value::Enum(q as i32)));
        }
        if let Some(o) = self.orientation {
            g.push(Attribute::one(
                "orientation-requested",
                Value::Enum(o as i32),
            ));
        }
        if let Some(r) = self.resolution {
            g.push(Attribute::one("printer-resolution", Value::Resolution(r)));
        }
        if let Some(m) = &self.media {
            g.push(Attribute::one("media", Value::Keyword(m.clone())));
        }
        Ok((!g.attributes.is_empty()).then_some(g))
    }
}

/// Where a job operation points: a printer and a job id, or the job's own URI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobTarget {
    Id { printer_uri: String, job_id: i32 },
    Uri(String),
}

/// A Print-Job request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrintJob {
    pub printer_uri: String,
    pub user: Option<String>,
    pub job_name: Option<String>,
    /// `ipp-attribute-fidelity`: refuse the job if an option is unsupported.
    pub fidelity: Option<bool>,
    /// `document-format`, when not left to the printer's default.
    pub format: Option<String>,
    pub options: JobOptions,
}

impl PrintJob {
    pub fn new(printer_uri: &str) -> Self {
        PrintJob {
            printer_uri: printer_uri.into(),
            user: None,
            job_name: None,
            fidelity: None,
            format: None,
            options: JobOptions::default(),
        }
    }

    /// The request, without its document.
    pub fn build(&self, ctx: &Context) -> Result<Message, Error> {
        let mut m = start(ctx, Operation::PRINT_JOB)?;
        let g = &mut m.groups[0];
        g.push(Attribute::one("printer-uri", uri(&self.printer_uri)?));
        if let Some(u) = &self.user {
            g.push(Attribute::one(
                "requesting-user-name",
                Value::Name(u.clone()),
            ));
        }
        if let Some(n) = &self.job_name {
            g.push(Attribute::one("job-name", Value::Name(n.clone())));
        }
        if let Some(f) = self.fidelity {
            g.push(Attribute::one("ipp-attribute-fidelity", Value::Boolean(f)));
        }
        if let Some(f) = &self.format {
            g.push(Attribute::one(
                "document-format",
                Value::MimeType(f.clone()),
            ));
        }
        m.groups.extend(self.options.group()?);
        Ok(m)
    }

    /// The whole request for a PDF: the head with `application/pdf` as the
    /// format, then the document. Refuses a body that does not start `%PDF-`.
    pub fn build_pdf(&self, ctx: &Context, pdf: &[u8]) -> Result<Vec<u8>, Error> {
        if !pdf.starts_with(b"%PDF-") {
            return Err(Error::NotPdf);
        }
        let mut job = self.clone();
        job.format = Some("application/pdf".into());
        job.build(ctx)?.encode(pdf)
    }
}

/// Get-Printer-Attributes. An empty `requested` asks for everything the
/// printer will say; [`EVERYWHERE_ATTRIBUTES`] asks for what a client needs.
pub fn get_printer_attributes(
    ctx: &Context,
    printer_uri: &str,
    requested: &[&str],
) -> Result<Message, Error> {
    let mut m = start(ctx, Operation::GET_PRINTER_ATTRIBUTES)?;
    m.groups[0].push(Attribute::one("printer-uri", uri(printer_uri)?));
    requested_attributes(&mut m, requested);
    Ok(m)
}

/// Get-Job-Attributes.
pub fn get_job_attributes(
    ctx: &Context,
    target: &JobTarget,
    requested: &[&str],
) -> Result<Message, Error> {
    let mut m = start(ctx, Operation::GET_JOB_ATTRIBUTES)?;
    target_attributes(&mut m, target)?;
    requested_attributes(&mut m, requested);
    Ok(m)
}

/// Cancel-Job.
pub fn cancel_job(ctx: &Context, target: &JobTarget, user: Option<&str>) -> Result<Message, Error> {
    let mut m = start(ctx, Operation::CANCEL_JOB)?;
    target_attributes(&mut m, target)?;
    if let Some(u) = user {
        m.groups[0].push(Attribute::one(
            "requesting-user-name",
            Value::Name(u.into()),
        ));
    }
    Ok(m)
}

/// The message so far: version, code, id, and the operation group with the
/// two attributes RFC 8011 4.1.4 puts first.
fn start(ctx: &Context, op: Operation) -> Result<Message, Error> {
    if ctx.request_id == 0 || ctx.request_id > i32::MAX as u32 {
        return Err(Error::BadValue);
    }
    let mut g = Group::new(GroupTag::OPERATION);
    g.push(Attribute::one(
        "attributes-charset",
        Value::Charset("utf-8".into()),
    ));
    g.push(Attribute::one(
        "attributes-natural-language",
        Value::Language(ctx.language.clone()),
    ));
    let mut m = Message::new(ctx.version, op.0, ctx.request_id);
    m.groups.push(g);
    Ok(m)
}

fn uri(s: &str) -> Result<Value, Error> {
    const SCHEMES: [&str; 4] = ["ipp://", "ipps://", "http://", "https://"];
    if !SCHEMES.iter().any(|p| s.starts_with(p)) {
        return Err(Error::BadValue);
    }
    Ok(Value::Uri(s.into()))
}

fn requested_attributes(m: &mut Message, requested: &[&str]) {
    if !requested.is_empty() {
        let names = requested
            .iter()
            .map(|n| Value::Keyword((*n).into()))
            .collect();
        m.groups[0].push(Attribute::many("requested-attributes", names));
    }
}

fn target_attributes(m: &mut Message, target: &JobTarget) -> Result<(), Error> {
    match target {
        JobTarget::Id {
            printer_uri,
            job_id,
        } => {
            if *job_id < 1 {
                return Err(Error::BadValue);
            }
            m.groups[0].push(Attribute::one("printer-uri", uri(printer_uri)?));
            m.groups[0].push(Attribute::one("job-id", Value::Integer(*job_id)));
        }
        JobTarget::Uri(u) => m.groups[0].push(Attribute::one("job-uri", uri(u)?)),
    }
    Ok(())
}
