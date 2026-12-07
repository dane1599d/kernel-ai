//! The four requests, built and then read back; the replies, read.

use kaiipp::ops::{
    ColorMode, Context, EVERYWHERE_ATTRIBUTES, JobOptions, JobTarget, Orientation, PrintJob,
    Quality, Sides, cancel_job, get_job_attributes, get_printer_attributes,
};
use kaiipp::reply::parse_reply;
use kaiipp::{
    Attribute, Error, Group, GroupTag, JobState, Message, Operation, PrinterState, Resolution,
    Status, Unit, Value,
};

const PRINTER: &str = "ipps://printer.local:631/ipp/print";

fn ctx() -> Context {
    Context::new(42)
}

fn op<'a>(m: &'a Message, name: &str) -> &'a Value {
    m.find(GroupTag::OPERATION, name).unwrap().first().unwrap()
}

#[test]
fn every_request_starts_with_charset_then_language() {
    let reqs = [
        get_printer_attributes(&ctx(), PRINTER, &[]).unwrap(),
        PrintJob::new(PRINTER).build(&ctx()).unwrap(),
        get_job_attributes(
            &ctx(),
            &JobTarget::Id {
                printer_uri: PRINTER.into(),
                job_id: 3,
            },
            &[],
        )
        .unwrap(),
        cancel_job(
            &ctx(),
            &JobTarget::Uri("ipps://printer.local/ipp/print/3".into()),
            None,
        )
        .unwrap(),
    ];
    for m in reqs {
        let g = m.group(GroupTag::OPERATION).unwrap();
        assert_eq!(g.attributes[0].name, "attributes-charset");
        assert_eq!(
            g.attributes[0].first(),
            Some(&Value::Charset("utf-8".into()))
        );
        assert_eq!(g.attributes[1].name, "attributes-natural-language");
        assert_eq!(g.attributes[1].first(), Some(&Value::Language("en".into())));
        assert_eq!(m.request_id, 42);
        assert_eq!(m.version, (2, 0));
        let wire = m.encode_head().unwrap();
        let (back, rest) = Message::decode(&wire).unwrap();
        assert!(rest.is_empty());
        assert_eq!(back, m);
    }
}

#[test]
fn get_printer_attributes_names_what_it_wants() {
    let m = get_printer_attributes(&ctx(), PRINTER, EVERYWHERE_ATTRIBUTES).unwrap();
    assert_eq!(m.code, Operation::GET_PRINTER_ATTRIBUTES.0);
    let a = m.find(GroupTag::OPERATION, "requested-attributes").unwrap();
    assert_eq!(a.strs().count(), EVERYWHERE_ATTRIBUTES.len());
    assert!(a.strs().any(|n| n == "ipp-features-supported"));
    // Asking for nothing in particular sends no requested-attributes.
    let all = get_printer_attributes(&ctx(), PRINTER, &[]).unwrap();
    assert!(
        all.find(GroupTag::OPERATION, "requested-attributes")
            .is_none()
    );
}

#[test]
fn print_job_carries_the_options_it_was_given() {
    let mut job = PrintJob::new(PRINTER);
    job.user = Some("kai".into());
    job.job_name = Some("report".into());
    job.options = JobOptions {
        copies: Some(2),
        sides: Some(Sides::TwoSidedShortEdge),
        color: Some(ColorMode::Monochrome),
        quality: Some(Quality::High),
        orientation: Some(Orientation::Landscape),
        resolution: Some(Resolution {
            cross: 600,
            feed: 600,
            unit: Unit::PerInch,
        }),
        media: Some("iso_a4_210x297mm".into()),
    };
    let m = job.build(&ctx()).unwrap();
    assert_eq!(m.code, 2);
    assert_eq!(op(&m, "requesting-user-name"), &Value::Name("kai".into()));
    let j = m.group(GroupTag::JOB).unwrap();
    let names: Vec<_> = j.attributes.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "copies",
            "sides",
            "print-color-mode",
            "print-quality",
            "orientation-requested",
            "printer-resolution",
            "media"
        ]
    );
    assert_eq!(
        j.get("print-quality").unwrap().first(),
        Some(&Value::Enum(5))
    );
    assert_eq!(
        j.get("orientation-requested").unwrap().first(),
        Some(&Value::Enum(4))
    );
    assert_eq!(
        j.get("print-color-mode").unwrap().first().unwrap().as_str(),
        Some("monochrome")
    );
    // No options, no job group.
    assert!(
        PrintJob::new(PRINTER)
            .build(&ctx())
            .unwrap()
            .group(GroupTag::JOB)
            .is_none()
    );
}

#[test]
fn a_pdf_goes_after_the_head_and_anything_else_is_refused() {
    let job = PrintJob::new(PRINTER);
    let pdf = b"%PDF-1.7\n%\xE2\xE3 body \x00\x01 %%EOF\n";
    let wire = job.build_pdf(&ctx(), pdf).unwrap();
    let (m, rest) = Message::decode(&wire).unwrap();
    assert_eq!(rest, pdf);
    assert_eq!(
        op(&m, "document-format"),
        &Value::MimeType("application/pdf".into())
    );
    assert_eq!(job.build_pdf(&ctx(), b"GIF89a"), Err(Error::NotPdf));
    assert_eq!(job.build_pdf(&ctx(), b""), Err(Error::NotPdf));
    assert_eq!(job.build_pdf(&ctx(), b" %PDF-1.7"), Err(Error::NotPdf));
}

#[test]
fn job_operations_point_at_a_job_by_id_or_by_uri() {
    let by_id = JobTarget::Id {
        printer_uri: PRINTER.into(),
        job_id: 147,
    };
    let m = get_job_attributes(&ctx(), &by_id, &["job-state", "job-state-reasons"]).unwrap();
    assert_eq!((m.code, op(&m, "job-id")), (0x0009, &Value::Integer(147)));
    assert_eq!(
        m.find(GroupTag::OPERATION, "requested-attributes")
            .unwrap()
            .strs()
            .count(),
        2
    );
    let c = cancel_job(&ctx(), &by_id, Some("kai")).unwrap();
    assert_eq!(
        (c.code, op(&c, "requesting-user-name")),
        (0x0008, &Value::Name("kai".into()))
    );
    let by_uri = JobTarget::Uri("ipps://printer.local:631/ipp/print/147".into());
    let c = cancel_job(&ctx(), &by_uri, None).unwrap();
    assert!(c.find(GroupTag::OPERATION, "printer-uri").is_none());
    assert_eq!(
        op(&c, "job-uri"),
        &Value::Uri("ipps://printer.local:631/ipp/print/147".into())
    );
}

#[test]
fn a_request_with_a_bad_part_is_not_built() {
    assert_eq!(
        get_printer_attributes(&Context::new(0), PRINTER, &[]).unwrap_err(),
        Error::BadValue
    );
    assert_eq!(
        get_printer_attributes(&Context::new(1 << 31), PRINTER, &[]).unwrap_err(),
        Error::BadValue
    );
    assert!(get_printer_attributes(&Context::new(i32::MAX as u32), PRINTER, &[]).is_ok());
    for bad in [
        "",
        "file:///etc/passwd",
        "ftp://x/y",
        "printer.local",
        "ipp:/x",
    ] {
        assert_eq!(
            get_printer_attributes(&ctx(), bad, &[]).unwrap_err(),
            Error::BadValue,
            "{bad}"
        );
    }
    let zero = JobTarget::Id {
        printer_uri: PRINTER.into(),
        job_id: 0,
    };
    assert_eq!(
        cancel_job(&ctx(), &zero, None).unwrap_err(),
        Error::BadValue
    );
    let mut job = PrintJob::new(PRINTER);
    job.options.copies = Some(0);
    assert_eq!(job.build(&ctx()).unwrap_err(), Error::BadValue);
    // A line break in a name or a user is refused by the encoder.
    let mut job = PrintJob::new(PRINTER);
    job.job_name = Some("a\r\nb".into());
    assert_eq!(
        job.build(&ctx()).unwrap().encode_head(),
        Err(Error::Control)
    );
    let mut job = PrintJob::new("ipp://a/b\nipp://c/d");
    job.user = None;
    assert_eq!(
        job.build(&ctx()).unwrap().encode_head(),
        Err(Error::Control)
    );
}

fn printer_reply(request_id: u32) -> Vec<u8> {
    let mut m = Message::new((2, 0), 0, request_id);
    let mut op = Group::new(GroupTag::OPERATION);
    op.push(Attribute::one(
        "attributes-charset",
        Value::Charset("utf-8".into()),
    ));
    op.push(Attribute::one(
        "attributes-natural-language",
        Value::Language("en".into()),
    ));
    m.groups.push(op);
    let mut p = Group::new(GroupTag::PRINTER);
    let kw = |n: &str, v: &[&str]| {
        Attribute::many(n, v.iter().map(|x| Value::Keyword((*x).into())).collect())
    };
    p.push(Attribute::one("printer-name", Value::Name("Office".into())));
    p.push(Attribute::one(
        "printer-make-and-model",
        Value::Text("Acme LaserJet 9".into()),
    ));
    p.push(Attribute::one("printer-state", Value::Enum(3)));
    p.push(kw("printer-state-reasons", &["none"]));
    p.push(Attribute::one(
        "printer-is-accepting-jobs",
        Value::Boolean(true),
    ));
    p.push(Attribute::many(
        "printer-uri-supported",
        vec![Value::Uri(PRINTER.into())],
    ));
    p.push(kw("uri-security-supported", &["tls"]));
    p.push(kw("ipp-versions-supported", &["1.1", "2.0"]));
    p.push(kw(
        "ipp-features-supported",
        &["ipp-everywhere", "airprint-1.7"],
    ));
    p.push(Attribute::many(
        "operations-supported",
        vec![
            Value::Enum(2),
            Value::Enum(4),
            Value::Enum(8),
            Value::Enum(9),
            Value::Enum(11),
        ],
    ));
    p.push(Attribute::many(
        "document-format-supported",
        ["application/pdf", "image/jpeg", "image/pwg-raster"]
            .iter()
            .map(|x| Value::MimeType((*x).into()))
            .collect(),
    ));
    p.push(kw("sides-supported", &["one-sided", "two-sided-long-edge"]));
    p.push(Attribute::one(
        "printer-resolution-supported",
        Value::Resolution(Resolution {
            cross: 600,
            feed: 600,
            unit: Unit::PerInch,
        }),
    ));
    m.groups.push(p);
    m.encode_head().unwrap()
}

#[test]
fn a_printer_reply_reads_as_a_printer() {
    let wire = printer_reply(42);
    let (reply, rest) = parse_reply(&wire, 42).unwrap();
    assert!(rest.is_empty());
    let p = reply.printer();
    assert_eq!(p.name.as_deref(), Some("Office"));
    assert_eq!(p.make_and_model.as_deref(), Some("Acme LaserJet 9"));
    assert_eq!(p.state, Some(PrinterState::Idle));
    assert_eq!(p.accepting_jobs, Some(true));
    assert!(p.ready() && p.is_everywhere());
    assert!(p.supports_format("application/pdf") && !p.supports_format("image/urf"));
    assert!(p.supports_operation(Operation::PRINT_JOB) && !p.supports_operation(Operation(0x0005)));
    assert_eq!(p.versions, ["1.1", "2.0"]);
    assert_eq!(p.sides, ["one-sided", "two-sided-long-edge"]);
    assert_eq!(
        p.resolutions,
        [Resolution {
            cross: 600,
            feed: 600,
            unit: Unit::PerInch
        }]
    );
    assert_eq!(p.uris, [PRINTER]);
}

#[test]
fn a_printer_that_says_nothing_is_not_ready() {
    let mut m = Message::new((2, 0), 0, 1);
    let mut op = Group::new(GroupTag::OPERATION);
    op.push(Attribute::one(
        "attributes-charset",
        Value::Charset("utf-8".into()),
    ));
    op.push(Attribute::one(
        "attributes-natural-language",
        Value::Language("en".into()),
    ));
    m.groups.push(op);
    let wire = m.encode_head().unwrap();
    let (reply, _) = parse_reply(&wire, 1).unwrap();
    let p = reply.printer();
    assert!(!p.ready() && !p.is_everywhere() && p.name.is_none());
    assert_eq!(reply.job().state, None);
}

#[test]
fn a_reply_must_echo_the_id_and_open_with_the_two_attributes() {
    let wire = printer_reply(42);
    assert_eq!(parse_reply(&wire, 43).unwrap_err(), Error::Mismatch);
    let build = |first: Vec<Attribute>| {
        let mut m = Message::new((2, 0), 0, 5);
        let mut g = Group::new(GroupTag::OPERATION);
        for a in first {
            g.push(a);
        }
        m.groups.push(g);
        m.encode_head().unwrap()
    };
    let cs = Attribute::one("attributes-charset", Value::Charset("utf-8".into()));
    let nl = Attribute::one("attributes-natural-language", Value::Language("en".into()));
    assert_eq!(
        parse_reply(&build(vec![nl.clone(), cs.clone()]), 5).unwrap_err(),
        Error::BadReply
    );
    assert_eq!(
        parse_reply(&build(vec![cs.clone()]), 5).unwrap_err(),
        Error::BadReply
    );
    assert_eq!(parse_reply(&build(vec![]), 5).unwrap_err(), Error::BadReply);
    let wrong = Attribute::one("attributes-charset", Value::Keyword("utf-8".into()));
    assert_eq!(
        parse_reply(&build(vec![wrong, nl.clone()]), 5).unwrap_err(),
        Error::BadReply
    );
    // The second attribute must be the language, named and typed so.
    let other = Attribute::one("attributes-natural-languagE", Value::Language("en".into()));
    assert_eq!(
        parse_reply(&build(vec![cs.clone(), other]), 5).unwrap_err(),
        Error::BadReply
    );
    let wrong = Attribute::one("attributes-natural-language", Value::Keyword("en".into()));
    assert_eq!(
        parse_reply(&build(vec![cs.clone(), wrong]), 5).unwrap_err(),
        Error::BadReply
    );
    let text = Attribute::one("attributes-natural-language", Value::Text("en".into()));
    assert_eq!(
        parse_reply(&build(vec![cs.clone(), text]), 5).unwrap_err(),
        Error::BadReply
    );
    // The first must be named attributes-charset, whatever its type.
    let named = Attribute::one("charset", Value::Charset("utf-8".into()));
    assert_eq!(
        parse_reply(&build(vec![named, nl.clone()]), 5).unwrap_err(),
        Error::BadReply
    );
    let other_lang = Attribute::one("attributes-natural-language", Value::Language("fr".into()));
    assert!(parse_reply(&build(vec![cs.clone(), other_lang]), 5).is_ok());
    // No operation group at all.
    let mut m = Message::new((2, 0), 0, 5);
    m.groups.push(Group::new(GroupTag::PRINTER));
    assert_eq!(
        parse_reply(&m.encode_head().unwrap(), 5).unwrap_err(),
        Error::BadReply
    );
    assert!(parse_reply(&build(vec![cs, nl]), 5).is_ok());
}

#[test]
fn job_states_are_read_and_the_final_ones_named() {
    for (n, s, fin) in [
        (3, JobState::Pending, false),
        (4, JobState::PendingHeld, false),
        (5, JobState::Processing, false),
        (6, JobState::ProcessingStopped, false),
        (7, JobState::Canceled, true),
        (8, JobState::Aborted, true),
        (9, JobState::Completed, true),
        (99, JobState::Other(99), false),
    ] {
        assert_eq!(JobState::from_i32(n), s);
        assert_eq!(s.is_final(), fin);
    }
    assert!(Status(0x0508).is_server_error());
    assert!(!Status::NOT_FOUND.is_success());
}
