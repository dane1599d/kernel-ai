//! Text as it comes pasted (rc306): in quotes or brackets, with characters
//! that draw as nothing, with punctuation after it, or with a bidi override.
//! What is private in it is still never searched, and what a field shows
//! reversed never opens.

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

/// The quotes and brackets the inside of which is checked.
const PAIRS: [(char, char); 9] = [
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
    ('<', '>'),
    ('(', ')'),
    ('\u{201C}', '\u{201D}'),
    ('\u{2018}', '\u{2019}'),
    ('\u{AB}', '\u{BB}'),
    ('\u{300C}', '\u{300D}'),
];

/// Each way a pair is put around `x`: as is, with space and marks inside and
/// out, twice, and inside another pair.
fn wrapped(open: char, close: char, x: &str) -> [String; 4] {
    [
        format!("{open}{x}{close}"),
        format!(" {open} {x}\u{200B}{close}\t"),
        format!("{open}{open}{x}{close}{close}"),
        format!("({open}{x}{close})"),
    ]
}

#[test]
fn a_path_in_quotes_or_brackets_is_refused() {
    // Windows Explorer's "Copy as path".
    refused("\"C:\\Users\\alice\\Documents\\tax.pdf\"", Refused::Blocked);
    for (open, close) in PAIRS {
        for p in [
            "C:\\Users\\alice\\Documents\\tax.pdf",
            "C:\\Users\\alice\\My Documents\\tax 2025.pdf",
            "\\\\fileserver\\hr\\salaries.xlsx",
            "/Users/alice/Documents/tax.pdf",
            "/home/alice/My Documents/x.pdf",
            "~/notes/x.txt",
            "%USERPROFILE%\\Documents\\x",
            "$HOME/x",
            "./secrets/passwords.txt",
            // A scheme rule 3 blocks, `file:` among them.
            "file:///C:/Users/alice/tax.pdf",
            "javascript:alert(1)",
        ] {
            for s in wrapped(open, close, p) {
                refused(&s, Refused::Blocked);
            }
        }
    }
}

#[test]
fn a_password_in_quotes_or_brackets_is_refused() {
    for (open, close) in PAIRS {
        for c in [
            "admin:hunter2@router.lan",
            "admin:hunter2@router",
            "admin:hunter2@192.168.1.1",
            "admin:hunter2@router.lan:8080/setup",
            "élodie:secret@nas",
            // A URL with userinfo, which typed alone opens, is still not
            // searched: a token too.
            "https://admin:hunter2@router.lan",
            "https://user:ghp_token@github.com/org/repo.git",
            "https://ghp_token@github.com/org/repo.git",
            "http:\\\\admin:hunter2@router.lan",
            "ftp://admin:hunter2@nas.lan/x",
        ] {
            for s in wrapped(open, close, c) {
                refused(&s, Refused::Credentials);
            }
        }
    }
    // Near misses: what is inside is not private, so all of it is searched,
    // the quotes and all.
    for s in [
        "\"rust lang\"",
        "\"site:twitter.com @nasa\"",
        "'10:30'",
        "(1/2)",
        "\"foo\" and \"bar\"",
        "<user@example.com>",
        "\"error: user@example.com not found\"",
        "\u{201C}how to log in: admin@router\u{201D}",
        "\"./ vs ../\"",
        "\"$BTC/USD\"",
        "\"\\alpha \\beta\"",
        "\"\"",
        "()",
        "\"example.com\"",
        // An `@` in a URL's path is not userinfo.
        "\"https://mastodon.social/@Gargron\"",
        "\u{201C}https://medium.com/@user/post\u{201D}",
        "(https://www.npmjs.com/package/@scope/pkg)",
        // A host typed by its name first keeps an `@` in its path, inside too.
        "\u{201C}localhost:3000/@me\u{201D}",
    ] {
        searched(s);
    }
    // But an `@` then a host's shape in a quoted URL's path is a password in
    // any quotes, as in `"…"` (r448 item 3): these three were searched.
    for s in [
        "`https://example.com/@evil.com`",
        "`example.com:8080/x:y@z.test`",
        "\u{AB}example.com/x:y@z.test\u{BB}",
    ] {
        refused(s, Refused::Credentials);
    }
}

#[test]
fn a_mark_in_a_password_host_is_skipped_not_an_end() {
    for m in [
        '\u{200B}',
        '\u{AD}',
        '\u{2060}',
        '\u{FEFF}',
        '\u{202A}',
        '\u{34F}',
        '\u{FE0F}',
        '\u{E0020}',
        '\u{3164}',
    ] {
        for s in [
            format!("admin:hunter2@{m}router.lan"),
            format!("admin:hunter2@{m}{m}router"),
            format!("admin:hunter2@192.168{m}.1.1"),
            format!("admin:hunter2@1{m}92.168.1.1"),
            format!("admin:hunter2@router.l{m}an"),
            format!("admin:hunter2@{m}[::1]"),
            format!("admin:hunter2@router:80{m}80"),
            format!("admin:hunter2@localhost{m}:3000"),
            format!("admin:hunter2@router.lan.{m}/setup"),
            format!("admin:hunter2@192.168.1.1.{m}:80"),
            format!("10:30@{m}192.168.1.1"),
        ] {
            refused(&s, Refused::Credentials);
        }
        // Skipped, a mark is not a letter: what is left is decided as seen.
        for s in [format!("10:30@{m}office"), format!("me@{m}router.lan")] {
            searched(&s);
        }
    }
}

/// Unicode's Default_Ignorable_Code_Point, as the module docs list it.
const IGNORABLE: [(u32, u32); 17] = [
    (0xAD, 0xAD),
    (0x34F, 0x34F),
    (0x61C, 0x61C),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x206F),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFF8),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE0FFF),
];

#[test]
fn every_default_ignorable_character_is_trimmed_and_skipped() {
    let mut n = 0;
    for (lo, hi) in IGNORABLE {
        for m in (lo..=hi).filter_map(char::from_u32) {
            n += 1;
            for s in [
                format!("{m}admin:hunter2@router.lan"),
                format!("admin:hunter2@router{m}"),
                format!("admin:hunter2@{m}router.lan"),
                format!("admin:hunter2@192.168.1{m}.1"),
            ] {
                refused(&s, Refused::Credentials);
            }
            for s in [
                format!("{m}/Users/alice/tax.pdf"),
                format!("{m}C:\\Users\\alice\\tax.pdf"),
                format!("{m}\\\\srv\\hr\\x"),
                format!("{m}~/x"),
                format!("{m}%USERPROFILE%\\x"),
                format!("{m}javascript:alert(1)"),
            ] {
                refused(&s, Refused::Blocked);
            }
            // The overrides never open: `text_with_a_bidi_override_never_opens`.
            if !matches!(m, '\u{202D}' | '\u{202E}') {
                assert_eq!(nav(&format!("{m}example.com{m}")), "https://example.com/");
            }
        }
    }
    assert_eq!(n, 4174);
    // Near misses: each range's neighbours are not trimmed, so the path is
    // not at the front, and searched.
    for (lo, hi) in IGNORABLE {
        for c in [lo - 1, hi + 1].into_iter().filter_map(char::from_u32) {
            if !c.is_whitespace() {
                searched(&format!("{c}/Users/alice/x"));
            }
        }
    }
    // C1 controls and DEL go from the ends as C0 controls do.
    for c in ('\u{7F}'..='\u{9F}').filter(|c| !c.is_whitespace()) {
        refused(&format!("{c}/Users/alice/tax.pdf"), Refused::Blocked);
        refused(&format!("{c}C:\\Users\\alice"), Refused::Blocked);
        refused(&format!("{c}admin:hunter2@router"), Refused::Credentials);
        refused(&format!("admin:hunter2@router{c}"), Refused::Credentials);
    }
}

#[test]
fn a_backslash_is_a_slash_in_relative_and_home_paths() {
    for s in [
        ".\\Documents\\x",
        "..\\..\\Users\\x",
        "~\\Documents\\x",
        ".\\x",
        "..\\x",
        ".\\.env",
        "..\\\\x",
        "./\\x",
        ".\\/x",
        "~\\",
        "~alice\\notes",
        "~alice.b\\x",
        "\u{202A}.\\Documents\\tax.pdf",
        "\".\\Documents\\tax.pdf\"",
    ] {
        refused(s, Refused::Blocked);
    }
    // Near misses: no folder's name follows, or `~` is not a user's.
    for s in [
        ".\\ vs ..\\",
        "..\\ meaning",
        ".\\",
        "..\\",
        "~5\\10",
        "~\u{e9}\\x",
        "\\frac{1}{2}",
    ] {
        searched(s);
    }
}

#[test]
fn punctuation_after_a_password_host_ends_it() {
    for p in [',', ';', '(', ')', '\'', '"', '<', '>', '!'] {
        for s in [
            format!("admin:hunter2@router.lan{p}"),
            format!("admin:hunter2@router{p}"),
            format!("admin:hunter2@192.168.1.1{p} thanks"),
            format!("admin:hunter2@router.lan:8080{p}"),
            format!("admin:hunter2@router.lan{p}x"),
            format!("Contact:john@example.com{p} for details"),
        ] {
            refused(&s, Refused::Credentials);
        }
        // Near misses: a handle, a time and a place, no password.
        for s in [
            format!("site:twitter.com @nasa{p}"),
            format!("10:30@office{p}"),
            format!("me@router.lan{p}"),
        ] {
            searched(&s);
        }
    }
}

#[test]
fn text_with_a_bidi_override_never_opens() {
    for o in ['\u{202D}', '\u{202E}'] {
        for s in [
            format!("{o}example.com"),
            format!("example.com{o}"),
            format!("{o}example.com\u{202C}"),
            format!("{o}devbox:8080"),
            format!("{o}[::1]"),
            format!("{o}localhost:3000/x"),
            // Its scheme typed or not.
            format!("{o}https://example.com"),
            format!("https://example.com/{o}gpj.exe"),
            format!("http://localhost:8080/{o}x"),
        ] {
            searched(&s);
        }
        // What is refused stays refused: a password is never searched.
        for s in [
            format!("{o}admin:hunter2@router.lan"),
            format!("admin:hunter2@router.lan{o}"),
            format!("{o}https://admin:hunter2@router.lan"),
            format!("https://admin:hunter2@router.lan/{o}"),
            // Its host does not open, so the `@` is not in an opened path.
            format!("example.com:8080/x:y@z.test{o}"),
            // Inside quotes or after an opener too, where the override is
            // all that refuses a bare `@z` (r448 item 4).
            format!("`example.com:8080/x:y@z.test{o}`"),
            format!("`example.com:8080/x:y@z{o}`"),
            format!("\"example.com:8080/x:y@z{o}\""),
            format!("[example.com:8080/x:y@z{o}]"),
            format!("\u{201E}localhost:3000/me:pw@nas{o}"),
        ] {
            refused(&s, Refused::Credentials);
        }
        for s in [
            format!("{o}/Users/alice/x"),
            format!("{o}javascript:alert(1)"),
            format!("C:\\Users\\{o}alice"),
            format!("\"{o}C:\\Users\\alice\""),
        ] {
            refused(&s, Refused::Blocked);
        }
        refused(&format!("{o}ftp://example.com/"), Refused::Unsupported);
    }
    // The embeddings, isolates and marks reverse nothing typed: still opened.
    for m in [
        '\u{202A}', '\u{202B}', '\u{202C}', '\u{200E}', '\u{200F}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}',
    ] {
        assert_eq!(nav(&format!("{m}example.com{m}")), "https://example.com/");
    }
    match decide("https://example.com/\u{202C}", &t()) {
        Ok(Decision::Navigate {
            guessed_scheme: false,
            ..
        }) => {}
        other => panic!("{other:?}"),
    }
}
