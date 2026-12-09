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

/// The `href` as a URL parser reads it, and the host it names.
pub fn read(raw: &str, cut: bool) -> Result<(String, Option<String>), Refused> {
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
    let host = host_of(&href)?;
    Ok((href, host))
}

/// The host `href` names, or `None` for one relative to an `https:` page.
fn host_of(href: &str) -> Result<Option<String>, Refused> {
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
                // On an `https:` page, `https:x` and `https:/x` are paths
                // there: only two slashes start an authority.
                "https" if !rest.starts_with("//") => return Ok(None),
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
        let inner = &v6[..close];
        if inner.is_empty()
            || !inner
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return Err(Refused::Host);
        }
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
    if let Some(digits) = port.strip_prefix(':') {
        if !digits.chars().all(|c| c.is_ascii_digit()) {
            return Err(Refused::Host);
        }
    } else if !port.is_empty() {
        return Err(Refused::Host);
    }
    Ok(Some(host.to_ascii_lowercase()))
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
        read(href, false).map(|(_, host)| host)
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
        assert_eq!(read("https://x/", true), Err(Refused::Unreadable));
    }
}
