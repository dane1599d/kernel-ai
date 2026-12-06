//! An outgoing message as RFC 5322 text. Whatever the caller puts in a header
//! (an address, a name, a subject, a date, an id) is checked first: a CR, LF
//! or NUL is [`Error::Injection`], never written. A non-ASCII name or subject
//! becomes encoded words; the body is 7-bit text, or base64 when it is not.

use crate::Error;
use crate::header::{Mailbox, check_value};
use crate::text::{base64_lines, encode_words};
use alloc::string::String;
use alloc::vec::Vec;

/// A message to write. `bcc` is never written into the message: it is only in
/// [`Draft::recipients`], the list for the SMTP envelope.
#[derive(Clone, Debug)]
pub struct Draft<'a> {
    pub from: Mailbox,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub subject: &'a str,
    /// An RFC 5322 date, e.g. `Tue, 1 Jul 2025 10:52:37 +0200`, as the caller
    /// formats it: this crate reads no clock.
    pub date: &'a str,
    /// `<unique@host>`.
    pub message_id: &'a str,
    pub in_reply_to: Option<&'a str>,
    pub body: &'a str,
}

const MAX_HEADER_LINE: usize = 998;

impl Draft<'_> {
    /// Everyone the message goes to, for `RCPT TO`: to, cc and bcc.
    pub fn recipients(&self) -> Vec<&Mailbox> {
        self.to.iter().chain(&self.cc).chain(&self.bcc).collect()
    }

    /// The message, CRLF line ends throughout.
    pub fn build(&self) -> Result<Vec<u8>, Error> {
        if self.to.is_empty() && self.cc.is_empty() && self.bcc.is_empty() {
            return Err(Error::Malformed("no recipient"));
        }
        for v in [self.subject, self.date, self.message_id] {
            check_value(v)?;
        }
        if let Some(v) = self.in_reply_to {
            check_value(v)?;
        }
        if !self.date.is_ascii()
            || !id_ok(self.message_id)
            || self.in_reply_to.is_some_and(|v| !id_ok(v))
        {
            return Err(Error::Malformed("date or message id"));
        }
        for m in self.recipients().into_iter().chain([&self.from]) {
            check_value(&m.local)?;
            check_value(&m.domain)?;
            if m.local.contains(|c: char| c.is_ascii_control())
                || m.domain.contains(|c: char| c.is_ascii_control())
            {
                return Err(Error::Injection("control character in an address"));
            }
        }
        let mut out = String::new();
        field(&mut out, "From", &self.from.to_header())?;
        for (name, list) in [("To", &self.to), ("Cc", &self.cc)] {
            if !list.is_empty() {
                let v: Vec<String> = list.iter().map(Mailbox::to_header).collect();
                field(&mut out, name, &v.join(",\r\n "))?;
            }
        }
        let subject = if self.subject.bytes().all(|c| (0x20..0x7F).contains(&c)) {
            String::from(self.subject)
        } else {
            encode_words(self.subject)
        };
        field(&mut out, "Subject", &subject)?;
        field(&mut out, "Date", self.date)?;
        field(&mut out, "Message-ID", self.message_id)?;
        if let Some(v) = self.in_reply_to {
            field(&mut out, "In-Reply-To", v)?;
        }
        field(&mut out, "MIME-Version", "1.0")?;
        field(&mut out, "Content-Type", "text/plain; charset=utf-8")?;
        let body = normalize(self.body)?;
        let plain = body.is_ascii() && body.split("\r\n").all(|l| l.len() <= MAX_HEADER_LINE);
        if plain {
            field(&mut out, "Content-Transfer-Encoding", "7bit")?;
            out.push_str("\r\n");
            out.push_str(&body);
        } else {
            field(&mut out, "Content-Transfer-Encoding", "base64")?;
            out.push_str("\r\n");
            out.push_str(&base64_lines(body.as_bytes()));
        }
        Ok(out.into_bytes())
    }
}

/// `<` ... `>` with no space or control character inside.
fn id_ok(v: &str) -> bool {
    v.len() > 2 && v.starts_with('<') && v.ends_with('>') && v.bytes().all(|c| c.is_ascii_graphic())
}

/// Lone LF and lone CR become CRLF; NUL is refused.
fn normalize(s: &str) -> Result<String, Error> {
    if s.contains('\0') {
        return Err(Error::Injection("NUL in the body"));
    }
    let mut out = String::with_capacity(s.len() + 16);
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                out.push_str("\r\n");
            }
            '\n' => out.push_str("\r\n"),
            c => out.push(c),
        }
    }
    Ok(out)
}

/// Longest line to aim for when folding at white space (RFC 5322 2.1.1).
const FOLD_AT: usize = 78;

/// `Name: value`, the value's own folds (`CRLF SP`, from encoded words and
/// lists) kept, the rest folded at white space once a line passes 78, and no
/// other line break allowed in it. A line is at most 998 octets, the name
/// counted: a word that cannot be broken and does not fit is `TooLarge`.
/// A fold goes only before white space that a word follows, and trailing white
/// space is dropped, so no line is white space alone (a relay that trims
/// trailing white space would turn such a line into the end of the headers).
fn field(out: &mut String, name: &str, value: &str) -> Result<(), Error> {
    check_value(&value.replace("\r\n ", ""))?;
    let value = value.trim_end_matches([' ', '\t']);
    let mut first = true;
    out.push_str(name);
    out.push(':');
    let mut col = name.len() + 1;
    for line in value.split("\r\n") {
        if !first {
            out.push_str("\r\n");
            col = 0;
        }
        let mut rest = if first {
            line.trim_start_matches([' ', '\t'])
        } else {
            line
        };
        if first {
            out.push(' ');
            col += 1;
        }
        first = false;
        // Words, each with the spaces before it.
        while !rest.is_empty() {
            let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            let word = rest[spaces..]
                .find([' ', '\t'])
                .map_or(rest.len(), |i| i + spaces);
            let (token, tail) = rest.split_at(word);
            if col + token.len() > FOLD_AT && col > 1 && spaces > 0 && token.len() > spaces {
                out.push_str("\r\n");
                col = 0;
            }
            out.push_str(token);
            col += token.len();
            if col > MAX_HEADER_LINE {
                return Err(Error::TooLarge("header line"));
            }
            rest = tail;
        }
    }
    out.push_str("\r\n");
    Ok(())
}
