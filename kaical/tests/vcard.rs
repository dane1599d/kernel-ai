//! vCard: RFC 6350's own example, 3.0's forms, escapes and folding.

use kaical::{Error, Limits, vcard};

const RFC_6350: &str = "BEGIN:VCARD\r
VERSION:4.0\r
FN:Simon Perreault\r
N:Perreault;Simon;;;ing. jr,M.Sc.\r
BDAY:--0203\r
ANNIVERSARY:20090808T1430-0500\r
GENDER:M\r
LANG;PREF=1:fr\r
LANG;PREF=2:en\r
ORG;TYPE=work:Viagenie\r
ADR;TYPE=work:;Suite D2-630;2875 Laurier;Quebec;QC;G1V 2M2;Canada\r
TEL;VALUE=uri;PREF=1;TYPE=\"voice,home\":tel:+1-418-656-9254;ext=102\r
TEL;VALUE=uri;TYPE=\"voice,work,cell,text,video\":tel:+1-418-262-6501\r
EMAIL;TYPE=work:simon.perreault@viagenie.ca\r
GEO;TYPE=work:geo:46.772673,-71.282945\r
KEY;TYPE=work;VALUE=uri:http://www.viagenie.ca/simon.perreault/simon.asc\r
TZ:-0500\r
URL;TYPE=home:http://nomis80.org\r
END:VCARD\r
";

fn read(text: &str) -> Result<Vec<vcard::Contact>, Error> {
    vcard::parse(text.as_bytes(), &Limits::default())
}

#[test]
fn the_rfcs_own_card() {
    let cards = read(RFC_6350).unwrap();
    assert_eq!(cards.len(), 1);
    let c = &cards[0];
    assert_eq!(c.version, 4);
    assert_eq!(c.name, "Simon Perreault");
    assert_eq!(
        (c.family.as_str(), c.given.as_str()),
        ("Perreault", "Simon")
    );
    assert_eq!(c.suffix, "ing. jr, M.Sc.");
    assert_eq!(c.org, ["Viagenie"]);
    assert_eq!(c.birthday.as_deref(), Some("--0203"));
    assert_eq!(c.emails[0].value, "simon.perreault@viagenie.ca");
    assert_eq!(c.emails[0].kind, ["work"]);
    assert_eq!(c.phones.len(), 2);
    assert_eq!(c.phones[0].value, "tel:+1-418-656-9254;ext=102");
    assert_eq!(c.phones[0].kind, ["voice", "home"]);
    assert_eq!(c.phones[1].kind, ["voice", "work", "cell", "text", "video"]);
    assert_eq!(c.urls[0].value, "http://nomis80.org");
    let a = &c.addresses[0];
    assert_eq!(
        (
            a.street.as_str(),
            a.locality.as_str(),
            a.region.as_str(),
            a.postal_code.as_str(),
            a.country.as_str()
        ),
        ("2875 Laurier", "Quebec", "QC", "G1V 2M2", "Canada")
    );
    assert_eq!(a.extended, "Suite D2-630");
}

#[test]
fn version_3_with_bare_types_groups_folding_and_escapes() {
    let text = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Doe;Jane;Q.;Dr.;\r\n\
                item1.EMAIL;TYPE=INTERNET;TYPE=HOME:jane@example.com\r\n\
                TEL;WORK;VOICE:+1 555 0100\r\n\
                NOTE:Line one\\nline two\\, with a comma\r\n  and a fold\r\n\
                ORG:Acme\\, Inc.;Research\r\nEND:VCARD\r\n";
    let c = &read(text).unwrap()[0];
    assert_eq!(c.version, 3);
    assert_eq!(c.name, "Dr. Jane Q. Doe", "no FN: built from N");
    assert_eq!(c.emails[0].kind, ["internet", "home"]);
    assert_eq!(c.phones[0].kind, ["work", "voice"]);
    assert_eq!(c.note, "Line one\nline two, with a comma and a fold");
    assert_eq!(c.org, ["Acme, Inc.", "Research"]);
}

#[test]
fn several_cards_in_one_file() {
    let one = "BEGIN:VCARD\nVERSION:4.0\nFN:A\nEND:VCARD\n";
    let cards = read(&format!("{one}{one}{one}")).unwrap();
    assert_eq!(cards.len(), 3);
}

#[test]
fn what_it_does_not_read_is_said() {
    let v21 = "BEGIN:VCARD\nVERSION:2.1\nFN:A\nEND:VCARD\n";
    assert_eq!(
        read(v21),
        Err(Error::Unsupported("a vCard other than 3.0 or 4.0"))
    );
    assert!(matches!(
        read("BEGIN:VCARD\nFN:A\nEND:VCARD\n"),
        Err(Error::Bad { .. })
    ));
}

#[test]
fn hostile_cards_are_refused() {
    let card = |body: &str| format!("BEGIN:VCARD\nVERSION:4.0\n{body}END:VCARD\n");
    assert!(matches!(
        read(&card("NOTE:bad \\q escape\n")),
        Err(Error::BadEscape { line: 3 })
    ));
    assert!(matches!(
        read(&card("NOTE:ends with \\\n")),
        Err(Error::BadEscape { .. })
    ));
    assert!(matches!(
        read("BEGIN:VCARD\nVERSION:4.0\nBEGIN:VCARD\nEND:VCARD\nEND:VCARD\n"),
        Err(Error::TooDeep { .. })
    ));
    assert!(matches!(
        read("BEGIN:VCARD\nVERSION:4.0\n"),
        Err(Error::Unbalanced { .. })
    ));
    assert!(matches!(read("END:VCARD\n"), Err(Error::Unbalanced { .. })));
    assert!(matches!(read("FN:outside\n"), Err(Error::Bad { .. })));
    assert!(matches!(
        read(&card("TEL;TYPE=\"unclosed:1\n")),
        Err(Error::Bad { .. })
    ));
    assert!(matches!(read(&card("TEL;X=1\n")), Err(Error::Bad { .. })));
    let tiny = Limits {
        max_items: 2,
        ..Limits::default()
    };
    let one = "BEGIN:VCARD\nVERSION:4.0\nFN:A\nEND:VCARD\n";
    assert!(matches!(
        vcard::parse(format!("{one}{one}{one}").as_bytes(), &tiny),
        Err(Error::TooMany {
            what: "cards",
            max: 2
        })
    ));
    let small = Limits {
        max_bytes: 40,
        ..Limits::default()
    };
    assert!(matches!(
        vcard::parse(RFC_6350.as_bytes(), &small),
        Err(Error::TooBig { max: 40, .. })
    ));
}
