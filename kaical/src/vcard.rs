//! vCard (RFC 6350, and 3.0's RFC 2426): the cards of a `.vcf` file.

use crate::lines::{self, Prop, split, unescape};
use crate::{Error, Limits};
use alloc::string::String;
use alloc::vec::Vec;

/// A value with the kinds (`TYPE=work,voice`) the file gave it, lower case.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Labeled {
    pub kind: Vec<String>,
    pub value: String,
}

/// A postal address (`ADR`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Address {
    pub kind: Vec<String>,
    pub po_box: String,
    pub extended: String,
    pub street: String,
    pub locality: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
}

/// One `VCARD`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Contact {
    /// 3 or 4.
    pub version: u8,
    pub uid: String,
    /// `FN`, or the parts of `N` when a card has none.
    pub name: String,
    pub family: String,
    pub given: String,
    pub additional: String,
    pub prefix: String,
    pub suffix: String,
    pub org: Vec<String>,
    pub title: String,
    pub emails: Vec<Labeled>,
    pub phones: Vec<Labeled>,
    pub urls: Vec<Labeled>,
    pub addresses: Vec<Address>,
    pub birthday: Option<String>,
    pub note: String,
}

fn kinds(p: &Prop) -> Vec<String> {
    p.params
        .iter()
        .filter(|(n, _)| n == "TYPE")
        .flat_map(|(_, v)| v.split(','))
        .filter(|v| !v.is_empty())
        .map(|v| v.to_ascii_lowercase())
        .collect()
}

/// One component of a structured value: its comma-separated parts, unescaped.
fn component(raw: &str, line: usize) -> Result<String, Error> {
    let parts: Result<Vec<String>, Error> = split(raw, ',')
        .into_iter()
        .map(|p| unescape(p, line))
        .collect();
    Ok(parts?.join(", "))
}

fn components(p: &Prop, n: usize) -> Result<Vec<String>, Error> {
    let mut out: Vec<String> = split(&p.value, ';')
        .into_iter()
        .take(n)
        .map(|c| component(c, p.line))
        .collect::<Result<_, _>>()?;
    out.resize(n, String::new());
    Ok(out)
}

/// Reads a `.vcf` file: every card in it.
pub fn parse(bytes: &[u8], limits: &Limits) -> Result<Vec<Contact>, Error> {
    let text = lines::text(bytes, limits)?;
    let props = lines::read(&text, limits)?;
    let mut cards = Vec::new();
    let mut open: Option<Contact> = None;
    for p in &props {
        match (p.name.as_str(), open.as_mut()) {
            ("BEGIN", Some(_)) => return Err(Error::TooDeep { line: p.line }),
            ("BEGIN", None) if p.value.eq_ignore_ascii_case("VCARD") => {
                if cards.len() == limits.max_items {
                    return Err(Error::TooMany {
                        what: "cards",
                        max: limits.max_items,
                    });
                }
                open = Some(Contact::default());
            }
            ("BEGIN", None) => {
                return Err(Error::Bad {
                    line: p.line,
                    why: "a file that is not a vCard",
                });
            }
            ("END", Some(_)) if p.value.eq_ignore_ascii_case("VCARD") => {
                let mut card = open.take().unwrap_or_default();
                if card.version == 0 {
                    return Err(Error::Bad {
                        line: p.line,
                        why: "a card with no VERSION",
                    });
                }
                if card.name.is_empty() {
                    let parts = [&card.prefix, &card.given, &card.additional, &card.family];
                    card.name = parts
                        .iter()
                        .filter(|s| !s.is_empty())
                        .map(|s| s.as_str())
                        .collect::<Vec<_>>()
                        .join(" ");
                }
                cards.push(card);
            }
            ("END", _) => return Err(Error::Unbalanced { line: p.line }),
            (_, None) => {
                return Err(Error::Bad {
                    line: p.line,
                    why: "a line outside any VCARD",
                });
            }
            (_, Some(card)) => read_prop(card, p)?,
        }
    }
    if open.is_some() {
        return Err(Error::Unbalanced {
            line: props.last().map_or(1, |p| p.line),
        });
    }
    if cards.is_empty() {
        return Err(Error::Bad {
            line: 1,
            why: "no VCARD",
        });
    }
    Ok(cards)
}

fn read_prop(card: &mut Contact, p: &Prop) -> Result<(), Error> {
    match p.name.as_str() {
        "VERSION" => {
            card.version = match p.value.trim() {
                "3.0" => 3,
                "4.0" => 4,
                _ => return Err(Error::Unsupported("a vCard other than 3.0 or 4.0")),
            }
        }
        "UID" => card.uid = p.text()?,
        "FN" => card.name = p.text()?,
        "N" => {
            let mut n = components(p, 5)?.into_iter();
            let mut next = || n.next().unwrap_or_default();
            card.family = next();
            card.given = next();
            card.additional = next();
            card.prefix = next();
            card.suffix = next();
        }
        "ORG" => {
            card.org = split(&p.value, ';')
                .into_iter()
                .map(|c| component(c, p.line))
                .collect::<Result<_, _>>()?
        }
        "TITLE" => card.title = p.text()?,
        "NOTE" => card.note = p.text()?,
        "BDAY" => card.birthday = Some(p.value.trim().into()),
        "EMAIL" => card.emails.push(Labeled {
            kind: kinds(p),
            value: p.text()?,
        }),
        "TEL" => card.phones.push(Labeled {
            kind: kinds(p),
            value: p.text()?,
        }),
        // A URI is not escaped text.
        "URL" => card.urls.push(Labeled {
            kind: kinds(p),
            value: p.value.trim().into(),
        }),
        "ADR" => {
            let mut a = components(p, 7)?.into_iter();
            let mut next = || a.next().unwrap_or_default();
            card.addresses.push(Address {
                kind: kinds(p),
                po_box: next(),
                extended: next(),
                street: next(),
                locality: next(),
                region: next(),
                postal_code: next(),
                country: next(),
            });
        }
        _ => {}
    }
    Ok(())
}
