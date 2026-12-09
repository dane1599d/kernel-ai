//! The basic URL parser (URL Standard 4.4), state by state.

use alloc::string::String;
use alloc::vec::Vec;

use crate::host::Host;
use crate::percent::{self, Set};
use crate::{Error, Path, Url, default_port, is_special};

/// The parser's states; a setter starts the parser in one of them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    SchemeStart,
    Scheme,
    NoScheme,
    SpecialRelativeOrAuthority,
    PathOrAuthority,
    Relative,
    RelativeSlash,
    SpecialAuthoritySlashes,
    SpecialAuthorityIgnoreSlashes,
    Authority,
    Host,
    Hostname,
    Port,
    File,
    FileSlash,
    FileHost,
    PathStart,
    Path,
    OpaquePath,
    Query,
    Fragment,
}

/// A Windows drive letter: an ASCII letter and `:` or `|`.
fn drive_letter(s: &[char]) -> bool {
    s.len() == 2 && s[0].is_ascii_alphabetic() && matches!(s[1], ':' | '|')
}

/// [`drive_letter`] of a buffer, without collecting it.
fn drive_letter_str(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && matches!(b[1], b':' | b'|')
}

/// A normalized Windows drive letter: an ASCII letter and `:`.
fn normalized_drive_letter(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

/// Whether `rest` starts with a Windows drive letter.
fn starts_with_drive_letter(rest: &[char]) -> bool {
    rest.len() >= 2
        && drive_letter(&rest[..2])
        && (rest.len() == 2 || matches!(rest[2], '/' | '\\' | '?' | '#'))
}

fn single_dot(s: &str) -> bool {
    s == "." || s.eq_ignore_ascii_case("%2e")
}

fn double_dot(s: &str) -> bool {
    matches!(s, "..")
        || [".%2e", "%2e.", "%2e%2e"]
            .iter()
            .any(|d| s.eq_ignore_ascii_case(d))
}

impl Url {
    fn list(&mut self) -> &mut String {
        if let Path::Opaque(_) = self.path {
            self.path = Path::List(String::new());
        }
        match &mut self.path {
            Path::List(s) | Path::Opaque(s) => s,
        }
    }

    pub(crate) fn path_is_empty(&self) -> bool {
        matches!(&self.path, Path::List(s) if s.is_empty())
    }

    pub(crate) fn first_segment(&self) -> Option<&str> {
        match &self.path {
            Path::List(s) if !s.is_empty() => s[1..].split('/').next(),
            _ => None,
        }
    }

    fn push_segment(&mut self, segment: &str) {
        let list = self.list();
        list.push('/');
        list.push_str(segment);
    }

    /// Shortens the path: drops its last segment, unless it is a `file:`
    /// URL's lone normalized drive letter.
    fn shorten(&mut self) {
        if self.scheme == "file"
            && let Path::List(s) = &self.path
            && s.len() == 3
            && normalized_drive_letter(&s[1..])
        {
            return;
        }
        let list = self.list();
        if let Some(at) = list.rfind('/') {
            list.truncate(at);
        }
    }

    pub(crate) fn empty_path(&mut self) {
        self.path = Path::List(String::new());
    }
}

/// Runs the basic URL parser on `input` into `url`, from `over` if a setter
/// gives a state. `Ok` is the spec's plain return, `Err` its failure.
pub(crate) fn run(
    input: &str,
    base: Option<&Url>,
    url: &mut Url,
    over: Option<State>,
) -> Result<(), Error> {
    let input = if over.is_none() {
        input.trim_matches(|c: char| c <= ' ')
    } else {
        input
    };
    let chars: Vec<char> = input
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let len = chars.len() as isize;
    let at =
        |p: isize| -> Option<char> { usize::try_from(p).ok().and_then(|p| chars.get(p).copied()) };
    let rest = |p: isize| -> &[char] {
        chars
            .get(usize::try_from(p + 1).unwrap_or(0)..)
            .unwrap_or(&[])
    };

    let mut state = over.unwrap_or(State::SchemeStart);
    let mut buffer = String::new();
    let (mut at_sign_seen, mut inside_brackets, mut password_token_seen) = (false, false, false);
    let mut p: isize = 0;

    loop {
        let c = at(p);
        match state {
            State::SchemeStart => match c {
                Some(c) if c.is_ascii_alphabetic() => {
                    buffer.push(c.to_ascii_lowercase());
                    state = State::Scheme;
                }
                _ if over.is_none() => {
                    state = State::NoScheme;
                    p -= 1;
                }
                _ => return Err(Error::Refused),
            },
            State::Scheme => match c {
                Some(c) if c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.') => {
                    buffer.push(c.to_ascii_lowercase());
                }
                Some(':') => {
                    if over.is_some()
                        && (url.special() != is_special(&buffer)
                            || ((url.includes_credentials() || url.port.is_some())
                                && buffer == "file")
                            || (url.scheme == "file" && url.host == Some(Host::Empty)))
                    {
                        return Ok(());
                    }
                    url.scheme = core::mem::take(&mut buffer);
                    if over.is_some() {
                        if url.port.is_some() && url.port == default_port(&url.scheme) {
                            url.port = None;
                        }
                        return Ok(());
                    }
                    if url.scheme == "file" {
                        state = State::File;
                    } else if url.special() && base.is_some_and(|b| b.scheme == url.scheme) {
                        state = State::SpecialRelativeOrAuthority;
                    } else if url.special() {
                        state = State::SpecialAuthoritySlashes;
                    } else if rest(p).first() == Some(&'/') {
                        state = State::PathOrAuthority;
                        p += 1;
                    } else {
                        url.path = Path::Opaque(String::new());
                        state = State::OpaquePath;
                    }
                }
                _ if over.is_none() => {
                    buffer.clear();
                    state = State::NoScheme;
                    p = -1;
                }
                _ => return Err(Error::Refused),
            },
            State::NoScheme => {
                let base = match base {
                    Some(b) if !b.has_opaque_path() || c == Some('#') => b,
                    _ => return Err(Error::MissingSchemeNonRelativeUrl),
                };
                if base.has_opaque_path() {
                    url.scheme = base.scheme.clone();
                    url.path = base.path.clone();
                    url.query = base.query.clone();
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                } else {
                    state = if base.scheme == "file" {
                        State::File
                    } else {
                        State::Relative
                    };
                    p -= 1;
                }
            }
            State::SpecialRelativeOrAuthority => {
                if c == Some('/') && rest(p).first() == Some(&'/') {
                    state = State::SpecialAuthorityIgnoreSlashes;
                    p += 1;
                } else {
                    state = State::Relative;
                    p -= 1;
                }
            }
            State::PathOrAuthority => {
                if c == Some('/') {
                    state = State::Authority;
                } else {
                    state = State::Path;
                    p -= 1;
                }
            }
            State::Relative => {
                let base = base.ok_or(Error::MissingSchemeNonRelativeUrl)?;
                url.scheme = base.scheme.clone();
                if c == Some('/') || (url.special() && c == Some('\\')) {
                    state = State::RelativeSlash;
                } else {
                    url.username = base.username.clone();
                    url.password = base.password.clone();
                    url.host = base.host.clone();
                    url.port = base.port;
                    url.path = base.path.clone();
                    url.query = base.query.clone();
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(_) => {
                            url.query = None;
                            url.shorten();
                            state = State::Path;
                            p -= 1;
                        }
                        None => {}
                    }
                }
            }
            State::RelativeSlash => {
                if url.special() && matches!(c, Some('/' | '\\')) {
                    state = State::SpecialAuthorityIgnoreSlashes;
                } else if c == Some('/') {
                    state = State::Authority;
                } else {
                    let base = base.ok_or(Error::MissingSchemeNonRelativeUrl)?;
                    url.username = base.username.clone();
                    url.password = base.password.clone();
                    url.host = base.host.clone();
                    url.port = base.port;
                    state = State::Path;
                    p -= 1;
                }
            }
            State::SpecialAuthoritySlashes => {
                if c == Some('/') && rest(p).first() == Some(&'/') {
                    p += 1;
                } else {
                    p -= 1;
                }
                state = State::SpecialAuthorityIgnoreSlashes;
            }
            State::SpecialAuthorityIgnoreSlashes => {
                if !matches!(c, Some('/' | '\\')) {
                    state = State::Authority;
                    p -= 1;
                }
            }
            State::Authority => match c {
                Some('@') => {
                    if at_sign_seen {
                        buffer.insert_str(0, "%40");
                    }
                    at_sign_seen = true;
                    for ch in buffer.chars() {
                        if ch == ':' && !password_token_seen {
                            password_token_seen = true;
                            continue;
                        }
                        let target = if password_token_seen {
                            &mut url.password
                        } else {
                            &mut url.username
                        };
                        percent::encode_char(ch, Set::Userinfo, target);
                    }
                    buffer.clear();
                }
                _ if matches!(c, None | Some('/' | '?' | '#'))
                    || (url.special() && c == Some('\\')) =>
                {
                    if at_sign_seen && buffer.is_empty() {
                        return Err(Error::HostMissing);
                    }
                    p -= buffer.chars().count() as isize + 1;
                    buffer.clear();
                    state = State::Host;
                }
                Some(c) => buffer.push(c),
                None => {}
            },
            State::Host | State::Hostname => {
                let ends =
                    matches!(c, None | Some('/' | '?' | '#')) || (url.special() && c == Some('\\'));
                if over.is_some() && url.scheme == "file" {
                    p -= 1;
                    state = State::FileHost;
                } else if c == Some(':') && !inside_brackets {
                    if buffer.is_empty() {
                        return Err(Error::HostMissing);
                    }
                    if over == Some(State::Hostname) {
                        return Err(Error::Refused);
                    }
                    url.host = Some(Host::parse(&buffer, !url.special())?);
                    buffer.clear();
                    state = State::Port;
                } else if ends {
                    p -= 1;
                    if url.special() && buffer.is_empty() {
                        return Err(Error::HostMissing);
                    }
                    if over.is_some()
                        && buffer.is_empty()
                        && (url.includes_credentials() || url.port.is_some())
                    {
                        return Err(Error::Refused);
                    }
                    url.host = Some(Host::parse(&buffer, !url.special())?);
                    buffer.clear();
                    state = State::PathStart;
                    if over.is_some() {
                        return Ok(());
                    }
                } else if let Some(c) = c {
                    match c {
                        '[' => inside_brackets = true,
                        ']' => inside_brackets = false,
                        _ => {}
                    }
                    buffer.push(c);
                }
            }
            State::Port => {
                let ends =
                    matches!(c, None | Some('/' | '?' | '#')) || (url.special() && c == Some('\\'));
                match c {
                    Some(d) if d.is_ascii_digit() => buffer.push(d),
                    _ if ends || over.is_some() => {
                        if !buffer.is_empty() {
                            let port = buffer.bytes().fold(0u32, |n, d| {
                                n.saturating_mul(10).saturating_add(u32::from(d - b'0'))
                            });
                            let port = u16::try_from(port).map_err(|_| Error::PortOutOfRange)?;
                            url.port = (Some(port) != default_port(&url.scheme)).then_some(port);
                            buffer.clear();
                            if over.is_some() {
                                return Ok(());
                            }
                        }
                        if over.is_some() {
                            return Err(Error::Refused);
                        }
                        state = State::PathStart;
                        p -= 1;
                    }
                    _ => return Err(Error::PortInvalid),
                }
            }
            State::File => {
                url.scheme = String::from("file");
                url.host = Some(Host::Empty);
                if matches!(c, Some('/' | '\\')) {
                    state = State::FileSlash;
                } else if let Some(base) = base.filter(|b| b.scheme == "file") {
                    url.host = base.host.clone();
                    url.path = base.path.clone();
                    url.query = base.query.clone();
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        Some(_) => {
                            url.query = None;
                            if !starts_with_drive_letter(rest(p - 1)) {
                                url.shorten();
                            } else {
                                url.empty_path();
                            }
                            state = State::Path;
                            p -= 1;
                        }
                        None => {}
                    }
                } else {
                    state = State::Path;
                    p -= 1;
                }
            }
            State::FileSlash => {
                if matches!(c, Some('/' | '\\')) {
                    state = State::FileHost;
                } else {
                    if let Some(base) = base.filter(|b| b.scheme == "file") {
                        url.host = base.host.clone();
                        if !starts_with_drive_letter(rest(p - 1))
                            && let Some(first) =
                                base.first_segment().filter(|s| normalized_drive_letter(s))
                        {
                            let first = String::from(first);
                            url.push_segment(&first);
                        }
                    }
                    state = State::Path;
                    p -= 1;
                }
            }
            State::FileHost => {
                if matches!(c, None | Some('/' | '\\' | '?' | '#')) {
                    p -= 1;
                    if over.is_none() && drive_letter_str(&buffer) {
                        state = State::Path;
                    } else if buffer.is_empty() {
                        url.host = Some(Host::Empty);
                        if over.is_some() {
                            return Ok(());
                        }
                        state = State::PathStart;
                    } else {
                        let mut host = Host::parse(&buffer, false)?;
                        if host == Host::Domain(String::from("localhost")) {
                            host = Host::Empty;
                        }
                        url.host = Some(host);
                        if over.is_some() {
                            return Ok(());
                        }
                        buffer.clear();
                        state = State::PathStart;
                    }
                } else if let Some(c) = c {
                    buffer.push(c);
                }
            }
            State::PathStart => {
                if url.special() {
                    state = State::Path;
                    if !matches!(c, Some('/' | '\\')) {
                        p -= 1;
                    }
                } else if over.is_none() && c == Some('?') {
                    url.query = Some(String::new());
                    state = State::Query;
                } else if over.is_none() && c == Some('#') {
                    url.fragment = Some(String::new());
                    state = State::Fragment;
                } else if c.is_some() {
                    state = State::Path;
                    if c != Some('/') {
                        p -= 1;
                    }
                } else if over.is_some() && url.host.is_none() {
                    url.push_segment("");
                }
            }
            State::Path => {
                let slash = c == Some('/') || (url.special() && c == Some('\\'));
                if c.is_none() || slash || (over.is_none() && matches!(c, Some('?' | '#'))) {
                    if double_dot(&buffer) {
                        url.shorten();
                        if !slash {
                            url.push_segment("");
                        }
                    } else if single_dot(&buffer) && !slash {
                        url.push_segment("");
                    } else if !single_dot(&buffer) {
                        if url.scheme == "file" && url.path_is_empty() && drive_letter_str(&buffer)
                        {
                            buffer.replace_range(1..2, ":");
                        }
                        url.push_segment(&buffer);
                    }
                    buffer.clear();
                    match c {
                        Some('?') => {
                            url.query = Some(String::new());
                            state = State::Query;
                        }
                        Some('#') => {
                            url.fragment = Some(String::new());
                            state = State::Fragment;
                        }
                        _ => {}
                    }
                } else if let Some(c) = c {
                    percent::encode_char(c, Set::Path, &mut buffer);
                }
            }
            State::OpaquePath => {
                let Path::Opaque(path) = &mut url.path else {
                    return Err(Error::Refused);
                };
                match c {
                    Some('?') => {
                        url.query = Some(String::new());
                        state = State::Query;
                    }
                    Some('#') => {
                        url.fragment = Some(String::new());
                        state = State::Fragment;
                    }
                    Some(' ') => {
                        if matches!(rest(p).first(), Some('?' | '#')) {
                            path.push_str("%20");
                        } else {
                            path.push(' ');
                        }
                    }
                    Some(c) => percent::encode_char(c, Set::C0Control, path),
                    None => {}
                }
            }
            State::Query => {
                if c.is_none() || (over.is_none() && c == Some('#')) {
                    let set = if url.special() {
                        Set::SpecialQuery
                    } else {
                        Set::Query
                    };
                    let query = url.query.get_or_insert_with(String::new);
                    percent::encode_str(&buffer, set, query);
                    buffer.clear();
                    if c == Some('#') {
                        url.fragment = Some(String::new());
                        state = State::Fragment;
                    }
                } else if let Some(c) = c {
                    buffer.push(c);
                }
            }
            State::Fragment => {
                if let Some(c) = c {
                    let fragment = url.fragment.get_or_insert_with(String::new);
                    percent::encode_char(c, Set::Fragment, fragment);
                }
            }
        }
        if p >= len {
            return Ok(());
        }
        p += 1;
    }
}
