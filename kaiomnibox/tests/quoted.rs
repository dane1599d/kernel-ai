//! Pasted text the exact-pair rule missed (r448): a pair with punctuation
//! after it, a quote never closed, `„…“`, `[…]` and `{…}`. A path or a
//! password after an opener is never searched, nor a password whose host
//! ends at a mark a host cannot hold; natural text in quotes and brackets
//! still is.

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

/// The openers the module's rule 2 lists, each with what closes it.
const OPENERS: [(char, char); 23] = [
    ('"', '"'),
    ('\'', '\''),
    ('`', '`'),
    ('<', '>'),
    ('(', ')'),
    ('\u{201C}', '\u{201D}'),
    ('\u{2018}', '\u{2019}'),
    ('\u{AB}', '\u{BB}'),
    ('\u{300C}', '\u{300D}'),
    ('[', ']'),
    ('{', '}'),
    ('\u{201E}', '\u{201C}'),
    ('\u{201A}', '\u{2018}'),
    ('\u{BB}', '\u{AB}'),
    ('\u{201D}', '\u{201D}'),
    ('\u{2019}', '\u{2019}'),
    ('\u{300E}', '\u{300F}'),
    ('\u{3010}', '\u{3011}'),
    ('\u{300A}', '\u{300B}'),
    ('\u{2039}', '\u{203A}'),
    ('\u{FF02}', '\u{FF02}'),
    ('\u{FF08}', '\u{FF09}'),
    ('\u{FF3B}', '\u{FF3D}'),
];

/// `x` after an opener in each way the exact-pair rule misses: a pair with
/// punctuation after it (a CSV cell too), a quote never closed, space inside,
/// twice, and inside a pair; the pair itself is new for `[`, `{`, `„` and
/// the rest.
fn forms(open: char, close: char, x: &str) -> [String; 8] {
    [
        format!("{open}{x}{close}"),
        format!("{open}{x}{close}."),
        format!("{open}{x}{close},"),
        format!("{open}{x}"),
        format!("{open} {x},"),
        format!("{open}\u{200B}{x}{close}\u{2026}"),
        format!("{open}{open}{x}{close}{close};"),
        format!("({open}{x}{close})!"),
    ]
}

#[test]
fn a_path_after_an_opener_is_refused() {
    // The review's own: Windows Explorer's "Copy as path", then a stop, and
    // a CSV cell.
    refused("\"C:\\Users\\alice\\tax.pdf\".", Refused::Blocked);
    refused("\"C:\\x\",", Refused::Blocked);
    for (open, close) in OPENERS {
        for p in [
            "C:\\Users\\alice\\Documents\\tax.pdf",
            "C:\\Users\\alice\\My Documents\\tax 2025.pdf",
            "\\\\fileserver\\hr\\salaries.xlsx",
            "/Users/alice/Documents/tax.pdf",
            "/home/alice/My Documents/x.pdf",
            "~/notes/x.txt",
            ".\\Documents\\x",
            "%USERPROFILE%\\Documents\\x",
            "$HOME/x",
            // A scheme rule 3 blocks, `file:` among them.
            "file:///C:/Users/alice/tax.pdf",
        ] {
            for s in forms(open, close, p) {
                refused(&s, Refused::Blocked);
            }
        }
    }
}

#[test]
fn a_password_after_an_opener_is_refused() {
    for (open, close) in OPENERS {
        for c in [
            "admin:hunter2@router.lan",
            "admin:hunter2@router",
            "admin:hunter2@192.168.1.1",
            "admin:hunter2@router.lan:8080/setup",
            "pi:raspberry@raspberrypi",
            "\u{E9}lodie:secret@nas",
            // A URL with userinfo: a token too.
            "https://admin:hunter2@router.lan",
            "https://ghp_token@github.com/org/repo.git",
            "postgres://user:pw@db.internal:5432/app",
        ] {
            for s in forms(open, close, c) {
                refused(&s, Refused::Credentials);
            }
        }
    }
}

#[test]
fn natural_text_in_quotes_and_brackets_is_still_searched() {
    for s in [
        "what is \"C\" in music",
        "the [1] footnote",
        "\"C\" vs \"C++\"",
        "[citation needed]",
        "[TODO] fix the build",
        "{x | x > 0}",
        "{{template}}",
        "\u{201E}tsch\u{FC}ss\u{201C}",
        "'90s music",
        "\"10:30\" meeting",
        "(see: page 4)",
        "\"Re: lunch\"",
        "\"the end\".",
        "\"admin\" password reset",
        "\"user@example.com\",",
        "[1/2]",
        "\"N/A\"",
        "\"$5/month\"",
        "(10:30@office)",
        "[site:twitter.com @nasa]",
        "\"error: user@example.com not found\".",
        "\u{300E}\u{30EB}\u{30FC}\u{30BF}\u{30FC}\u{300F}",
    ] {
        searched(s);
    }
    // Each opener, with words, a time and a place, a handle, a fraction,
    // inside.
    for (open, close) in OPENERS {
        for x in [
            "hello world",
            "C",
            "10:30@office",
            "site:twitter.com @nasa",
            "1/2",
            "./ vs ../",
            "\\alpha \\beta",
            "$BTC/USD",
        ] {
            for s in forms(open, close, x) {
                // `[C]` is rule 4's IPv6 literal, and not one, as before.
                if s != "[C]" {
                    searched(&s);
                }
            }
        }
    }
    assert!(matches!(decide("[C]", &t()), Err(Refused::Invalid(_))));
    // A `[` that starts an IPv6 literal opens no quote: still opened.
    assert_eq!(nav("[::1]/@evil.com"), "https://[::1]/@evil.com");
    assert_eq!(
        nav("[::1]:8080/x:y@z.test"),
        "https://[::1]:8080/x:y@z.test"
    );
}

#[test]
fn a_password_host_ends_at_the_first_character_a_host_cannot_hold() {
    let marks = [
        '\u{200B}', '\u{AD}', '\u{2060}', '\u{FEFF}', '\u{202A}', '\u{FE0F}',
    ];
    let closers = [
        '\u{201D}', ']', '}', '\u{2026}', '\u{3002}', '`', '\u{BB}', '\u{2019}', '\u{300D}', '*',
        '%', '+', '=', '&', '|', '~', '\u{FF0C}', '\u{3001}', '\u{FF09}', '\u{FF20}', '[', '{',
    ];
    for c in closers {
        for m in [None].into_iter().chain(marks.map(Some)) {
            let m = m.map_or(String::new(), String::from);
            for s in [
                format!("admin:hunter2@router.lan{m}{c}"),
                format!("admin:hunter2@router{m}{c}"),
                format!("admin:hunter2@192.168.1.1{m}{c}"),
                format!("admin:hunter2@router.lan:8080{m}{c}"),
                format!("admin:hunter2@localhost{m}{c} thanks"),
                format!("Contact:john@example.com{m}{c} for details"),
            ] {
                refused(&s, Refused::Credentials);
            }
            // Near misses: a time and a place, no password, a handle.
            for s in [
                format!("10:30@office{m}{c}"),
                format!("me@router.lan{m}{c}"),
                format!("site:twitter.com @nasa{m}{c}"),
            ] {
                searched(&s);
            }
        }
    }
    // What a host holds does not end it: `.`, `-`, `_`, a port's `:`.
    for s in [
        "admin:hunter2@my_nas.lan",
        "admin:hunter2@my-nas.lan:8080",
        "admin:hunter2@router.lan.",
    ] {
        refused(s, Refused::Credentials);
    }
    assert_eq!(
        nav("example.com:8080/x:y@z.test"),
        "https://example.com:8080/x:y@z.test"
    );
}

#[test]
fn a_quoted_url_with_a_host_after_an_at_in_its_path_is_refused_in_any_quotes() {
    for (open, close) in OPENERS {
        for u in [
            "https://example.com/@evil.com",
            "https://mastodon.social/@user@fosstodon.org",
            "example.com/x:y@z.test",
            "example.com:8080/x:y@z.test",
            "http://example.com/admin:hunter2@router.lan",
        ] {
            refused(&format!("{open}{u}{close}"), Refused::Credentials);
        }
        // An `@` then a bare name is no host's shape: searched in any quotes.
        for u in [
            "https://mastodon.social/@Gargron",
            "https://medium.com/@user/post",
            "https://www.npmjs.com/package/@scope/pkg",
            "localhost:3000/@me",
        ] {
            searched(&format!("{open}{u}{close}"));
        }
    }
    // Unquoted, each opens.
    assert_eq!(
        nav("example.com/x:y@z.test"),
        "https://example.com/x:y@z.test"
    );
    for u in [
        "https://example.com/@evil.com",
        "https://mastodon.social/@Gargron",
    ] {
        assert!(
            matches!(
                decide(u, &t()),
                Ok(Decision::Navigate {
                    guessed_scheme: false,
                    ..
                })
            ),
            "{u}"
        );
    }
}
