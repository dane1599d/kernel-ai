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
        // Any `@` after the `:` can end the password, but one right after
        // white space, which starts a handle (`site:twitter.com @nasa`); a
        // `/`, `?` or `#` in it hides nothing.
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

#[test]
fn white_space_never_sends_a_password_to_the_engine() {
    for s in [
        "admin:correct horse battery staple@router.lan",
        "admin:p\tss@router.lan",
        "admin:p\u{a0}ss@router.lan",
        "admin:hunter2@router.lan/my page",
        "admin:hunter2@router.lan is it",
        // Wide or invisible space at the ends goes, as a plain space does.
        "admin:hunter2@router.lan\u{a0}",
        "admin:hunter2@router.lan\u{3000}",
        "admin:hunter2@router.lan\u{200B}",
        "\u{a0}admin:hunter2@router.lan",
        "\u{FEFF}admin:hunter2@router.lan",
        // A host typed first keeps an `@` in its path only when it opens.
        "example.com:8080/x:y@z.test and more",
    ] {
        refused(s, Refused::Credentials);
    }
    assert_eq!(nav("\u{a0}example.com\u{200B}"), "https://example.com/");
    // Near misses: a space in the user, or at the start of the password, is
    // a sentence.
    for s in [
        "error: user@example.com not found",
        "RE: lunch@noon",
        "how to log in: admin@router",
        "Q: who is @someone",
    ] {
        searched(s);
    }
}

#[test]
fn a_password_is_refused_before_a_host_the_bar_would_not_open() {
    for s in [
        "admin:hunter2@router",
        "pi:raspberry@raspberrypi",
        "admin:x@db/app",
        "jdbc:mysql://root:pw@db/app",
        "admin:x@router.lan.",
        "admin:x@192.168.1.1.",
        "admin:x@my_nas.lan",
        "admin:x@router.lan:",
        "admin:x@router:99999",
        "admin:x@router:22",
        "admin:x@router\\x",
        ":hunter2@router",
        "from:alice@example.com",
    ] {
        refused(s, Refused::Credentials);
    }
    // A user that starts with a digit, then one bare word: a time and a place.
    for s in ["10:30@office", "10:30@office."] {
        searched(s);
    }
}

#[test]
fn a_password_never_opens_a_host_named_after_its_user() {
    for s in [
        "admin:1234/abc@router.lan",
        "root:2024#Secure@db.internal",
        "admin:1234?x@router.lan",
        "devbox:8080/x:y@z.test",
    ] {
        refused(s, Refused::Credentials);
    }
    // A host typed by its name first keeps an `@` in its path.
    assert_eq!(
        nav("router.lan:1234/abc@evil.test"),
        "https://router.lan:1234/abc@evil.test"
    );
    assert_eq!(nav("localhost:3000/@me"), "https://localhost:3000/@me");
}

#[test]
fn any_at_after_the_colon_can_end_a_password() {
    for s in [
        "admin:hunter2@router.lan/@scope/pkg",
        "admin:hunter2@router.lan/?e=me@x.test",
        "admin:hunter2@router.lan@",
        "admin:p@ss@router.lan/@x",
    ] {
        refused(s, Refused::Credentials);
    }
    // Near misses: no `:` before an `@`, so no password.
    for s in [
        "me@router.lan:8080",
        "me@router.lan:8080/x",
        "git@github.com:x/y",
    ] {
        searched(s);
    }
}

#[test]
fn a_label_takes_only_a_port_a_server_is_typed_with() {
    for (s, href) in [
        ("devbox:80", "https://devbox:80/"),
        ("devbox:1024", "https://devbox:1024/"),
        ("db:5432/x", "https://db:5432/x"),
    ] {
        assert_eq!(nav(s), href, "{s}");
    }
    // Near misses: a verse, a version, a status, a count.
    for s in [
        "john3:16",
        "jer29:11",
        "postgres:16",
        "node:20",
        "python:3",
        "chapter:12",
        "error:404",
        "x:1",
        "devbox:0",
        "devbox:442",
        "devbox:1023",
    ] {
        searched(s);
    }
}

#[test]
fn a_scheme_name_with_a_port_is_not_an_intranet_host() {
    for s in [
        "sip:5060",
        "sips:5061",
        "xmpp:5222",
        "irc:6667",
        "ssh:2222",
        "git:9418",
        "news:8080",
        "urn:8080",
        "callto:8080",
        // r406: `jar:`, `intent:`, `chrome:` and `kai:` are searched, with
        // digits after them too.
        "jar:8080",
        "intent:8080",
        "chrome:8080",
        "kai:8080",
        // Any case.
        "TEL:911",
        "TEL:5060",
        "Tel:8080",
        "SMS:8080",
        "MAILTO:8080",
        "SSH:2222",
    ] {
        searched(s);
    }
    // A blocked scheme stays blocked in a host and port's dress.
    for s in [
        "javascript:0",
        "about:80",
        "javascript:8080",
        "about:8080",
        "data:1024",
        "file:443",
        "view-source:8080",
        "vbscript:8080",
        "blob:8080",
        "filesystem:8080",
    ] {
        refused(s, Refused::Blocked);
    }
}

#[test]
fn more_local_path_shapes_are_refused() {
    for s in [
        "\u{a0}/Users/alice/x",
        "\u{3000}/Users/alice",
        "\u{200B}/Users/alice",
        "\u{FEFF}C:\\Users\\alice",
        "\u{a0}C:\\Users\\alice",
        "~alice/notes",
        "~alice/",
        "./x",
        "../x",
        "./secrets/passwords.txt",
        "../Documents/tax.pdf",
        "%USERPROFILE%\\Documents\\tax.pdf",
        "%USERPROFILE%/Documents",
        "$HOME/x",
        "$HOME\\x",
        "${HOME}/x",
        "\\Users\\alice\\Documents\\tax.pdf",
        "\\Program Files\\x",
        // Each of a name's characters after `/`.
        "/_private/x",
        "/$HOME",
        "/-x",
        "/~",
        "/.env",
    ] {
        refused(s, Refused::Blocked);
    }
    // Near misses: no folder's name follows.
    for s in [
        "~5/10",
        "$5/month",
        "$HOME",
        "%20",
        "%%/x",
        "\\x",
        "\\alpha",
        "Documents/tax.pdf",
    ] {
        searched(s);
    }
}

#[test]
fn no_password_shape_is_searched_or_opened() {
    let users = [
        "admin",
        "ADMIN",
        "",
        "root",
        "pi",
        "web-admin",
        "user_1",
        "alice@corp.test",
    ];
    let passwords = [
        "hunter2",
        "",
        "p@ss",
        "p/ss",
        "p?ss",
        "p#ss",
        "p:ss",
        "p\\ss",
        "123456",
        "correct horse",
        "p\tss",
        "p\u{a0}ss",
        "1234/abc",
        "2024#Secure",
        "80?x",
    ];
    let hosts = [
        "router.lan",
        "ROUTER.LAN",
        "192.168.1.1",
        "[::1]",
        "[fe80::1]:8080",
        "localhost",
        "localhost:3000",
        "router.lan:8080",
        "router",
        "router:8080",
        "router:22",
        "router:99999",
        "router.lan:",
        "router.lan.",
        "192.168.1.1.",
        "my_nas.lan",
        "raspberrypi",
        "db",
        "xn--bcher-kva.de",
        "bücher.de",
    ];
    let around = [
        "{}",
        "{}/setup",
        "{}/@scope/pkg",
        "{}/?e=me@x.test",
        "{}?a=1",
        "{}#x",
        "{}\\x",
        "{}/my page",
        "{} is it",
        "  {}\t",
        "\u{a0}{}",
        "{}\u{a0}",
        "\u{200B}{}",
        "{}\u{200B}",
        "\u{FEFF}{}",
        "{}\u{3000}",
        "jdbc:mysql://{}/app",
    ];
    let tpl = t();
    let mut n = 0;
    for a in around {
        for u in users {
            for p in passwords {
                for h in hosts {
                    let s = a.replace("{}", &format!("{u}:{p}@{h}"));
                    assert_eq!(decide(&s, &tpl).err(), Some(Refused::Credentials), "{s:?}");
                    n += 1;
                }
            }
        }
    }
    assert_eq!(n, 17 * 8 * 15 * 20);
}

#[test]
fn invisible_format_characters_go_from_the_ends_and_hide_no_host() {
    // Each is trimmed, and skipped in a password's host (rc306: it ended the
    // host before): what Windows puts before a path copied from a file's
    // Security tab, the bidi marks, the joiners, the soft hyphen, the
    // zero-width space and the BOM.
    let marks = [
        '\u{AD}', '\u{61C}', '\u{180E}', '\u{200C}', '\u{200D}', '\u{200E}', '\u{200F}',
        '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2060}', '\u{2061}',
        '\u{2062}', '\u{2063}', '\u{2064}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        '\u{200B}', '\u{FEFF}',
    ];
    for m in marks {
        for s in [
            format!("admin:hunter2@router.lan{m}"),
            format!("admin:hunter2@router{m}"),
            format!("{m}admin:hunter2@router"),
            format!("admin:hunter2@router.lan{m}/x"),
            format!("admin:hunter2@router{m}x"),
        ] {
            refused(&s, Refused::Credentials);
        }
        for s in [
            format!("{m}/Users/alice/tax.pdf"),
            format!("{m}C:\\Users\\alice\\Documents\\tax.pdf"),
            format!("{m}javascript:alert(1)"),
            format!("{m}{m}data:text/html,x{m}"),
        ] {
            refused(&s, Refused::Blocked);
        }
        // A bidi override never opens (rule 5, rc306); the other marks do.
        if matches!(m, '\u{202D}' | '\u{202E}') {
            searched(&format!("{m}example.com{m}"));
        } else {
            assert_eq!(nav(&format!("{m}example.com{m}")), "https://example.com/");
        }
        // Inside a scheme's name it makes no scheme, as before: searched.
        searched(&format!("java{m}script:alert(1)"));
    }
}

#[test]
fn an_at_after_white_space_starts_a_handle_not_a_host() {
    for s in [
        "site:twitter.com @nasa",
        "Subject:Hello @team",
        "site:x.com with @elonmusk today",
        "filter:links @nytimes",
        "TODO:call mom @home",
        "fix:typo in docs @alice",
        "lang:en @bbc.co.uk",
        // Any white space, a no-break space too.
        "site:x.com\u{a0}@nasa",
    ] {
        searched(s);
    }
    // White space elsewhere in a password does not hide it.
    for s in [
        "admin:correct horse@router.lan",
        "admin:p @ss@router.lan",
        "admin:x y\u{a0}z@router",
    ] {
        refused(s, Refused::Credentials);
    }
    // What is left: an `@` right after the `:` or a word, `admin:@router`'s
    // and `from:alice@example.com`'s shapes, is refused.
    for s in [
        "time:10@home",
        "python:@property",
        "css:@media query",
        "npm:@babel/core",
        "from:@elonmusk",
        "Contact:john@example.com for details",
    ] {
        refused(s, Refused::Credentials);
    }
}

#[test]
fn a_user_that_starts_with_a_letter_of_any_script_takes_a_bare_host() {
    for s in [
        "élodie:secret@nas",
        "админ:пароль@router",
        "Ñandú:x@nas",
        "管理者:pw@nas",
        "Ωmega:pw@db",
    ] {
        refused(s, Refused::Credentials);
    }
    // A digit of any script is not a letter: a time and a place.
    for s in ["10:30@office", "١٠:٣٠@office", "１０:30@office"] {
        searched(s);
    }
}

#[test]
fn latex_cashtags_and_a_bare_dot_slash_are_not_paths() {
    for s in [
        "\\alpha \\beta",
        "\\n vs \\r\\n",
        "\\le \\ge",
        "\\usepackage \\begin{document}",
        "\\d \\w regex",
        "$BTC/USD",
        "$BTC/USD price",
        "$AAPL/$MSFT",
        "$ETH/BTC chart",
        "$SPY/$QQQ ratio",
        "./ vs ../",
        "../ meaning",
        "./",
        "../",
    ] {
        searched(s);
    }
    // Still paths: no space before the second `\` (so `\alpha\beta` too), a
    // folder's variable in any case, `%NAME%` and `${NAME}` for any name, and
    // a name after `./` or `../` and any more `/`.
    for s in [
        "\\Users\\alice\\My Documents\\x",
        "\\alpha\\beta",
        "$HOME/x",
        "$home\\Documents",
        "$Temp/x",
        "$TMP/x",
        "$TMPDIR/x",
        "$PWD/x",
        "$APPDATA\\x",
        "$USERPROFILE\\Documents",
        "$LOCALAPPDATA\\Temp",
        "$XDG_CONFIG_HOME/kai",
        "${BTC}/x",
        "%BTC%\\x",
        "./.env",
        "../../x",
        "./~x",
        "..//etc/passwd",
    ] {
        refused(s, Refused::Blocked);
    }
}

#[test]
fn a_one_label_hosts_path_keeps_no_password_shape() {
    // The trade-off of `a_password_never_opens_a_host_named_after_its_user`:
    // `devbox` may be the user of `devbox:8080/@me`.
    for s in ["devbox:8080/@me", "verdaccio:4873/@acme/ui"] {
        refused(s, Refused::Credentials);
    }
    match decide("https://devbox:8080/@me", &t()) {
        Ok(Decision::Navigate {
            url,
            guessed_scheme: false,
        }) => assert_eq!(url.href(), "https://devbox:8080/@me"),
        other => panic!("{other:?}"),
    }
    // Any `[` after the `@` is a host to refuse for.
    refused("admin:pw@[oops", Refused::Credentials);
    // `ftp`, `ws` and `wss` are scheme names too, never an intranet host.
    for s in ["ftp:2121", "ws:8080", "wss:8443", "FTP:2121", "Wss:8443"] {
        searched(s);
    }
}
