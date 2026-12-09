use kaidoc::xml::{Event, Ns, Reader};
use kaidoc::{Error, Limits};

/// Every event as a line: `<local`, `@name=value`, `>local`, `"text`.
fn dump(src: &str) -> Result<Vec<String>, Error> {
    let mut xml = Reader::new(src.as_bytes(), Limits::default())?;
    let mut out = Vec::new();
    while let Some(event) = xml.event()? {
        match event {
            Event::Start(tag) => {
                out.push(format!("<{:?}:{}", tag.ns, tag.local));
                for a in &tag.attrs {
                    out.push(format!("@{:?}:{}={}", a.ns, a.local, a.value));
                }
            }
            Event::End(ns, local) => out.push(format!(">{ns:?}:{local}")),
            Event::Text(t) => out.push(format!("\"{t}")),
        }
    }
    Ok(out)
}

#[test]
fn elements_attributes_and_text() {
    let got = dump(
        "\u{FEFF}<?xml version='1.0' encoding='utf-8'?><!-- c --><a x='1' y=\"&lt;2&gt;\"><b/>t&amp;<![CDATA[<c>]]><?pi z?></a>\n",
    )
    .unwrap();
    assert_eq!(
        got,
        [
            "<None:a",
            "@None:x=1",
            "@None:y=<2>",
            "<None:b",
            ">None:b",
            "\"t&",
            "\"<c>",
            ">None:a"
        ]
    );
}

#[test]
fn namespaces_resolve_by_scope() {
    let got = dump(
        r#"<a xmlns="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:t="urn:oasis:names:tc:opendocument:xmlns:table:1.0">
        <b t:k="1" k="2" xml:space="preserve"/><t:c xmlns:t="urn:other"><t:d/></t:c><t:e/></a>"#,
    )
    .unwrap();
    let kinds: Vec<&str> = got
        .iter()
        .filter(|l| !l.starts_with('"'))
        .map(String::as_str)
        .collect();
    assert_eq!(
        kinds,
        [
            "<Text:a",
            "<Text:b",
            "@Table:k=1",
            "@None:k=2",
            "@Xml:space=preserve",
            ">Text:b",
            "<Other:c",
            "<Other:d",
            ">Other:d",
            ">Other:c",
            "<Table:e",
            ">Table:e",
            ">Text:a"
        ]
    );
}

#[test]
fn entities_that_are_not_built_in_are_refused() {
    for src in [
        "<a>&foo;</a>",
        "<a>&amp</a>",
        "<a>&#0;</a>",
        "<a>&#x110000;</a>",
        "<a>&#xD800;</a>",
        "<a>&#+65;</a>",
        "<a>&;</a>",
        "<a b='&nope;'/>",
    ] {
        assert_eq!(dump(src), Err(Error::BadEntity), "{src}");
    }
    // An entity's text is never read again: this is the text `&lt;!ENTITY`.
    assert_eq!(dump("<a>&amp;lt;!ENTITY</a>").unwrap()[1], "\"&lt;!ENTITY");
}

#[test]
fn a_doctype_is_refused_wherever_it_stands() {
    let laughs = r#"<?xml version="1.0"?><!DOCTYPE lolz [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;">]><lolz>&lol2;</lolz>"#;
    assert_eq!(dump(laughs), Err(Error::Doctype));
    assert_eq!(dump("<!doctype html><a/>"), Err(Error::Doctype));
    assert_eq!(dump("<a><!DOCTYPE x></a>"), Err(Error::Doctype));
    assert_eq!(
        dump("<a><!ENTITY x 'y'></a>"),
        Err(Error::Malformed("markup declaration"))
    );
}

#[test]
fn ill_formed_xml_has_names() {
    let cases: [(&str, Error); 14] = [
        ("<a>", Error::Truncated),
        ("<a><b></b>", Error::Truncated),
        ("<a", Error::Truncated),
        ("<a b='1", Error::Truncated),
        ("<a><!-- x </a>", Error::Truncated),
        ("<a><![CDATA[x</a>", Error::Truncated),
        ("", Error::Truncated),
        ("<a></b>", Error::Mismatched),
        ("</a>", Error::Mismatched),
        ("<a><b></a></b>", Error::Mismatched),
        ("<a:b></a:c>", Error::Malformed("unbound namespace prefix")),
        ("<a/><b/>", Error::Malformed("a second root element")),
        ("x<a/>", Error::Malformed("text outside the root element")),
        ("<a x='1' x='2'/>", Error::Malformed("duplicate attribute")),
    ];
    for (src, want) in cases {
        assert_eq!(dump(src), Err(want), "{src:?}");
    }
    for src in [
        "<a b=1/>",
        "<a b/>",
        "<a b='<'/>",
        "<a b='1'c='2'/>",
        "<>",
        "<1a/>",
        "<a></a x>",
        "<a/>junk",
    ] {
        assert!(
            matches!(dump(src), Err(Error::Malformed(_))),
            "{src:?}: {:?}",
            dump(src)
        );
    }
}

#[test]
fn encodings_and_bytes() {
    assert_eq!(
        Reader::new(b"<a>\xFF</a>", Limits::default()).err(),
        Some(Error::BadUtf8)
    );
    assert_eq!(
        Reader::new(b"\xFF\xFE<\0a\0/\0>\0", Limits::default()).err(),
        Some(Error::BadUtf8)
    );
    let utf16 = r#"<?xml version="1.0" encoding="UTF-16"?><a/>"#;
    assert_eq!(dump(utf16), Err(Error::Unsupported("encoding")));
    assert!(dump(r#"<?xml version="1.0"?><a>é</a>"#).is_ok());
}

#[test]
fn ceilings() {
    let deep = "<a>".repeat(101);
    assert_eq!(dump(&deep), Err(Error::TooBig("depth")));
    let ok = format!("{}{}", "<a>".repeat(100), "</a>".repeat(100));
    assert!(dump(&ok).is_ok());
    let many: String = (0..65).map(|i| format!(" k{i}='v'")).collect();
    assert_eq!(
        dump(&format!("<a{many}/>")),
        Err(Error::TooBig("attributes"))
    );
    assert_eq!(
        dump(&format!("<{}/>", "n".repeat(300))),
        Err(Error::TooBig("name"))
    );
    let binds: String = (0..300).map(|i| format!(" xmlns:p{i}='u'")).collect();
    let limits = Limits {
        max_attrs: 1000,
        ..Limits::default()
    };
    let src = format!("<a{binds}/>");
    let mut xml = Reader::new(src.as_bytes(), limits).unwrap();
    assert_eq!(xml.event().err(), Some(Error::TooBig("namespaces")));
    let small = Limits {
        max_part: 10,
        ..Limits::default()
    };
    assert_eq!(
        Reader::new(b"<a>0123456789</a>", small).err(),
        Some(Error::TooBig("part"))
    );
    let _ = Ns::None;
}

#[test]
fn character_references_are_digits_and_nothing_else() {
    for src in [
        "<a>&#x+41;</a>",
        "<a>&#+65;</a>",
        "<a>&#x;</a>",
        "<a>&#;</a>",
        "<a>&#x4g;</a>",
        "<a>&#-1;</a>",
        "<a>&#x 41;</a>",
        "<a>&#xFFFE;</a>",
        "<a>&#1;</a>",
    ] {
        assert_eq!(dump(src), Err(Error::BadEntity), "{src}");
    }
    assert_eq!(dump("<a>&#x41;&#66;&#x9;&#10;</a>").unwrap()[1], "\"AB\t\n");
}

#[test]
fn characters_xml_does_not_allow_are_refused_wherever_they_stand() {
    for src in [
        "<a>\0</a>",
        "<a>\u{1}</a>",
        "<a b='\u{8}'/>",
        "<a><![CDATA[\u{1F}]]></a>",
        "<a><!-- \u{2} --></a>",
        "<a>\u{FFFE}</a>",
        "<a b='\u{FFFF}'/>",
        "<a\u{0}/>",
    ] {
        assert!(matches!(dump(src), Err(Error::Malformed(_))), "{src:?}");
    }
    assert!(dump("<a>\t\n\r \u{7F}\u{FFFD}</a>").is_ok());
}

#[test]
fn the_same_attribute_under_two_prefixes_is_a_duplicate() {
    let text = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
    let dup = format!("<a xmlns:p='{text}' xmlns:q='{text}' p:x='1' q:x='2'/>");
    assert_eq!(dump(&dup), Err(Error::Malformed("duplicate attribute")));
    let table = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
    let ok = format!("<a xmlns:p='{text}' xmlns:q='{table}' p:x='1' q:x='2' x='3'/>");
    assert!(dump(&ok).is_ok());
}

#[test]
fn xmlns_empty_removes_the_default_and_cannot_unbind_a_prefix() {
    let text = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
    let got = dump(&format!("<a xmlns='{text}'><b xmlns=''><c/></b></a>")).unwrap();
    assert_eq!(
        got,
        [
            "<Text:a", "<None:b", "<None:c", ">None:c", ">None:b", ">Text:a"
        ]
    );
    assert_eq!(
        dump("<a xmlns:p=''/>"),
        Err(Error::Malformed("a prefix bound to nothing"))
    );
}

#[test]
fn line_ends_and_attribute_spaces_are_normalised_and_references_are_not() {
    let got =
        dump("<a b='1\t2\r\n3\n4\r5&#9;&#13;'>x\r\ny\rz\n<![CDATA[p\r\nq]]>&#13;</a>").unwrap();
    assert_eq!(got[1], "@None:b=1 2 3 4 5\t\r");
    assert_eq!(got[2], "\"x\ny\nz\n");
    assert_eq!(got[3], "\"p\nq");
    assert_eq!(got[4], "\"\r");
}

#[test]
fn an_attribute_value_over_the_ceiling_reads_as_absent() {
    let long = |n: usize| format!("<a b='{}' c='1'/>", "v".repeat(n));
    assert_eq!(
        dump(&long(4096)).unwrap()[1],
        format!("@None:b={}", "v".repeat(4096))
    );
    // The element still parses, and the value is not there to be read.
    assert_eq!(
        dump(&long(4097)).unwrap(),
        ["<None:a", "@None:c=1", ">None:a"]
    );
    // Not even unescaped: this entity is bad, and unread.
    let bad = format!("<a b='{}&nope;' c='1'/>", "v".repeat(5000));
    assert!(dump(&bad).is_ok());
    // A namespace URI that long is no namespace of ours.
    let uri = format!("<a xmlns:p='{}' p:x='1'/>", "u".repeat(5000));
    assert_eq!(dump(&uri).unwrap(), ["<None:a", "@Other:x=1", ">None:a"]);
}

#[test]
fn attributes_of_different_unknown_namespaces_are_not_duplicates() {
    let ok = "<a xmlns:p='urn:one' xmlns:q='urn:two' p:x='1' q:x='2'/>";
    assert_eq!(dump(ok).unwrap().len(), 4);
}

#[test]
fn transitional_and_strict_names_of_one_namespace_are_not_duplicates() {
    // `r:id` and `s:id` bound to the two names of the relationships
    // namespace fold into one `Ns`, but are two attributes.
    let two = "<a xmlns:r='http://schemas.openxmlformats.org/officeDocument/2006/relationships' \
               xmlns:s='http://purl.oclc.org/ooxml/officeDocument/relationships' r:id='1' s:id='2'/>";
    assert_eq!(
        dump(two).unwrap(),
        ["<None:a", "@DocRels:id=1", "@DocRels:id=2", ">None:a"]
    );
    // Two prefixes of the same one are still a duplicate.
    for uri in [
        "http://schemas.openxmlformats.org/officeDocument/2006/relationships",
        "http://purl.oclc.org/ooxml/officeDocument/relationships",
    ] {
        let dup = format!("<a xmlns:r='{uri}' xmlns:s='{uri}' r:id='1' s:id='2'/>");
        assert_eq!(dump(&dup), Err(Error::Malformed("duplicate attribute")));
    }
}

#[test]
fn a_value_past_the_ceiling_is_reported_as_dropped() {
    let limits = Limits {
        max_value: 4,
        ..Limits::default()
    };
    let src = "<a r='12345' s='1' xml:lang='toolong'/>";
    let mut xml = Reader::new(src.as_bytes(), limits).unwrap();
    let Some(Event::Start(tag)) = xml.event().unwrap() else {
        panic!("no start");
    };
    assert_eq!(tag.attr(Ns::None, "r"), None);
    assert!(tag.was_dropped(Ns::None, "r"));
    assert!(tag.was_dropped(Ns::Xml, "lang"));
    assert!(!tag.was_dropped(Ns::None, "s"));
    assert_eq!(tag.attr(Ns::None, "s"), Some("1"));
}
