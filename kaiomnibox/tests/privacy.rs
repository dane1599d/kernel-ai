//! Text the person did not mean to search never reaches the search engine: a
//! password typed before a host, a local path, an intranet host with a port.

use kaiomnibox::{Decision, Refused, SearchTemplate, decide};

fn t() -> SearchTemplate {
    SearchTemplate::new("https://search.example/?q=%s").unwrap()
}

/// Opened with a guessed `https`.
fn nav(typed: &str) -> String {
    match decide(typed, &t()) {
        Ok(Decision::Navigate {
            url,
            guessed_scheme: true,
        }) => url.href(),
        other => panic!("{typed:?}: {other:?}"),
    }
}

fn searched(typed: &str) {
    let got = decide(typed, &t());
    assert!(matches!(got, Ok(Decision::Search(_))), "{typed:?}: {got:?}");
}

fn refused(typed: &str, want: Refused) {
    assert_eq!(decide(typed, &t()).err(), Some(want), "{typed:?}");
}

#[test]
fn a_password_typed_before_a_host_is_refused_never_searched() {
    for s in [
        "admin:hunter2@router.lan",
        "admin:hunter2@router.lan/setup?x=1#y",
        "ADMIN:Hunter2@Router.LAN",
        "  admin:hunter2@router.lan\t",
        // An empty user or password is still the shape.
        "admin:@router.lan",
        ":hunter2@router.lan",
        // The last `@` ends the password; a `/`, `?` or `#` in it hides nothing.
        "admin:p@ss@router.lan",
        "admin:p/ss@router.lan",
        "admin:p?ss@router.lan",
        "admin:p#ss@router.lan",
        // Every host shape that is opened.
        "admin:hunter2@192.168.1.1",
        "admin:hunter2@[::1]:8080",
        "admin:hunter2@localhost:3000",
        "admin:hunter2@devbox:8080",
        "root:5432@db.internal",
        // The spoof shape: the host is what follows the `@`.
        "bank.test:login@evil.test",
        "localhost:8080@evil.test",
        // Looks the same, so refused too.
        "sip:alice@example.com",
    ] {
        refused(s, Refused::Credentials);
    }
    // Typed with its scheme, it is a URL and opens as typed.
    match decide("https://admin:hunter2@router.lan", &t()) {
        Ok(Decision::Navigate {
            url,
            guessed_scheme: false,
        }) => assert_eq!(url.href(), "https://admin:hunter2@router.lan/"),
        other => panic!("{other:?}"),
    }
    // Near misses. No `:` before the `@`, or no `@`: no password.
    for s in [
        "user@example.com",
        "me@router.lan",
        "example.com@evil.test",
        "a:b",
        "note:x",
    ] {
        searched(s);
    }
    // `mailto:` is a scheme the bar does not open, as before.
    refused("mailto:a@b.test", Refused::Unsupported);
    // A host typed first keeps an `@` in its path.
    assert_eq!(
        nav("example.com:8080/x:y@z.test"),
        "https://example.com:8080/x:y@z.test"
    );
    assert_eq!(nav("example.com/@me"), "https://example.com/@me");
}

#[test]
fn local_paths_are_refused_as_file_is() {
    for s in [
        "/Users/alice/Documents/tax-2025.pdf",
        // Spaces do not make a path a search.
        "/Users/alice/My Documents/tax 2025.pdf",
        "/etc/passwd",
        "/.ssh/id_rsa",
        "/~alice/notes",
        "/home/алиса/заметки.txt",
        "  /etc/passwd ",
        "//fileserver/hr/salaries.xlsx",
        "~/notes/x.txt",
        "~/",
        "C:\\Users\\alice\\Documents\\tax.pdf",
        "c:\\Program Files\\x",
        "C:/Users/alice",
        "d:\\",
        "C://Users",
        "\\\\fileserver\\hr\\salaries.xlsx",
        "\\\\?\\C:\\Users\\alice",
        "\\\\.\\pipe\\x",
    ] {
        refused(s, Refused::Blocked);
    }
    // Near misses.
    for s in [
        // Not a drive: no slash after the colon.
        "c:foo",
        "c:",
        // No name after the `/`: nothing private, so searched.
        "/",
        "/ hello",
        "//",
        // Not a path's shape.
        "~",
        "~alice",
        "1/2",
        "\\frac{1}{2}",
        // A leading `?` asks for a search.
        "?/etc/passwd",
    ] {
        searched(s);
    }
}

#[test]
fn one_label_with_a_port_is_an_intranet_host() {
    for (s, href) in [
        ("devbox:8080", "https://devbox:8080/"),
        ("nas:5000/admin", "https://nas:5000/admin"),
        ("db:5432", "https://db:5432/"),
        ("Dev-Box2:3000/x?y#z", "https://dev-box2:3000/x?y#z"),
        ("devbox:8080/", "https://devbox:8080/"),
        ("devbox:443", "https://devbox/"),
        ("devbox:65535", "https://devbox:65535/"),
        ("devbox:08080", "https://devbox:8080/"),
    ] {
        assert_eq!(nav(s), href, "{s}");
    }
    // Near misses.
    for s in [
        // No port: a word, as `and/or` is.
        "router/",
        "go/payroll",
        "devbox",
        // An empty port, or not digits only.
        "devbox:",
        "devbox:80a",
        "devbox:-1",
        "devbox:+80",
        "devbox:８０８０",
        // Over 65535: a number, not a port.
        "devbox:65536",
        "devbox:99999",
        "isbn:9780131103627",
        // Not one plain ASCII label that starts with a letter.
        "bücher:8080",
        "dev_box:8080",
        "-dev:80",
        "dev-:80",
        "0x10:20",
        // A time, said or asked.
        "10:30",
        "what is 10:30",
        // A scheme the bar does not open is not a name.
        "tel:911",
        "sms:12345",
    ] {
        searched(s);
    }
}
