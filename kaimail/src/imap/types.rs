//! What an IMAP server says, as values, and what a client may ask for.

use crate::header::Mailbox;
use alloc::string::String;
use alloc::vec::Vec;

/// `OK`, `NO`, `BAD`, `PREAUTH` or `BYE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Ok,
    No,
    Bad,
    PreAuth,
    Bye,
}

/// A response code, `[NAME arguments]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// In upper case.
    pub name: String,
    /// The text after the name, as the server wrote it.
    pub arg: String,
}

/// A parsed value of a response: IMAP's own data types.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Nil,
    Atom(String),
    Number(u64),
    /// A quoted string or a literal, as bytes.
    Str(Vec<u8>),
    List(Vec<Value>),
}

/// A message's envelope (RFC 9051 7.5.2). Text is decoded (encoded words).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Envelope {
    pub date: Option<String>,
    pub subject: Option<String>,
    pub from: Vec<Mailbox>,
    pub sender: Vec<Mailbox>,
    pub reply_to: Vec<Mailbox>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub in_reply_to: Option<String>,
    pub message_id: Option<String>,
}

/// One item of a `FETCH` response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchItem {
    Flags(Vec<String>),
    Uid(u64),
    Size(u64),
    InternalDate(String),
    Envelope(Envelope),
    /// `BODYSTRUCTURE`, or the bare `BODY` of rev1, as the values it is.
    BodyStructure(Value),
    /// `BODY[section]<origin>`: the bytes, or `None` for `NIL`.
    Body {
        section: String,
        origin: Option<u64>,
        data: Option<Vec<u8>>,
    },
    Other(String, Value),
}

/// One `LIST` line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListEntry {
    pub attributes: Vec<String>,
    pub delimiter: Option<char>,
    pub name: String,
}

/// A response that does not belong to one command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Untagged {
    Status {
        status: Status,
        code: Option<Code>,
        text: String,
    },
    Capability(Vec<String>),
    List(ListEntry),
    Exists(u32),
    Expunge(u32),
    Flags(Vec<String>),
    Fetch {
        seq: u32,
        items: Vec<FetchItem>,
    },
    /// `STATUS mailbox (item number ...)`.
    MailboxStatus {
        mailbox: String,
        items: Vec<(String, u64)>,
    },
    Search(Vec<u32>),
    Enabled(Vec<String>),
    /// A response this crate does not read: its first word.
    Other(String),
}

/// One response line, with the literals it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    /// `+ text`: the server waits for more from the client.
    Continuation(String),
    Tagged {
        tag: String,
        status: Status,
        code: Option<Code>,
        text: String,
    },
    Untagged(Untagged),
}

/// What `FETCH` asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchAttr {
    Envelope,
    Flags,
    Uid,
    InternalDate,
    /// `RFC822.SIZE`.
    Size,
    BodyStructure,
    /// `BODY[section]` (or `BODY.PEEK`, which does not set `\Seen`), and
    /// optionally `<offset.count>`.
    Body {
        section: Section,
        peek: bool,
        partial: Option<(u32, u32)>,
    },
}

/// A body section: `[]`, `[HEADER]`, `[1.2]`, `[1.MIME]`, ...
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Section {
    Whole,
    Header,
    Text,
    /// `HEADER.FIELDS (names)`.
    HeaderFields(Vec<String>),
    /// A part by its path, e.g. `[1, 2]` for `1.2`.
    Part(Vec<u32>),
    PartMime(Vec<u32>),
    PartHeader(Vec<u32>),
    PartText(Vec<u32>),
}
