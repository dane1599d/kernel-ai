//! Encode then decode gives back what was encoded, for every value type, for
//! 1setOf and for collections nested and repeated.

use kaiipp::{
    Attribute, DateTime, Error, Group, GroupTag, LangString, Message, OutOfBand, Resolution, Unit,
    Value,
};

fn s(x: &str) -> String {
    x.into()
}

fn everything() -> Message {
    let mut m = Message::new((2, 0), 0x000B, 77);
    let mut op = Group::new(GroupTag::OPERATION);
    op.push(Attribute::one(
        "attributes-charset",
        Value::Charset(s("utf-8")),
    ));
    op.push(Attribute::one(
        "attributes-natural-language",
        Value::Language(s("en")),
    ));
    op.push(Attribute::one("an-int", Value::Integer(-5)));
    op.push(Attribute::one("an-enum", Value::Enum(i32::MAX)));
    op.push(Attribute::one("a-bool", Value::Boolean(false)));
    op.push(Attribute::one(
        "some-octets",
        Value::Octets(vec![0, 1, 2, 255]),
    ));
    op.push(Attribute::one("a-range", Value::Range(1, 99)));
    op.push(Attribute::one("a-uri-scheme", Value::UriScheme(s("ipps"))));
    op.push(Attribute::one(
        "a-mime",
        Value::MimeType(s("application/pdf")),
    ));
    op.push(Attribute::one("a-text", Value::Text(s("héllo wörld ☃"))));
    op.push(Attribute::one("a-name", Value::Name(s("名前"))));
    let lang = LangString {
        language: s("fr"),
        text: s("bonjour"),
    };
    op.push(Attribute::one("a-text-lang", Value::TextLang(lang.clone())));
    op.push(Attribute::one("a-name-lang", Value::NameLang(lang)));
    op.push(Attribute::one(
        "a-date",
        Value::DateTime(DateTime {
            year: 2026,
            month: 12,
            day: 6,
            hour: 9,
            minute: 30,
            second: 59,
            deci: 5,
            utc_plus: false,
            utc_hour: 8,
            utc_minute: 0,
        }),
    ));
    op.push(Attribute::one(
        "a-res",
        Value::Resolution(Resolution {
            cross: 600,
            feed: 300,
            unit: Unit::PerInch,
        }),
    ));
    op.push(Attribute::one(
        "a-res-cm",
        Value::Resolution(Resolution {
            cross: 236,
            feed: 236,
            unit: Unit::PerCm,
        }),
    ));
    for (i, o) in [
        OutOfBand::Unsupported,
        OutOfBand::Unknown,
        OutOfBand::NoValue,
        OutOfBand::NotSettable,
        OutOfBand::DeleteAttribute,
        OutOfBand::AdminDefine,
    ]
    .into_iter()
    .enumerate()
    {
        op.push(Attribute::one(&format!("oob-{i}"), Value::OutOfBand(o)));
    }
    op.push(Attribute::many(
        "a-set",
        vec![
            Value::Keyword(s("a")),
            Value::Keyword(s("b")),
            Value::Keyword(s("c")),
        ],
    ));
    m.groups.push(op);

    let mut pr = Group::new(GroupTag::PRINTER);
    let size = |x, y| {
        Value::Collection(vec![
            Attribute::one("x-dimension", Value::Integer(x)),
            Attribute::one("y-dimension", Value::Integer(y)),
        ])
    };
    let col = |x, y, t: &str| {
        Value::Collection(vec![
            Attribute::one("media-size", size(x, y)),
            Attribute::many(
                "media-type",
                vec![Value::Keyword(s(t)), Value::Keyword(s("other"))],
            ),
            Attribute::one("empty", Value::Collection(vec![])),
        ])
    };
    pr.push(Attribute::many(
        "media-col-database",
        vec![
            col(21000, 29700, "stationery"),
            col(21590, 27940, "photographic"),
        ],
    ));
    m.groups.push(pr);
    m.groups.push(Group::new(GroupTag::JOB));
    m.groups.push(Group::new(GroupTag::UNSUPPORTED));
    m.groups.push(Group::new(GroupTag::SUBSCRIPTION));
    m.groups.push(Group::new(GroupTag::EVENT));
    m
}

#[test]
fn every_value_type_round_trips() {
    let m = everything();
    let wire = m.encode_head().unwrap();
    let (back, rest) = Message::decode(&wire).unwrap();
    assert!(rest.is_empty());
    assert_eq!(back, m);
    // And once more: the encoding of what was decoded is the same bytes.
    assert_eq!(back.encode_head().unwrap(), wire);
}

#[test]
fn a_document_after_the_head_is_handed_back_whole() {
    let m = everything();
    let doc: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
    let wire = m.encode(&doc).unwrap();
    let (back, rest) = Message::decode(&wire).unwrap();
    assert_eq!(back, m);
    assert_eq!(rest, &doc[..]);
}

#[test]
fn strings_at_their_bound_pass_and_past_it_are_refused() {
    let enc = |v: Value| {
        let mut m = Message::new((2, 0), 1, 1);
        let mut g = Group::new(GroupTag::OPERATION);
        g.push(Attribute::one("x", v));
        m.groups.push(g);
        m.encode_head()
    };
    assert!(enc(Value::Text("a".repeat(1023))).is_ok());
    assert_eq!(enc(Value::Text("a".repeat(1024))), Err(Error::TooLong));
    assert!(enc(Value::Name("a".repeat(255))).is_ok());
    assert_eq!(enc(Value::Name("a".repeat(256))), Err(Error::TooLong));
    assert_eq!(enc(Value::Keyword("a".repeat(256))), Err(Error::TooLong));
    assert_eq!(enc(Value::Charset("a".repeat(64))), Err(Error::TooLong));
    // Multi-byte characters count as their bytes.
    assert_eq!(enc(Value::Name("é".repeat(128))), Err(Error::TooLong));
}

#[test]
fn a_bad_shape_is_refused_when_encoding() {
    let enc = |name: &str, values: Vec<Value>| {
        let mut m = Message::new((2, 0), 1, 1);
        let mut g = Group::new(GroupTag::OPERATION);
        g.push(Attribute {
            name: s(name),
            values,
        });
        m.groups.push(g);
        m.encode_head()
    };
    assert_eq!(enc("", vec![Value::Integer(1)]), Err(Error::EmptyName));
    assert_eq!(enc("x", vec![]), Err(Error::NoValues));
    assert_eq!(
        enc("has space", vec![Value::Integer(1)]),
        Err(Error::Control)
    );
    assert_eq!(
        enc("x", vec![Value::Boolean(true), Value::Range(5, 1)]),
        Err(Error::BadValue)
    );
    let bad_date = DateTime {
        year: 1,
        month: 13,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
        deci: 0,
        utc_plus: true,
        utc_hour: 0,
        utc_minute: 0,
    };
    assert_eq!(
        enc("x", vec![Value::DateTime(bad_date)]),
        Err(Error::BadValue)
    );
    let bad_res = Resolution {
        cross: 0,
        feed: 300,
        unit: Unit::PerInch,
    };
    assert_eq!(
        enc("x", vec![Value::Resolution(bad_res)]),
        Err(Error::BadValue)
    );
    assert_eq!(
        enc("x", vec![Value::Octets(vec![0; 65_536])]),
        Err(Error::TooLong)
    );
    let mut m = Message::new((3, 0), 1, 1);
    assert_eq!(m.encode_head(), Err(Error::BadVersion));
    m.version = (2, 0);
    m.groups.push(Group::new(GroupTag(0x08)));
    assert_eq!(m.encode_head(), Err(Error::BadDelimiter(8)));
}

#[test]
fn nesting_past_the_limit_is_refused_when_encoding() {
    let mut v = Value::Collection(vec![]);
    for _ in 0..8 {
        v = Value::Collection(vec![Attribute::one("m", v)]);
    }
    let mut m = Message::new((2, 0), 1, 1);
    let mut g = Group::new(GroupTag::OPERATION);
    g.push(Attribute::one("x", v));
    m.groups.push(g);
    // Nine deep: past the default of eight.
    assert_eq!(m.encode_head(), Err(Error::TooDeep));
}

fn put_one(v: Value) -> Result<Vec<u8>, Error> {
    let mut m = Message::new((2, 0), 1, 1);
    let mut g = Group::new(GroupTag::OPERATION);
    g.push(Attribute::one("x", v));
    m.groups.push(g);
    m.encode_head()
}

#[test]
fn octets_are_bounded_at_1023() {
    assert!(put_one(Value::Octets(vec![7; 1023])).is_ok());
    assert_eq!(put_one(Value::Octets(vec![7; 1024])), Err(Error::TooLong));
}

#[test]
fn a_utc_offset_of_plus_12_and_13_round_trips() {
    for (h, plus) in [(12u8, true), (13, true), (11, false)] {
        let d = DateTime {
            year: 2026,
            month: 12,
            day: 6,
            hour: 9,
            minute: 30,
            second: 0,
            deci: 0,
            utc_plus: plus,
            utc_hour: h,
            utc_minute: 45,
        };
        let wire = put_one(Value::DateTime(d)).unwrap();
        let (m, _) = Message::decode(&wire).unwrap();
        assert_eq!(m.groups[0].attributes[0].first(), Some(&Value::DateTime(d)));
    }
    let d = DateTime {
        year: 1,
        month: 1,
        day: 1,
        hour: 0,
        minute: 0,
        second: 0,
        deci: 0,
        utc_plus: true,
        utc_hour: 14,
        utc_minute: 0,
    };
    assert_eq!(put_one(Value::DateTime(d)), Err(Error::BadValue));
}

#[test]
fn a_mime_type_may_carry_parameters_but_not_controls_or_non_ascii() {
    let ok = "text/plain; charset=utf-8";
    let wire = put_one(Value::MimeType(ok.into())).unwrap();
    let (m, _) = Message::decode(&wire).unwrap();
    assert_eq!(
        m.groups[0].attributes[0].first(),
        Some(&Value::MimeType(ok.into()))
    );
    for bad in [
        "text/plain;\tcharset=x",
        "text/plain\r\n",
        "text/plän",
        "a\0b",
        "a\x7Fb",
    ] {
        assert_eq!(
            put_one(Value::MimeType(bad.into())),
            Err(Error::Control),
            "{bad:?}"
        );
    }
    // The other syntax types still take no space.
    assert_eq!(put_one(Value::Keyword("a b".into())), Err(Error::Control));
}
