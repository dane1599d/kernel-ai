//! An SMTP submission client (RFC 6409, RFC 5321) as a state machine over byte
//! streams: it answers the greeting with `EHLO`, authenticates with `AUTH
//! PLAIN` (RFC 4954, RFC 4616), and sends one message at a time with `MAIL`,
//! `RCPT` and `DATA`. The caller writes [`Smtp::take_output`] to its socket and
//! passes what it reads to [`Smtp::feed`]; [`Smtp::poll`] gives the events.
//!
//! A credential is sent only when `Config::secure` says the channel is
//! protected. A message is checked before anything of it is sent: its size
//! against the server's `SIZE`, 8-bit bytes against `8BITMIME`, and every
//! address for control characters; the payload is dot-stuffed with every line
//! end made CRLF. After an error the connection is dead.

mod reply;

pub use reply::{Reply, dot_stuff};

use crate::Error;
use crate::header::Mailbox;
use crate::secret::{Credentials, wipe};
use crate::text::base64_encode;
use alloc::collections::VecDeque;
use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;
use reply::ReplyReader;

/// The client's settings and ceilings.
#[derive(Clone, Debug)]
pub struct Config {
    /// The caller's word that the channel is encrypted (TLS).
    pub secure: bool,
    /// The name given in `EHLO`: a domain or an address literal (`[192.0.2.1]`).
    pub ehlo_name: String,
    /// One reply line.
    pub max_line: usize,
    /// Lines in one reply.
    pub max_reply_lines: usize,
    /// The largest message to send, whatever the server allows.
    pub max_message: usize,
}

impl Config {
    pub fn new(secure: bool, ehlo_name: &str) -> Config {
        Config {
            secure,
            ehlo_name: String::from(ehlo_name),
            max_line: 4096,
            max_reply_lines: 128,
            max_message: 64 * 1024 * 1024,
        }
    }
}

/// What `EHLO` listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// `SIZE`: the largest message, `Some(0)` for no stated limit.
    pub size: Option<u64>,
    pub eight_bit_mime: bool,
    pub smtp_utf8: bool,
    pub starttls: bool,
    /// The mechanisms of `AUTH`, upper-cased.
    pub auth: Vec<String>,
    pub other: Vec<String>,
}

/// Something that happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The server's `220`; the client has sent `EHLO`.
    Greeted(Reply),
    /// `EHLO` was answered: the client is ready for `AUTH` or a message.
    Ready(Capabilities),
    Authenticated,
    AuthFailed(Reply),
    /// The message was accepted for these recipients. Those the server
    /// refused are with their reply.
    Delivered {
        accepted: Vec<String>,
        rejected: Vec<(String, Reply)>,
        reply: Reply,
    },
    /// The message was not sent: the step that failed and its reply.
    Failed {
        step: &'static str,
        reply: Reply,
    },
    /// The server ended the session (`221`, or `421` at any time).
    Closed(Reply),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Greeting,
    Ehlo,
    Helo,
    Ready,
    Auth,
    Mail,
    Rcpt,
    Data,
    Body,
    Reset,
    Quit,
    Closed,
}

struct Job {
    rcpts: Vec<String>,
    next: usize,
    accepted: Vec<String>,
    rejected: Vec<(String, Reply)>,
    payload: Vec<u8>,
}

/// The client.
pub struct Smtp {
    cfg: Config,
    step: Step,
    reader: ReplyReader,
    out: Vec<u8>,
    events: VecDeque<Event>,
    caps: Capabilities,
    authed: bool,
    job: Option<Job>,
    /// The reply to hand out with a `Failed` once `RSET` is answered.
    failed: Option<(&'static str, Reply)>,
    dead: bool,
}

impl fmt::Debug for Smtp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Smtp")
            .field("step", &self.step)
            .field("authenticated", &self.authed)
            .field("output_bytes", &self.out.len())
            .field("events", &self.events.len())
            .field("dead", &self.dead)
            .finish()
    }
}

impl Drop for Smtp {
    fn drop(&mut self) {
        wipe(&mut self.out);
    }
}

/// A domain or address literal for `EHLO`, with nothing a command could end on.
fn ehlo_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))
}

impl Smtp {
    pub fn new(cfg: Config) -> Result<Smtp, Error> {
        if !ehlo_ok(&cfg.ehlo_name) {
            return Err(Error::Malformed("EHLO name"));
        }
        let reader = ReplyReader::new(cfg.max_line, cfg.max_reply_lines);
        Ok(Smtp {
            cfg,
            step: Step::Greeting,
            reader,
            out: Vec::new(),
            events: VecDeque::new(),
            caps: Capabilities::default(),
            authed: false,
            job: None,
            failed: None,
            dead: false,
        })
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.caps
    }

    pub fn is_authenticated(&self) -> bool {
        self.authed
    }

    /// Ready for `auth` or `send`: nothing is in flight.
    pub fn is_ready(&self) -> bool {
        self.step == Step::Ready && !self.dead
    }

    /// Bytes to write to the server; the caller owns them.
    pub fn take_output(&mut self) -> Vec<u8> {
        core::mem::take(&mut self.out)
    }

    pub fn poll(&mut self) -> Option<Event> {
        self.events.pop_front()
    }

    fn kill(&mut self) {
        self.dead = true;
        self.step = Step::Closed;
        wipe(&mut self.out);
        self.job = None;
    }

    /// Bytes read from the server. An error is final.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), Error> {
        if self.dead {
            return Err(Error::State("the connection is closed"));
        }
        self.reader.push(data);
        let r = self.drain();
        if r.is_err() {
            self.kill();
        }
        r
    }

    /// The stream ended: fine after `221`, otherwise [`Error::Truncated`].
    pub fn finish(&mut self) -> Result<(), Error> {
        let clean = self.reader.is_idle() && matches!(self.step, Step::Closed | Step::Ready);
        self.kill();
        if clean { Ok(()) } else { Err(Error::Truncated) }
    }

    fn drain(&mut self) -> Result<(), Error> {
        while let Some(reply) = self.reader.next()? {
            // Once the session is over nothing more is expected, a 421 included.
            if self.step == Step::Closed {
                return Err(Error::Protocol("a reply after the session ended"));
            }
            if reply.code == 421 && self.step != Step::Greeting {
                self.step = Step::Closed;
                self.events.push_back(Event::Closed(reply));
                continue;
            }
            self.on_reply(reply)?;
        }
        self.reader.compact();
        Ok(())
    }

    fn line(&mut self, text: &str) {
        self.out.extend_from_slice(text.as_bytes());
        self.out.extend_from_slice(b"\r\n");
    }

    fn on_reply(&mut self, reply: Reply) -> Result<(), Error> {
        match self.step {
            Step::Greeting => {
                if reply.code != 220 {
                    self.step = Step::Closed;
                    self.events.push_back(Event::Closed(reply));
                    return Ok(());
                }
                let l = alloc::format!("EHLO {}", self.cfg.ehlo_name);
                self.line(&l);
                self.step = Step::Ehlo;
                self.events.push_back(Event::Greeted(reply));
            }
            Step::Ehlo => {
                if reply.positive() {
                    self.caps = read_caps(&reply);
                    self.step = Step::Ready;
                    self.events.push_back(Event::Ready(self.caps.clone()));
                } else if matches!(reply.code, 500 | 501 | 502 | 504) {
                    let l = alloc::format!("HELO {}", self.cfg.ehlo_name);
                    self.line(&l);
                    self.step = Step::Helo;
                } else {
                    self.fail_closed(reply);
                }
            }
            Step::Helo => {
                if reply.positive() {
                    self.caps = Capabilities::default();
                    self.step = Step::Ready;
                    self.events.push_back(Event::Ready(Capabilities::default()));
                } else {
                    self.fail_closed(reply);
                }
            }
            Step::Auth => match reply.code {
                235 => {
                    self.authed = true;
                    self.step = Step::Ready;
                    self.events.push_back(Event::Authenticated);
                }
                334 => {
                    // Asked for more than the initial response: cancel.
                    self.line("*");
                    self.events.push_back(Event::AuthFailed(reply));
                    self.step = Step::Reset;
                    self.failed = None;
                }
                _ => {
                    self.step = Step::Ready;
                    self.events.push_back(Event::AuthFailed(reply));
                }
            },
            Step::Mail => {
                if reply.positive() {
                    self.step = Step::Rcpt;
                    self.send_rcpt();
                } else {
                    self.abort("MAIL", reply, false);
                }
            }
            Step::Rcpt => {
                let Some(job) = self.job.as_mut() else {
                    return Err(Error::Protocol("a reply with no transaction"));
                };
                let who = job.rcpts[job.next].clone();
                if reply.positive() {
                    job.accepted.push(who);
                } else {
                    job.rejected.push((who, reply));
                }
                job.next += 1;
                self.send_rcpt();
            }
            Step::Data => {
                if reply.code == 354 {
                    let job = self
                        .job
                        .as_mut()
                        .ok_or(Error::Protocol("DATA with no transaction"))?;
                    self.out.append(&mut job.payload);
                    self.step = Step::Body;
                } else {
                    self.abort("DATA", reply, true);
                }
            }
            Step::Body => {
                let job = self
                    .job
                    .take()
                    .ok_or(Error::Protocol("a reply with no transaction"))?;
                self.step = Step::Ready;
                if reply.positive() {
                    self.events.push_back(Event::Delivered {
                        accepted: job.accepted,
                        rejected: job.rejected,
                        reply,
                    });
                } else {
                    self.events.push_back(Event::Failed {
                        step: "message",
                        reply,
                    });
                }
            }
            Step::Reset => {
                self.step = Step::Ready;
                if let Some((step, reply)) = self.failed.take() {
                    self.events.push_back(Event::Failed { step, reply });
                }
            }
            Step::Quit => {
                self.step = Step::Closed;
                self.events.push_back(Event::Closed(reply));
            }
            Step::Ready | Step::Closed => {
                return Err(Error::Protocol("a reply nobody asked for"));
            }
        }
        Ok(())
    }

    fn fail_closed(&mut self, reply: Reply) {
        self.step = Step::Closed;
        self.events.push_back(Event::Closed(reply));
    }

    /// A step failed: tell the caller, after `RSET` if a transaction began.
    fn abort(&mut self, step: &'static str, reply: Reply, reset: bool) {
        self.job = None;
        if reset {
            self.line("RSET");
            self.failed = Some((step, reply));
            self.step = Step::Reset;
        } else {
            self.step = Step::Ready;
            self.events.push_back(Event::Failed { step, reply });
        }
    }

    /// The next `RCPT`, or `DATA` when all are asked, or `RSET` when none took.
    fn send_rcpt(&mut self) {
        let Some(job) = self.job.as_mut() else { return };
        if job.next < job.rcpts.len() {
            let l = alloc::format!("RCPT TO:<{}>", job.rcpts[job.next]);
            self.line(&l);
        } else if job.accepted.is_empty() {
            let reply = job.rejected.last().map(|r| r.1.clone());
            self.job = None;
            self.line("RSET");
            self.failed = reply.map(|r| ("RCPT", r));
            self.step = Step::Reset;
        } else {
            self.line("DATA");
            self.step = Step::Data;
        }
    }

    /// `AUTH PLAIN` with the credential as its initial response. Refused unless
    /// the channel is protected and the server offers PLAIN.
    pub fn auth_plain(&mut self, cred: &Credentials) -> Result<(), Error> {
        self.need_ready()?;
        if !self.cfg.secure {
            return Err(Error::InsecureChannel);
        }
        if !self.caps.auth.iter().any(|m| m == "PLAIN") {
            return Err(Error::Unsupported("the server does not offer AUTH PLAIN"));
        }
        let (user, pass) = (cred.user.expose(), cred.pass.expose());
        if user.contains(&0) || pass.contains(&0) {
            return Err(Error::Injection("NUL in a credential"));
        }
        let mut raw = Vec::with_capacity(user.len() + pass.len() + 2);
        raw.push(0);
        raw.extend_from_slice(user);
        raw.push(0);
        raw.extend_from_slice(pass);
        let mut enc = base64_encode(&raw).into_bytes();
        wipe(&mut raw);
        self.out.reserve(enc.len() + 13);
        self.out.extend_from_slice(b"AUTH PLAIN ");
        self.out.extend_from_slice(&enc);
        self.out.extend_from_slice(b"\r\n");
        wipe(&mut enc);
        self.step = Step::Auth;
        Ok(())
    }

    fn need_ready(&self) -> Result<(), Error> {
        if self.dead || self.step != Step::Ready {
            return Err(Error::State("not ready for a command"));
        }
        Ok(())
    }

    /// Send `message` (RFC 5322 text) from `from` to `rcpts`. Nothing is sent
    /// if a check fails: the message's size, 8-bit bytes without `8BITMIME`,
    /// an address with a control character, `<`, `>` or non-ASCII text
    /// without `SMTPUTF8`, no recipient.
    pub fn send(
        &mut self,
        from: &Mailbox,
        rcpts: &[&Mailbox],
        message: &[u8],
    ) -> Result<(), Error> {
        self.need_ready()?;
        if rcpts.is_empty() || rcpts.len() > 100 {
            return Err(Error::Malformed("recipients"));
        }
        if message.len() > self.cfg.max_message
            || self
                .caps
                .size
                .is_some_and(|s| s != 0 && message.len() as u64 > s)
        {
            return Err(Error::TooLarge("message"));
        }
        let eight = message.iter().any(|&b| b >= 0x80);
        if eight && !self.caps.eight_bit_mime {
            return Err(Error::Unsupported("8-bit message, server lacks 8BITMIME"));
        }
        let mut utf8 = false;
        let mut paths = Vec::new();
        for m in core::iter::once(from).chain(rcpts.iter().copied()) {
            let spec = m.addr_spec();
            if spec.contains(|c: char| c.is_ascii_control() || c == '<' || c == '>' || c == ' ') {
                return Err(Error::Injection(
                    "control character or bracket in an address",
                ));
            }
            if !spec.is_ascii() {
                if !self.caps.smtp_utf8 {
                    return Err(Error::Unsupported(
                        "non-ASCII address, server lacks SMTPUTF8",
                    ));
                }
                utf8 = true;
            }
            paths.push(spec);
        }
        let payload = dot_stuff(message)?;
        let mut mail = alloc::format!("MAIL FROM:<{}>", paths[0]);
        if self.caps.size.is_some() {
            mail.push_str(&alloc::format!(" SIZE={}", message.len()));
        }
        if eight {
            mail.push_str(" BODY=8BITMIME");
        }
        if utf8 {
            mail.push_str(" SMTPUTF8");
        }
        self.line(&mail);
        self.job = Some(Job {
            rcpts: paths.split_off(1),
            next: 0,
            accepted: Vec::new(),
            rejected: Vec::new(),
            payload,
        });
        self.step = Step::Mail;
        Ok(())
    }

    /// `QUIT`.
    pub fn quit(&mut self) -> Result<(), Error> {
        self.need_ready()?;
        self.line("QUIT");
        self.step = Step::Quit;
        Ok(())
    }
}

fn read_caps(reply: &Reply) -> Capabilities {
    let mut caps = Capabilities::default();
    // The first line is the greeting; the rest are keywords.
    for line in reply.lines.iter().skip(1) {
        let mut words = line.split_ascii_whitespace();
        let Some(key) = words.next() else { continue };
        match key.to_ascii_uppercase().as_str() {
            "SIZE" => caps.size = Some(words.next().and_then(|n| n.parse().ok()).unwrap_or(0)),
            "8BITMIME" => caps.eight_bit_mime = true,
            "SMTPUTF8" => caps.smtp_utf8 = true,
            "STARTTLS" => caps.starttls = true,
            "AUTH" => caps.auth = words.map(|w| w.to_ascii_uppercase()).collect(),
            _ => caps.other.push(String::from(line.as_str())),
        }
    }
    caps
}
