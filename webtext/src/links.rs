//! A page's links: each one's text, its `href` and the host the `href`
//! names. The host is read from the `href` alone, as a browser's URL parser
//! reads it, never from the text a person sees: `<a href=
//! "https://paypal.com@evil.example/">paypal.com</a>` goes to
//! `evil.example`, and so says its host. No link is followed.
//!
//! Read for an `https:` page, which is what `net_fetch` reads: a relative
//! `href` (`/a`, `b.html`, `https:c`) stays on the page's host, which this
//! reports as `None`.

use alloc::string::String;

/// A link a person can see on the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    /// The link's visible text, filtered as the page's text is.
    pub text: String,
    /// The `href`, with the tabs and newlines a URL parser takes out removed.
    pub href: String,
    /// The host the `href` names, ASCII-lowercased; for a relative one,
    /// the host of the page's `<base href>` if it names one, else `None`:
    /// the page's own host.
    pub host: Option<String>,
    /// The text was longer than is kept, and is its start.
    pub cut: bool,
}

/// Why a link was not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Neither `http`, `https` nor relative (`javascript:`, `data:`,
    /// `mailto:`).
    Scheme,
    /// A host this cannot read as written: empty, non-ASCII (whose shown
    /// form may be a lookalike), percent-encoded, or with a bad port.
    Host,
    /// A control or a character that draws nothing in the `href`, or an
    /// `href` longer than an attribute value is kept.
    Unreadable,
}

/// The scheme of the URL relative links are read against: the page's
/// (`https:` for what `net_fetch` reads) or its `<base href>`'s.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scheme {
    Http,
    #[default]
    Https,
}

impl Scheme {
    fn name(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
        }
    }
}

/// A `<base href>`: the scheme and host it sets for relative links (`None`
/// for one that is itself relative, so on the page's host). A base whose
/// URL is refused or not `http`/`https` is refused, and so are relative
/// links under it.
pub fn base(raw: &str, cut: bool) -> Result<(Scheme, Option<String>), Refused> {
    let (href, host) = read(raw, cut, Scheme::Https)?;
    let scheme = match href.split_once(':').map(|(s, _)| s.to_ascii_lowercase()) {
        Some(s) if s == "http" && host.is_some() => Scheme::Http,
        _ => Scheme::Https,
    };
    Ok((scheme, host))
}

/// The `href` as a URL parser reads it against a base of scheme `base`, and
/// the host it names.
pub fn read(raw: &str, cut: bool, base: Scheme) -> Result<(String, Option<String>), Refused> {
    if cut {
        return Err(Refused::Unreadable);
    }
    // The parser trims C0 controls and spaces from both ends and takes tabs
    // and newlines out of the middle.
    let trimmed = raw.trim_matches(|c: char| c <= ' ');
    let href: String = trimmed
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    if href
        .chars()
        .any(|c| c.is_control() || textsafe::draws_nothing(c))
    {
        return Err(Refused::Unreadable);
    }
    let host = host_of(&href, base)?;
    Ok((href, host))
}

/// The host `href` names, or `None` for one relative to the base.
fn host_of(href: &str, base: Scheme) -> Result<Option<String>, Refused> {
    // For `http` and `https` a `\` is a `/`.
    let url: String = href
        .chars()
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    let scheme_end = url.find([':', '/', '?', '#']);
    let authority = match scheme_end {
        Some(at) if url.as_bytes()[at] == b':' && is_scheme(&url[..at]) => {
            let scheme = url[..at].to_ascii_lowercase();
            let rest = &url[at + 1..];
            match scheme.as_str() {
                // In the base's own scheme, `https:x` and `https:/x` are
                // paths there: only two slashes start an authority. In the
                // other, any slashes, or none, do.
                s if s == base.name() && !rest.starts_with("//") => return Ok(None),
                "http" | "https" => rest.trim_start_matches('/'),
                _ => return Err(Refused::Scheme),
            }
        }
        _ => match url.strip_prefix("//") {
            Some(rest) => rest.trim_start_matches('/'),
            None => return Ok(None),
        },
    };
    let authority = &authority[..authority.find(['/', '?', '#']).unwrap_or(authority.len())];
    // Whatever is before the last `@` is a user name and password.
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let (host, port) = if let Some(v6) = host_port.strip_prefix('[') {
        let close = v6.find(']').ok_or(Refused::Host)?;
        (&host_port[..close + 2], &v6[close + 1..])
    } else {
        let at = host_port.find(':').unwrap_or(host_port.len());
        let host = &host_port[..at];
        let fine = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_');
        if host.is_empty() || !host.chars().all(fine) {
            return Err(Refused::Host);
        }
        (host, &host_port[at..])
    };
    // A port is at most 65535; an empty one is no port.
    if let Some(digits) = port.strip_prefix(':') {
        let fits = digits.bytes().try_fold(0u16, |n, d| {
            d.is_ascii_digit()
                .then_some(())
                .and_then(|_| n.checked_mul(10)?.checked_add(u16::from(d - b'0')))
        });
        if fits.is_none() {
            return Err(Refused::Host);
        }
    } else if !port.is_empty() {
        return Err(Refused::Host);
    }
    if let Some(inner) = host.strip_prefix('[') {
        let address = ipv6(&inner[..inner.len() - 1]).ok_or(Refused::Host)?;
        return Ok(Some(serialize_ipv6(&address)));
    }
    let host = host.to_ascii_lowercase();
    // A punycode label is a host whose shown form may be a lookalike, as a
    // non-ASCII one is; one that is not valid punycode goes nowhere.
    if host.split('.').any(|label| label.starts_with("xn--")) {
        return Err(Refused::Host);
    }
    ipv4(&host).map(Some)
}

/// An IPv6 address's eight pieces, read by the WHATWG parser; `None` for
/// one it refuses.
fn ipv6(input: &str) -> Option<[u16; 8]> {
    let c: alloc::vec::Vec<char> = input.chars().collect();
    let at = |i: usize| c.get(i).copied();
    let mut address = [0u16; 8];
    let (mut piece, mut pointer) = (0usize, 0usize);
    let mut compress = None;
    if at(0) == Some(':') {
        if at(1) != Some(':') {
            return None;
        }
        pointer = 2;
        piece = 1;
        compress = Some(1);
    }
    while let Some(ch) = at(pointer) {
        if piece == 8 {
            return None;
        }
        if ch == ':' {
            if compress.is_some() {
                return None;
            }
            pointer += 1;
            piece += 1;
            compress = Some(piece);
            continue;
        }
        let (mut value, mut length) = (0u32, 0usize);
        while length < 4
            && let Some(d) = at(pointer).and_then(|h| h.to_digit(16))
        {
            value = value * 16 + d;
            pointer += 1;
            length += 1;
        }
        match at(pointer) {
            Some('.') => {
                if length == 0 || piece > 6 {
                    return None;
                }
                pointer -= length;
                let mut seen = 0;
                while at(pointer).is_some() {
                    if seen > 0 {
                        if at(pointer) != Some('.') || seen >= 4 {
                            return None;
                        }
                        pointer += 1;
                    }
                    let mut part: Option<u32> = None;
                    while let Some(d) = at(pointer).and_then(|h| h.to_digit(10)) {
                        part = match part {
                            None => Some(d),
                            Some(0) => return None,
                            Some(p) => Some(p * 10 + d),
                        };
                        if part > Some(255) {
                            return None;
                        }
                        pointer += 1;
                    }
                    let part = part?;
                    address[piece] = address[piece] * 0x100 + part as u16;
                    seen += 1;
                    if seen == 2 || seen == 4 {
                        piece += 1;
                    }
                }
                if seen != 4 {
                    return None;
                }
                break;
            }
            Some(':') => {
                pointer += 1;
                at(pointer)?;
            }
            Some(_) => return None,
            None => {}
        }
        address[piece] = value as u16;
        piece += 1;
    }
    match compress {
        Some(compress) => {
            let mut swaps = piece - compress;
            let mut i = 7;
            while i != 0 && swaps > 0 {
                address.swap(i, compress + swaps - 1);
                i -= 1;
                swaps -= 1;
            }
        }
        None if piece != 8 => return None,
        None => {}
    }
    Some(address)
}

/// An IPv6 address as a browser writes it: bracketed, lowercase hex
/// without leading zeros, the first longest run of two or more zero
/// pieces as `::`.
fn serialize_ipv6(address: &[u16; 8]) -> String {
    let mut best: Option<(usize, usize)> = None;
    let mut i = 0;
    while i < 8 {
        let run = address[i..].iter().take_while(|&&p| p == 0).count();
        if run > 1 && best.is_none_or(|(_, len)| run > len) {
            best = Some((i, run));
        }
        i += run.max(1);
    }
    let mut out = String::from("[");
    let mut i = 0;
    while i < 8 {
        if let Some((start, len)) = best.filter(|&(start, _)| start == i) {
            out.push_str(if start == 0 { "::" } else { ":" });
            i += len;
            continue;
        }
        out.push_str(&alloc::format!("{:x}", address[i]));
        if i != 7 {
            out.push(':');
        }
        i += 1;
    }
    out.push(']');
    out
}

/// A host whose last label is a number is an IPv4 address, read by the
/// WHATWG rules (decimal, `0x` hex and leading-zero octal parts, the last
/// filling what is left), and refused if it is not one; any other host is
/// as it is.
fn ipv4(host: &str) -> Result<String, Refused> {
    let mut labels: alloc::vec::Vec<&str> = host.split('.').collect();
    if labels.len() > 1 && labels.last() == Some(&"") {
        labels.pop();
    }
    let number = |label: &str| -> Option<u64> {
        let (digits, radix) = match label.as_bytes() {
            [b'0', b'x' | b'X', ..] => (&label[2..], 16),
            [b'0', _, ..] => (&label[1..], 8),
            _ => (label, 10),
        };
        if digits.is_empty() {
            return (radix == 16).then_some(0);
        }
        digits.chars().try_fold(0u64, |n, c| {
            let d = u64::from(c.to_digit(radix)?);
            n.checked_mul(u64::from(radix))?
                .checked_add(d)
                .filter(|&v| v < 1 << 40)
        })
    };
    let last = labels.last().copied().unwrap_or("");
    let numeric = !last.is_empty()
        && (last.bytes().all(|b| b.is_ascii_digit())
            || (last.len() >= 2
                && last[..2].eq_ignore_ascii_case("0x")
                && last[2..].bytes().all(|b| b.is_ascii_hexdigit())));
    if !numeric {
        return Ok(String::from(host));
    }
    if labels.len() > 4 || labels.iter().any(|l| l.is_empty()) {
        return Err(Refused::Host);
    }
    let parts: alloc::vec::Vec<u64> = labels
        .iter()
        .map(|l| number(l))
        .collect::<Option<_>>()
        .ok_or(Refused::Host)?;
    let (last, rest) = parts.split_last().ok_or(Refused::Host)?;
    if rest.iter().any(|&p| p > 255) || *last >= 1 << (8 * (5 - parts.len())) {
        return Err(Refused::Host);
    }
    let mut address = *last;
    for (i, &p) in rest.iter().enumerate() {
        address += p << (8 * (3 - i));
    }
    let b = address.to_be_bytes();
    Ok(alloc::format!("{}.{}.{}.{}", b[4], b[5], b[6], b[7]))
}

/// Whether `href` starts with its authority (`//host`, `\\host`), as a URL
/// parser reads it: it takes its scheme from the base.
pub fn scheme_relative(href: &str) -> bool {
    let href: String = href
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .take(2)
        .collect();
    href.len() == 2 && href.chars().all(|c| c == '/' || c == '\\')
}

/// A URL scheme: a letter, then letters, digits, `+`, `-` and `.`.
fn is_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(href: &str) -> Result<Option<String>, Refused> {
        read(href, false, Scheme::Https).map(|(_, host)| host)
    }

    fn named(h: &str) -> Result<Option<String>, Refused> {
        Ok(Some(String::from(h)))
    }

    #[test]
    fn the_host_is_the_one_a_url_parser_reads() {
        assert_eq!(host("https://Example.COM/a"), named("example.com"));
        assert_eq!(host("http://example.com:8080"), named("example.com"));
        assert_eq!(
            host("https://paypal.com@evil.example/"),
            named("evil.example")
        );
        assert_eq!(host("https://a:b@c@evil.example/"), named("evil.example"));
        assert_eq!(
            host("https://evil.example\\@paypal.com/"),
            named("evil.example")
        );
        assert_eq!(host("https:///\\evil.example/"), named("evil.example"));
        assert_eq!(host("//evil.example/x"), named("evil.example"));
        assert_eq!(host("http:evil.example"), named("evil.example"));
        assert_eq!(host("https:/bank.example/login"), Ok(None));
        assert_eq!(host("https:\\bank.example/login"), Ok(None));
        assert_eq!(host("https:\\\\evil.example/"), named("evil.example"));
        assert_eq!(host("  https://ex\tam\nple.com/ "), named("example.com"));
        assert_eq!(
            host("https://evil.example?@paypal.com"),
            named("evil.example")
        );
        assert_eq!(
            host("https://evil.example#@paypal.com"),
            named("evil.example")
        );
        assert_eq!(host("https://[::1]:80/"), named("[::1]"));
        assert_eq!(host("https://bank.example:/"), named("bank.example"));
        assert_eq!(host("https://0x7f.1/"), named("127.0.0.1"));
        assert_eq!(host("https://127.0.0.1./"), named("127.0.0.1"));
        assert_eq!(host("https://2130706433/"), named("127.0.0.1"));
    }

    /// Under an `http:` base, `https:x` names a host and `http:x` is a path.
    #[test]
    fn the_bases_scheme_decides_what_a_bare_scheme_means() {
        let under_http = |href| read(href, false, Scheme::Http).map(|(_, host)| host);
        assert_eq!(
            under_http("https:evil.example/login"),
            named("evil.example")
        );
        assert_eq!(under_http("http:path/x"), Ok(None));
        assert_eq!(
            base("http://bank.example/", false),
            Ok((Scheme::Http, Some("bank.example".into())))
        );
        assert_eq!(base("/dir/", false), Ok((Scheme::Https, None)));
        assert_eq!(base("javascript:x", false), Err(Refused::Scheme));
    }

    #[test]
    fn relative_links_stay_on_the_page() {
        for href in [
            "/a",
            "b.html",
            "?q=1",
            "#top",
            "https:c",
            "",
            "./paypal.com",
        ] {
            assert_eq!(host(href), Ok(None), "{href}");
        }
    }

    #[test]
    fn unreadable_links_are_refused() {
        assert_eq!(host("javascript:alert(1)"), Err(Refused::Scheme));
        assert_eq!(host("java\nscript:alert(1)"), Err(Refused::Scheme));
        assert_eq!(host("data:text/html,x"), Err(Refused::Scheme));
        assert_eq!(host("mailto:a@b.c"), Err(Refused::Scheme));
        assert_eq!(host("https://p\u{430}ypal.com/"), Err(Refused::Host));
        assert_eq!(host("https://%65vil.example/"), Err(Refused::Host));
        assert_eq!(host("https://evil.example:80x/"), Err(Refused::Host));
        assert_eq!(host("https://bank.example:65536/"), Err(Refused::Host));
        assert_eq!(host("https://bank.example:70000/login"), Err(Refused::Host));
        assert_eq!(host("https://bank.example.1/"), Err(Refused::Host));
        assert_eq!(host("https://256.0.0.1/"), Err(Refused::Host));
        assert_eq!(host("https://"), Err(Refused::Host));
        assert_eq!(host("https://[zz]/"), Err(Refused::Host));
        assert_eq!(
            host("https://ev\u{200B}il.example/"),
            Err(Refused::Unreadable)
        );
        assert_eq!(
            host("https://evil.example/\u{7}x"),
            Err(Refused::Unreadable)
        );
        assert_eq!(
            read("https://x/", true, Scheme::Https),
            Err(Refused::Unreadable)
        );
    }
}
