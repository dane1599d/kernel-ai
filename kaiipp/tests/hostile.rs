//! Hostile bytes: a length past the end, an unknown tag, a collection that
//! never closes, limits passed, strings with control characters. Each is an
//! error, never a panic, and never a large allocation for a small input.

use kaiipp::{Attribute, Error, Group, GroupTag, Limits, Message, Value};

fn e(tag: u8, name: &str, value: &[u8]) -> Vec<u8> {
    let mut v = vec![tag];
    v.extend_from_slice(&(name.len() as u16).to_be_bytes());
    v.extend_from_slice(name.as_bytes());
    v.extend_from_slice(&(value.len() as u16).to_be_bytes());
    v.extend_from_slice(value);
    v
}

/// A version, a code, an id, then these parts, then the end tag.
fn msg(parts: &[Vec<u8>]) -> Vec<u8> {
    let mut v = vec![2, 0, 0, 0xB, 0, 0, 0, 1];
    for p in parts {
        v.extend_from_slice(p);
    }
    v.push(0x03);
    v
}

fn op() -> Vec<u8> {
    vec![0x01]
}

fn decode(b: &[u8]) -> Result<Message, Error> {
    Message::decode(b).map(|(m, _)| m)
}

fn good() -> Vec<u8> {
    msg(&[
        op(),
        e(0x47, "attributes-charset", b"utf-8"),
        e(0x48, "attributes-natural-language", b"en"),
        e(0x44, "requested-attributes", b"all"),
        e(0x44, "", b"printer-name"),
        vec![0x04],
        e(0x34, "media-col", &[]),
        e(0x4A, "", b"media-size"),
        e(0x34, "", &[]),
        e(0x4A, "", b"x-dimension"),
        e(0x21, "", &[0, 0, 82, 8]),
        e(0x37, "", &[]),
        e(0x37, "", &[]),
    ])
}

#[test]
fn the_good_message_is_good() {
    let m = decode(&good()).unwrap();
    assert_eq!(m.groups.len(), 2);
}

#[test]
fn every_strict_prefix_is_refused() {
    let w = good();
    for n in 0..w.len() {
        assert!(
            decode(&w[..n]).is_err(),
            "prefix {n} of {} was taken",
            w.len()
        );
    }
}

#[test]
fn a_length_past_the_end_of_the_message_is_refused() {
    // A value length of 0xFFFF with a few bytes after it.
    let mut w = vec![
        2, 0, 0, 0xB, 0, 0, 0, 1, 0x01, 0x47, 0, 1, b'x', 0xFF, 0xFF, 1, 2, 3, 0x03,
    ];
    assert_eq!(decode(&w), Err(Error::BadLength)); // 0xFFFF is no signed short
    w = vec![
        2, 0, 0, 0xB, 0, 0, 0, 1, 0x01, 0x47, 0, 1, b'x', 0x7F, 0xFF, 1, 2, 3, 0x03,
    ];
    assert_eq!(decode(&w), Err(Error::LengthPastEnd));
    // A name length past the end.
    w = vec![2, 0, 0, 0xB, 0, 0, 0, 1, 0x01, 0x47, 0x7F, 0xFF, b'x', 0x03];
    assert_eq!(decode(&w), Err(Error::LengthPastEnd));
    // A name length of 0x8000 or more is not a length.
    w = vec![2, 0, 0, 0xB, 0, 0, 0, 1, 0x01, 0x47, 0x80, 0x00, 0x03];
    assert_eq!(decode(&w), Err(Error::BadLength));
    // A value that is two bytes longer than what is left (one longer would
    // take the end tag as a byte of the value, and then find no end).
    let mut w = msg(&[op(), e(0x30, "x", b"abc")]);
    let n = w.len();
    w[n - 5] = 5; // the value length, low byte
    assert_eq!(decode(&w), Err(Error::LengthPastEnd));
    w[n - 5] = 4;
    assert_eq!(decode(&w), Err(Error::Truncated));
    // A length field cut in half.
    assert_eq!(
        decode(&[2, 0, 0, 0xB, 0, 0, 0, 1, 0x01, 0x47, 0x00]),
        Err(Error::Truncated)
    );
}

#[test]
fn a_header_that_is_short_or_foreign_is_refused() {
    assert_eq!(decode(&[]), Err(Error::Truncated));
    assert_eq!(decode(&[2, 0, 0, 0xB, 0, 0, 0]), Err(Error::Truncated));
    assert_eq!(decode(&[2, 0, 0, 0xB, 0, 0, 0, 1]), Err(Error::Truncated));
    for v in [0u8, 3, 4, 0x7F, 0xFF] {
        assert_eq!(
            decode(&[v, 0, 0, 0xB, 0, 0, 0, 1, 3]),
            Err(Error::BadVersion)
        );
    }
    assert!(decode(&[1, 0, 0, 0xB, 0, 0, 0, 1, 3]).is_ok());
    assert!(decode(&[2, 2, 0, 0xB, 0, 0, 0, 1, 3]).is_ok());
}

#[test]
fn an_unknown_value_tag_is_refused() {
    for tag in [
        0x11u8,
        0x14,
        0x18,
        0x20,
        0x24,
        0x2F,
        0x34 + 0x0C,
        0x38,
        0x40,
        0x43,
        0x4B,
        0x4F,
        0x7F,
        0x80,
        0xFF,
    ] {
        let w = msg(&[op(), e(tag, "x", &[])]);
        assert_eq!(decode(&w), Err(Error::BadValueTag(tag)), "tag {tag:#x}");
    }
    // End-collection and member-name outside a collection are not values.
    assert_eq!(
        decode(&msg(&[op(), e(0x37, "x", &[])])),
        Err(Error::BadValueTag(0x37))
    );
    assert_eq!(
        decode(&msg(&[op(), e(0x4A, "x", b"m")])),
        Err(Error::BadValueTag(0x4A))
    );
}

#[test]
fn a_delimiter_that_is_not_a_group_is_refused() {
    for t in [0x00u8, 0x08, 0x09, 0x0A, 0x0F] {
        assert_eq!(decode(&msg(&[vec![t]])), Err(Error::BadDelimiter(t)));
    }
    // Inside a collection a delimiter means it never closed.
    let w = msg(&[op(), e(0x34, "c", &[]), vec![0x04]]);
    assert_eq!(decode(&w), Err(Error::UnclosedCollection));
}

#[test]
fn a_collection_that_never_closes_is_refused() {
    // Open, with members, then the end tag of the message.
    let w = msg(&[
        op(),
        e(0x34, "c", &[]),
        e(0x4A, "", b"m"),
        e(0x21, "", &[0, 0, 0, 1]),
    ]);
    assert_eq!(decode(&w), Err(Error::UnclosedCollection));
    // Open and then nothing but the end of the bytes.
    let mut w = vec![2, 0, 0, 0xB, 0, 0, 0, 1, 0x01];
    w.extend(e(0x34, "c", &[]));
    assert_eq!(decode(&w), Err(Error::UnclosedCollection));
    // Nested: the inner closes, the outer does not.
    let w = msg(&[
        op(),
        e(0x34, "c", &[]),
        e(0x4A, "", b"m"),
        e(0x34, "", &[]),
        e(0x37, "", &[]),
    ]);
    assert_eq!(decode(&w), Err(Error::UnclosedCollection));
    // A thousand opens and no close.
    let mut parts = vec![op(), e(0x34, "c", &[])];
    for _ in 0..1000 {
        parts.push(e(0x4A, "", b"m"));
        parts.push(e(0x34, "", &[]));
    }
    assert_eq!(decode(&msg(&parts)), Err(Error::TooDeep));
}

#[test]
fn a_collection_with_a_wrong_part_is_refused() {
    let c = e(0x34, "c", &[]);
    let end = e(0x37, "", &[]);
    // Not a member name where one belongs.
    assert_eq!(
        decode(&msg(&[
            op(),
            c.clone(),
            e(0x21, "", &[0, 0, 0, 1]),
            end.clone()
        ])),
        Err(Error::BadMember)
    );
    // A member name that carries an attribute name.
    assert_eq!(
        decode(&msg(&[
            op(),
            c.clone(),
            e(0x4A, "n", b"m"),
            e(0x21, "", &[0, 0, 0, 1]),
            end.clone()
        ])),
        Err(Error::BadMember)
    );
    // A member with no value.
    assert_eq!(
        decode(&msg(&[op(), c.clone(), e(0x4A, "", b"m"), end.clone()])),
        Err(Error::BadMember)
    );
    assert_eq!(
        decode(&msg(&[
            op(),
            c.clone(),
            e(0x4A, "", b"m"),
            e(0x4A, "", b"n"),
            e(0x21, "", &[0; 4]),
            end.clone()
        ])),
        Err(Error::BadMember)
    );
    // A member value that has a name of its own.
    assert_eq!(
        decode(&msg(&[
            op(),
            c.clone(),
            e(0x4A, "", b"m"),
            e(0x21, "oops", &[0; 4]),
            end.clone()
        ])),
        Err(Error::BadMember)
    );
    // A member with an empty name.
    assert_eq!(
        decode(&msg(&[
            op(),
            c.clone(),
            e(0x4A, "", b""),
            e(0x21, "", &[0; 4]),
            end.clone()
        ])),
        Err(Error::EmptyName)
    );
    // An end-collection that has a name or a value.
    assert_eq!(
        decode(&msg(&[op(), c.clone(), e(0x37, "n", &[])])),
        Err(Error::BadLength)
    );
    assert_eq!(
        decode(&msg(&[op(), c.clone(), e(0x37, "", &[1])])),
        Err(Error::BadLength)
    );
    // A begin-collection that has a value.
    assert_eq!(
        decode(&msg(&[op(), e(0x34, "c", &[1]), end])),
        Err(Error::BadLength)
    );
}

#[test]
fn nesting_past_the_limit_is_refused_and_does_not_recurse_far() {
    let nest = |depth: usize| {
        let mut parts = vec![op(), e(0x34, "c", &[])];
        for _ in 1..depth {
            parts.push(e(0x4A, "", b"m"));
            parts.push(e(0x34, "", &[]));
        }
        for _ in 0..depth {
            parts.push(e(0x37, "", &[]));
        }
        msg(&parts)
    };
    assert!(decode(&nest(8)).is_ok());
    assert_eq!(decode(&nest(9)), Err(Error::TooDeep));
    let small = Limits {
        max_depth: 2,
        ..Limits::default()
    };
    assert!(Message::decode_with(&nest(2), &small).is_ok());
    assert_eq!(
        Message::decode_with(&nest(3), &small).map(|_| ()),
        Err(Error::TooDeep)
    );
    // A limit set absurdly high still stops at 32; 30,000 levels is no stack.
    let huge = Limits {
        max_depth: usize::MAX,
        ..Limits::default()
    };
    assert_eq!(
        Message::decode_with(&nest(33), &huge).map(|_| ()),
        Err(Error::TooDeep)
    );
    assert_eq!(
        Message::decode_with(&nest(30_000), &huge).map(|_| ()),
        Err(Error::TooDeep)
    );
}

#[test]
fn too_many_attributes_values_or_groups_is_refused() {
    let attrs = |n: usize| {
        let mut parts = vec![op()];
        for i in 0..n {
            parts.push(e(0x21, &format!("a{i}"), &[0; 4]));
        }
        msg(&parts)
    };
    let lim = Limits {
        max_attributes: 100,
        ..Limits::default()
    };
    assert!(Message::decode_with(&attrs(100), &lim).is_ok());
    assert_eq!(
        Message::decode_with(&attrs(101), &lim).map(|_| ()),
        Err(Error::TooMany)
    );
    assert_eq!(decode(&attrs(5000)), Err(Error::TooMany));
    // One attribute with a hundred thousand values.
    let mut parts = vec![op(), e(0x21, "x", &[0; 4])];
    for _ in 0..100_000 {
        parts.push(e(0x21, "", &[0; 4]));
    }
    assert_eq!(decode(&msg(&parts)), Err(Error::TooMany));
    // Members count as attributes too.
    let mut parts = vec![op(), e(0x34, "c", &[])];
    for i in 0..200 {
        parts.push(e(0x4A, "", format!("m{i}").as_bytes()));
        parts.push(e(0x21, "", &[0; 4]));
    }
    parts.push(e(0x37, "", &[]));
    assert_eq!(
        Message::decode_with(&msg(&parts), &lim).map(|_| ()),
        Err(Error::TooMany)
    );
    // Groups.
    let groups = msg(&vec![vec![0x04]; 17]);
    assert_eq!(decode(&groups), Err(Error::TooMany));
    assert!(decode(&msg(&vec![vec![0x04]; 16])).is_ok());
}

#[test]
fn values_with_the_wrong_length_or_content_are_refused() {
    let one = |tag: u8, v: &[u8]| decode(&msg(&[op(), e(tag, "x", v)])).map(|_| ());
    assert_eq!(one(0x21, &[0; 3]), Err(Error::BadLength));
    assert_eq!(one(0x21, &[0; 5]), Err(Error::BadLength));
    assert_eq!(one(0x23, &[]), Err(Error::BadLength));
    assert_eq!(one(0x22, &[]), Err(Error::BadLength));
    assert_eq!(one(0x22, &[0, 0]), Err(Error::BadLength));
    assert_eq!(one(0x22, &[2]), Err(Error::BadValue));
    assert_eq!(one(0x22, &[0xFF]), Err(Error::BadValue));
    assert_eq!(one(0x31, &[0; 10]), Err(Error::BadLength));
    assert_eq!(
        one(0x31, &[7, 0xEA, 13, 1, 0, 0, 0, 0, b'+', 0, 0]),
        Err(Error::BadValue)
    ); // month 13
    assert_eq!(
        one(0x31, &[7, 0xEA, 12, 1, 0, 0, 0, 0, b'?', 0, 0]),
        Err(Error::BadValue)
    ); // direction
    assert!(one(0x31, &[7, 0xEA, 12, 1, 0, 0, 0, 0, b'+', 0, 0]).is_ok());
    assert_eq!(one(0x32, &[0; 8]), Err(Error::BadLength));
    assert_eq!(
        one(0x32, &[0, 0, 2, 0x58, 0, 0, 2, 0x58, 5]),
        Err(Error::BadValue)
    ); // unit 5
    assert_eq!(
        one(0x32, &[0, 0, 0, 0, 0, 0, 2, 0x58, 3]),
        Err(Error::BadValue)
    ); // zero cross
    assert_eq!(one(0x33, &[0, 0, 0, 5, 0, 0, 0, 1]), Err(Error::BadValue)); // 5 to 1
    assert_eq!(one(0x33, &[0; 4]), Err(Error::BadLength));
    // Out-of-band values carry nothing.
    for t in [0x10u8, 0x12, 0x13, 0x15, 0x16, 0x17] {
        assert!(one(t, &[]).is_ok());
        assert_eq!(one(t, &[0]), Err(Error::BadLength));
    }
    // A language string whose inner lengths do not fill the value.
    assert_eq!(
        one(0x35, &[0, 2, b'e', b'n', 0, 1, b'a', b'b']),
        Err(Error::BadLength)
    ); // a spare byte
    assert_eq!(
        one(0x35, &[0, 2, b'e', b'n', 0, 5, b'a']),
        Err(Error::BadLength)
    ); // text runs out
    assert_eq!(one(0x36, &[0, 9, b'e']), Err(Error::BadLength)); // language runs out
    assert_eq!(one(0x36, &[0]), Err(Error::BadLength));
    assert!(one(0x35, &[0, 2, b'e', b'n', 0, 1, b'a']).is_ok());
}

#[test]
fn an_attribute_with_no_attribute_before_it_is_refused() {
    // Before any group.
    assert_eq!(
        decode(&msg(&[e(0x21, "x", &[0; 4])])),
        Err(Error::OrphanValue)
    );
    // An additional value first in its group.
    assert_eq!(
        decode(&msg(&[op(), e(0x21, "", &[0; 4])])),
        Err(Error::OrphanValue)
    );
    // An additional value right after a new group opens.
    assert_eq!(
        decode(&msg(&[
            op(),
            e(0x21, "x", &[0; 4]),
            vec![0x04],
            e(0x21, "", &[0; 4])
        ])),
        Err(Error::OrphanValue)
    );
}

#[test]
fn bad_text_is_refused_or_made_harmless() {
    let one = |tag: u8, name: &str, v: &[u8]| decode(&msg(&[op(), e(tag, name, v)]));
    // Not UTF-8.
    assert_eq!(
        one(0x44, "x", &[0xFF, 0xFE]).map(|_| ()),
        Err(Error::BadUtf8)
    );
    assert_eq!(
        one(0x41, "x", &[b'a', 0xC0, 0x80]).map(|_| ()),
        Err(Error::BadUtf8)
    );
    assert_eq!(
        decode(&msg(&[op(), e(0x44, "", b"x")])).map(|_| ()),
        Err(Error::OrphanValue)
    );
    // Control characters in a name, and in the syntax types.
    assert_eq!(one(0x44, "a\nb", b"v").map(|_| ()), Err(Error::Control));
    for bad in ["a\r\nb", "a\0b", "a\x7Fb", "a\u{85}b"] {
        for tag in [0x44u8, 0x45, 0x46, 0x47, 0x48, 0x49] {
            assert_eq!(
                one(tag, "x", bad.as_bytes()).map(|_| ()),
                Err(Error::Control),
                "{tag:#x}"
            );
        }
    }
    // In free text each control character becomes U+FFFD.
    for tag in [0x41u8, 0x42] {
        let m = one(tag, "x", b"a\r\nb\0c").unwrap();
        let v = m.groups[0].attributes[0].first().unwrap();
        assert_eq!(v.as_str(), Some("a\u{FFFD}\u{FFFD}b\u{FFFD}c"));
    }
    let m = one(0x35, "x", &[0, 2, b'e', b'n', 0, 3, b'a', b'\n', b'b']).unwrap();
    assert_eq!(
        m.groups[0].attributes[0].first().unwrap().as_str(),
        Some("a\u{FFFD}b")
    );
    assert_eq!(
        one(0x35, "x", &[0, 2, b'e', b'\n', 0, 0]).map(|_| ()),
        Err(Error::Control)
    );
    // A member name is held to the same rule.
    let w = msg(&[
        op(),
        e(0x34, "c", &[]),
        e(0x4A, "", b"a\nb"),
        e(0x21, "", &[0; 4]),
        e(0x37, "", &[]),
    ]);
    assert_eq!(decode(&w), Err(Error::Control));
}

fn put(name: &str, v: Value) -> Result<Vec<u8>, Error> {
    let mut m = Message::new((2, 0), 1, 1);
    let mut g = Group::new(GroupTag::OPERATION);
    g.push(Attribute::one(name, v));
    m.groups.push(g);
    m.encode_head()
}

#[test]
fn a_string_with_a_control_character_is_refused_when_encoding() {
    let bad = [
        "a\nb", "a\rb", "a\r\nb", "a\0b", "\x1B[31m", "a\tb", "a\x7Fb", "a\u{85}b", "a\u{9F}b",
    ];
    for s in bad {
        for v in [
            Value::Text(s.into()),
            Value::Name(s.into()),
            Value::Keyword(s.into()),
            Value::Uri(s.into()),
            Value::UriScheme(s.into()),
            Value::Charset(s.into()),
            Value::Language(s.into()),
            Value::MimeType(s.into()),
        ] {
            assert_eq!(put("x", v), Err(Error::Control), "{s:?}");
        }
        let l = kaiipp::LangString {
            language: "en".into(),
            text: s.into(),
        };
        assert_eq!(put("x", Value::TextLang(l.clone())), Err(Error::Control));
        assert_eq!(put("x", Value::NameLang(l)), Err(Error::Control));
        let l = kaiipp::LangString {
            language: s.into(),
            text: "ok".into(),
        };
        assert_eq!(put("x", Value::TextLang(l)), Err(Error::Control));
        // An attribute name, a collection member's name, and inside one.
        assert_eq!(put(s, Value::Integer(1)), Err(Error::Control));
        assert_eq!(
            put(
                "x",
                Value::Collection(vec![Attribute::one(s, Value::Integer(1))])
            ),
            Err(Error::Control)
        );
        assert_eq!(
            put(
                "x",
                Value::Collection(vec![Attribute::one("m", Value::Text(s.into()))])
            ),
            Err(Error::Control)
        );
    }
    // Plain text and non-ASCII letters are fine.
    assert!(put("x", Value::Text("tab free, ünïcode, ☃".into())).is_ok());
}

/// A small deterministic generator for the mutation test below.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
}

#[test]
fn mutated_messages_never_panic_and_what_is_taken_re_encodes() {
    let mut seeds = vec![good()];
    seeds.push(msg(&[
        op(),
        e(0x47, "attributes-charset", b"utf-8"),
        e(
            0x35,
            "status-message",
            &[0, 2, b'e', b'n', 0, 2, b'h', b'i'],
        ),
        vec![0x02],
        e(
            0x32,
            "printer-resolution",
            &[0, 0, 2, 0x58, 0, 0, 2, 0x58, 3],
        ),
        e(0x33, "copies", &[0, 0, 0, 1, 0, 0, 0, 9]),
        e(0x31, "date", &[7, 0xEA, 12, 6, 9, 30, 59, 5, b'-', 8, 0]),
        e(0x13, "none", &[]),
    ]));
    let mut rng = Lcg(0x5EED);
    let (mut taken, mut refused) = (0, 0);
    for i in 0..40_000 {
        let mut w = seeds[i % seeds.len()].clone();
        for _ in 0..1 + rng.next() % 4 {
            let at = (rng.next() as usize) % w.len();
            match rng.next() % 4 {
                0 => w[at] = rng.next() as u8,
                1 => w[at] ^= 1 << (rng.next() % 8),
                2 => w.truncate(at.max(1)),
                _ => w.insert(at, rng.next() as u8),
            }
        }
        match Message::decode(&w) {
            Ok((m, _)) => {
                taken += 1;
                if let Ok(head) = m.encode_head() {
                    assert_eq!(Message::decode(&head).unwrap().0, m);
                }
            }
            Err(_) => refused += 1,
        }
    }
    assert!(
        taken > 100 && refused > 100,
        "taken {taken}, refused {refused}"
    );
}

#[test]
fn a_big_message_is_refused_without_a_big_allocation() {
    // Three hundred thousand one-byte-valued attributes in 2.4 MB: refused at
    // the attribute limit long before they are all held.
    let mut w = vec![2, 0, 0, 0xB, 0, 0, 0, 1, 0x01];
    for i in 0..300_000u32 {
        w.extend(e(0x22, &format!("{:x}", i), &[1]));
    }
    w.push(3);
    assert_eq!(decode(&w), Err(Error::TooMany));
}
