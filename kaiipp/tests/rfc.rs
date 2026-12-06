//! RFC 8010 Appendix A's example requests and replies, byte for byte. The
//! bytes are written out as the RFC's tables give them: a tag, a name length,
//! a name, a value length, a value.

use kaiipp::ops::{Context, JobOptions, PrintJob, Sides};
use kaiipp::{Attribute, Group, GroupTag, Message, Status, Value};

/// One attribute as the wire has it.
fn e(tag: u8, name: &str, value: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    v.extend_from_slice(&(name.len() as u16).to_be_bytes());
    v.extend_from_slice(name.as_bytes());
    v.extend_from_slice(&(value.len() as u16).to_be_bytes());
    v.extend_from_slice(value);
    v
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

const PRINTER: &str = "ipp://printer.example.com/ipp/print/pinetree";

fn op_head(code: u16) -> Vec<u8> {
    cat(&[
        vec![0x01, 0x01],
        code.to_be_bytes().to_vec(),
        1u32.to_be_bytes().to_vec(),
        vec![0x01],
        e(0x47, "attributes-charset", b"utf-8"),
        e(0x48, "attributes-natural-language", b"en-us"),
    ])
}

fn a1_head() -> Vec<u8> {
    cat(&[
        op_head(0x0002),
        e(0x45, "printer-uri", PRINTER.as_bytes()),
        e(0x42, "job-name", b"foobar"),
        e(0x22, "ipp-attribute-fidelity", &[1]),
        vec![0x02],
        e(0x21, "copies", &20i32.to_be_bytes()),
        e(0x44, "sides", b"two-sided-long-edge"),
        vec![0x03],
    ])
}

fn a2() -> Vec<u8> {
    cat(&[
        vec![0x01, 0x01, 0x00, 0x00, 0, 0, 0, 1, 0x01],
        e(0x47, "attributes-charset", b"utf-8"),
        e(0x48, "attributes-natural-language", b"en-us"),
        e(0x41, "status-message", b"successful-ok"),
        vec![0x02],
        e(0x21, "job-id", &147i32.to_be_bytes()),
        e(
            0x45,
            "job-uri",
            b"ipp://printer.example.com/ipp/print/pinetree/147",
        ),
        e(0x23, "job-state", &3i32.to_be_bytes()),
        vec![0x03],
    ])
}

fn a3() -> Vec<u8> {
    let msg = b"client-error-attributes-or-values-not-supported";
    cat(&[
        vec![0x01, 0x01, 0x04, 0x0b, 0, 0, 0, 1, 0x01],
        e(0x47, "attributes-charset", b"utf-8"),
        e(0x48, "attributes-natural-language", b"en-us"),
        e(0x41, "status-message", msg),
        vec![0x05],
        e(0x21, "copies", &20i32.to_be_bytes()),
        e(0x10, "sides", &[]),
        vec![0x03],
    ])
}

fn a4() -> Vec<u8> {
    cat(&[
        vec![0x01, 0x01, 0x00, 0x01, 0, 0, 0, 1, 0x01],
        e(0x47, "attributes-charset", b"utf-8"),
        e(0x48, "attributes-natural-language", b"en-us"),
        e(
            0x41,
            "status-message",
            b"successful-ok-ignored-or-substituted-attributes",
        ),
        vec![0x05],
        e(0x21, "copies", &20i32.to_be_bytes()),
        e(0x10, "sides", &[]),
        vec![0x02],
        e(0x21, "job-id", &147i32.to_be_bytes()),
        e(
            0x45,
            "job-uri",
            b"ipp://printer.example.com/ipp/print/pinetree/147",
        ),
        e(0x23, "job-state", &3i32.to_be_bytes()),
        vec![0x03],
    ])
}

fn a5() -> Vec<u8> {
    cat(&[
        op_head(0x0003),
        e(0x45, "printer-uri", PRINTER.as_bytes()),
        e(0x45, "document-uri", b"ftp://foo.example.com/foo"),
        e(0x42, "job-name", b"foobar"),
        vec![0x02],
        e(0x21, "copies", &1i32.to_be_bytes()),
        vec![0x03],
    ])
}

fn a6() -> Vec<u8> {
    cat(&[
        op_head(0x0005),
        e(0x45, "printer-uri", PRINTER.as_bytes()),
        vec![0x03],
    ])
}

#[test]
fn a1_print_job_is_built_byte_for_byte() {
    let ctx = Context {
        version: (1, 1),
        language: "en-us".into(),
        request_id: 1,
    };
    let mut job = PrintJob::new(PRINTER);
    job.job_name = Some("foobar".into());
    job.fidelity = Some(true);
    job.options = JobOptions {
        copies: Some(20),
        sides: Some(Sides::TwoSidedLongEdge),
        ..JobOptions::default()
    };
    let head = job.build(&ctx).unwrap().encode_head().unwrap();
    assert_eq!(head, a1_head());
    // With the document after it.
    let whole = job.build(&ctx).unwrap().encode(b"%PDF-1.4 ...").unwrap();
    assert_eq!(whole, [a1_head(), b"%PDF-1.4 ...".to_vec()].concat());
}

#[test]
fn a1_decodes_to_what_was_asked_and_leaves_the_document() {
    let mut wire = a1_head();
    wire.extend_from_slice(b"%PDF-1.4 body");
    let (m, rest) = Message::decode(&wire).unwrap();
    assert_eq!(rest, b"%PDF-1.4 body");
    assert_eq!((m.version, m.code, m.request_id), ((1, 1), 2, 1));
    let op = m.group(GroupTag::OPERATION).unwrap();
    assert_eq!(
        op.get("printer-uri").unwrap().first(),
        Some(&Value::Uri(PRINTER.into()))
    );
    assert_eq!(
        op.get("job-name").unwrap().first(),
        Some(&Value::Name("foobar".into()))
    );
    assert_eq!(
        op.get("ipp-attribute-fidelity").unwrap().first(),
        Some(&Value::Boolean(true))
    );
    let job = m.group(GroupTag::JOB).unwrap();
    assert_eq!(
        job.get("copies").unwrap().first(),
        Some(&Value::Integer(20))
    );
    assert_eq!(
        job.get("sides").unwrap().first(),
        Some(&Value::Keyword("two-sided-long-edge".into()))
    );
}

#[test]
fn a2_a3_a4_replies_decode_and_encode_back_to_the_same_bytes() {
    for wire in [a2(), a3(), a4(), a5(), a6(), a1_head()] {
        let (m, rest) = Message::decode(&wire).unwrap();
        assert!(rest.is_empty());
        assert_eq!(m.encode_head().unwrap(), wire);
    }
}

#[test]
fn a2_reply_reads_as_a_job() {
    let wire = a2();
    let (reply, rest) = kaiipp::reply::parse_reply(&wire, 1).unwrap();
    assert!(rest.is_empty());
    assert_eq!(reply.status, Status::OK);
    assert!(reply.status.is_success());
    assert_eq!(reply.status_message.as_deref(), Some("successful-ok"));
    let job = reply.job();
    assert_eq!(job.id, Some(147));
    assert_eq!(
        job.uri.as_deref(),
        Some("ipp://printer.example.com/ipp/print/pinetree/147")
    );
    assert_eq!(job.state, Some(kaiipp::JobState::Pending));
    assert!(!job.state.unwrap().is_final());
}

#[test]
fn a3_failure_names_what_was_not_supported() {
    let (reply, _) = kaiipp::reply::parse_reply(&a3(), 1).unwrap();
    assert_eq!(reply.status, Status::ATTRIBUTES_OR_VALUES_NOT_SUPPORTED);
    assert!(reply.status.is_client_error());
    let un = reply.message.group(GroupTag::UNSUPPORTED).unwrap();
    assert_eq!(un.get("copies").unwrap().first(), Some(&Value::Integer(20)));
    assert_eq!(
        un.get("sides").unwrap().first(),
        Some(&Value::OutOfBand(kaiipp::OutOfBand::Unsupported))
    );
    assert_eq!(reply.job().id, None);
}

#[test]
fn a4_success_with_ignored_attributes_has_both_groups() {
    let (reply, _) = kaiipp::reply::parse_reply(&a4(), 1).unwrap();
    assert_eq!(reply.status, Status::OK_IGNORED_OR_SUBSTITUTED);
    assert!(reply.status.is_success());
    assert_eq!(reply.job().id, Some(147));
    assert!(reply.message.group(GroupTag::UNSUPPORTED).is_some());
}

#[test]
fn a5_and_a6_are_plain_messages_the_model_can_hold() {
    let (m, _) = Message::decode(&a5()).unwrap();
    assert_eq!(m.code, 3);
    assert_eq!(
        m.find(GroupTag::OPERATION, "document-uri")
            .unwrap()
            .first()
            .unwrap()
            .as_str(),
        Some("ftp://foo.example.com/foo")
    );
    let mut built = Message::new((1, 1), 5, 1);
    let mut g = Group::new(GroupTag::OPERATION);
    g.push(Attribute::one(
        "attributes-charset",
        Value::Charset("utf-8".into()),
    ));
    g.push(Attribute::one(
        "attributes-natural-language",
        Value::Language("en-us".into()),
    ));
    g.push(Attribute::one("printer-uri", Value::Uri(PRINTER.into())));
    built.groups.push(g);
    assert_eq!(built.encode_head().unwrap(), a6());
}

#[test]
fn a_collection_reads_as_its_members() {
    // media-col = { media-size = { x-dimension 21000, y-dimension 29700 },
    //               media-type = "stationery" }, from RFC 8010 3.1.6's shape.
    let wire = cat(&[
        vec![0x02, 0x00, 0x00, 0x04, 0, 0, 0, 7, 0x02],
        e(0x34, "media-col", &[]),
        e(0x4A, "", b"media-size"),
        e(0x34, "", &[]),
        e(0x4A, "", b"x-dimension"),
        e(0x21, "", &21000i32.to_be_bytes()),
        e(0x4A, "", b"y-dimension"),
        e(0x21, "", &29700i32.to_be_bytes()),
        e(0x37, "", &[]),
        e(0x4A, "", b"media-type"),
        e(0x44, "", b"stationery"),
        e(0x37, "", &[]),
        vec![0x03],
    ]);
    let (m, rest) = Message::decode(&wire).unwrap();
    assert!(rest.is_empty());
    let col = m
        .find(GroupTag::JOB, "media-col")
        .unwrap()
        .first()
        .unwrap()
        .as_collection()
        .unwrap();
    assert_eq!(col.len(), 2);
    assert_eq!(col[0].name, "media-size");
    let size = col[0].first().unwrap().as_collection().unwrap();
    assert_eq!(size[0].first(), Some(&Value::Integer(21000)));
    assert_eq!(size[1].first(), Some(&Value::Integer(29700)));
    assert_eq!(col[1].first().unwrap().as_str(), Some("stationery"));
    assert_eq!(m.encode_head().unwrap(), wire);
}
