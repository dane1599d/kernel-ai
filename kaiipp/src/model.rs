//! The RFC 8010 data model: a message is a version, a code, a request id and
//! groups of attributes; an attribute is a name and one or more values; a
//! value is one of the tagged types, or a collection of member attributes.

use alloc::string::String;
use alloc::vec::Vec;

/// A delimiter tag that opens an attribute group (RFC 8010 3.5.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupTag(pub u8);

impl GroupTag {
    pub const OPERATION: GroupTag = GroupTag(0x01);
    pub const JOB: GroupTag = GroupTag(0x02);
    pub const PRINTER: GroupTag = GroupTag(0x04);
    pub const UNSUPPORTED: GroupTag = GroupTag(0x05);
    pub const SUBSCRIPTION: GroupTag = GroupTag(0x06);
    pub const EVENT: GroupTag = GroupTag(0x07);

    pub(crate) fn known(b: u8) -> bool {
        matches!(b, 0x01 | 0x02 | 0x04..=0x07)
    }
}

/// An out-of-band value: an attribute with no value, only a reason.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutOfBand {
    Unsupported,
    Unknown,
    NoValue,
    NotSettable,
    DeleteAttribute,
    AdminDefine,
}

impl OutOfBand {
    pub(crate) fn tag(self) -> u8 {
        match self {
            OutOfBand::Unsupported => 0x10,
            OutOfBand::Unknown => 0x12,
            OutOfBand::NoValue => 0x13,
            OutOfBand::NotSettable => 0x15,
            OutOfBand::DeleteAttribute => 0x16,
            OutOfBand::AdminDefine => 0x17,
        }
    }
    pub(crate) fn from_tag(t: u8) -> Option<Self> {
        Some(match t {
            0x10 => OutOfBand::Unsupported,
            0x12 => OutOfBand::Unknown,
            0x13 => OutOfBand::NoValue,
            0x15 => OutOfBand::NotSettable,
            0x16 => OutOfBand::DeleteAttribute,
            0x17 => OutOfBand::AdminDefine,
            _ => return None,
        })
    }
}

/// An RFC 2579 DateTime as IPP carries it: 11 octets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub deci: u8,
    /// The direction from UTC: `true` for `+`.
    pub utc_plus: bool,
    pub utc_hour: u8,
    pub utc_minute: u8,
}

impl DateTime {
    pub(crate) fn valid(&self) -> bool {
        (1..=12).contains(&self.month)
            && (1..=31).contains(&self.day)
            && self.hour < 24
            && self.minute < 60
            && self.second < 61
            && self.deci < 10
            && self.utc_hour < 12
            && self.utc_minute < 60
    }
    pub(crate) fn to_bytes(self) -> [u8; 11] {
        let y = self.year.to_be_bytes();
        let d = if self.utc_plus { b'+' } else { b'-' };
        [
            y[0],
            y[1],
            self.month,
            self.day,
            self.hour,
            self.minute,
            self.second,
            self.deci,
            d,
            self.utc_hour,
            self.utc_minute,
        ]
    }
    pub(crate) fn from_bytes(b: [u8; 11]) -> Option<Self> {
        let utc_plus = match b[8] {
            b'+' => true,
            b'-' => false,
            _ => return None,
        };
        let d = DateTime {
            year: u16::from_be_bytes([b[0], b[1]]),
            month: b[2],
            day: b[3],
            hour: b[4],
            minute: b[5],
            second: b[6],
            deci: b[7],
            utc_plus,
            utc_hour: b[9],
            utc_minute: b[10],
        };
        d.valid().then_some(d)
    }
}

/// The unit of a resolution.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    PerInch,
    PerCm,
}

/// A resolution: `cross` by `feed` per unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resolution {
    pub cross: i32,
    pub feed: i32,
    pub unit: Unit,
}

/// A string with its natural language (`textWithLanguage`, `nameWithLanguage`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LangString {
    pub language: String,
    pub text: String,
}

/// One value of an attribute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Integer(i32),
    Enum(i32),
    Boolean(bool),
    Octets(Vec<u8>),
    DateTime(DateTime),
    Resolution(Resolution),
    Range(i32, i32),
    /// `textWithoutLanguage`.
    Text(String),
    /// `nameWithoutLanguage`.
    Name(String),
    TextLang(LangString),
    NameLang(LangString),
    Keyword(String),
    Uri(String),
    UriScheme(String),
    Charset(String),
    /// `naturalLanguage`.
    Language(String),
    /// `mimeMediaType`.
    MimeType(String),
    /// A collection: its member attributes, in order.
    Collection(Vec<Attribute>),
    OutOfBand(OutOfBand),
}

impl Value {
    /// The integer of an `Integer` or an `Enum`.
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Value::Integer(n) | Value::Enum(n) => Some(*n),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Boolean(b) => Some(*b),
            _ => None,
        }
    }
    /// The text of any string-valued variant (a language string gives its
    /// text).
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Text(s)
            | Value::Name(s)
            | Value::Keyword(s)
            | Value::Uri(s)
            | Value::UriScheme(s)
            | Value::Charset(s)
            | Value::Language(s)
            | Value::MimeType(s) => Some(s),
            Value::TextLang(l) | Value::NameLang(l) => Some(&l.text),
            _ => None,
        }
    }
    pub fn as_collection(&self) -> Option<&[Attribute]> {
        match self {
            Value::Collection(m) => Some(m),
            _ => None,
        }
    }
}

/// A named attribute with its values (more than one is a 1setOf).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attribute {
    pub name: String,
    pub values: Vec<Value>,
}

impl Attribute {
    pub fn one(name: &str, value: Value) -> Self {
        Attribute {
            name: name.into(),
            values: alloc::vec![value],
        }
    }
    pub fn many(name: &str, values: Vec<Value>) -> Self {
        Attribute {
            name: name.into(),
            values,
        }
    }
    pub fn first(&self) -> Option<&Value> {
        self.values.first()
    }
    /// The strings among the values.
    pub fn strs(&self) -> impl Iterator<Item = &str> {
        self.values.iter().filter_map(Value::as_str)
    }
    /// The integers (and enums) among the values.
    pub fn ints(&self) -> impl Iterator<Item = i32> + '_ {
        self.values.iter().filter_map(Value::as_i32)
    }
}

/// An attribute group.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub tag: GroupTag,
    pub attributes: Vec<Attribute>,
}

impl Group {
    pub fn new(tag: GroupTag) -> Self {
        Group {
            tag,
            attributes: Vec::new(),
        }
    }
    pub fn push(&mut self, a: Attribute) {
        self.attributes.push(a);
    }
    /// The first attribute with this name.
    pub fn get(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|a| a.name == name)
    }
}

/// An IPP message without its data: a request or a reply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub version: (u8, u8),
    /// The operation id of a request, the status code of a reply.
    pub code: u16,
    pub request_id: u32,
    pub groups: Vec<Group>,
}

impl Message {
    pub fn new(version: (u8, u8), code: u16, request_id: u32) -> Self {
        Message {
            version,
            code,
            request_id,
            groups: Vec::new(),
        }
    }
    /// The first group with this tag.
    pub fn group(&self, tag: GroupTag) -> Option<&Group> {
        self.groups.iter().find(|g| g.tag == tag)
    }
    /// The first attribute with this name in the first group with this tag.
    pub fn find(&self, tag: GroupTag, name: &str) -> Option<&Attribute> {
        self.group(tag)?.get(name)
    }
}
