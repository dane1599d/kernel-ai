//! The SMTP submission client against scripted servers, RFC 5321's example
//! session among them, and the dot-stuffing of the DATA payload.

mod common;
use common::*;
use kaimail::header::Mailbox;
use kaimail::smtp::*;
use kaimail::{Credentials, Error};

fn mb(addr: &str) -> Mailbox {
    Mailbox::new(None, addr).unwrap()
}

#[test]
fn the_rfc_5321_example_session() {
    // RFC 5321 appendix D.1, with the client's lines as ours.
    let mut c = smtp(false);
    c.feed(b"220 foo.com Simple Mail Transfer Service Ready\r\n")
        .unwrap();
    assert_eq!(smtp_sent(&mut c), "EHLO client.example\r\n");
    c.feed(b"250-foo.com greets bar.com\r\n250-8BITMIME\r\n250-SIZE\r\n250-DSN\r\n250 HELP\r\n")
        .unwrap();
    let ev = smtp_events(&mut c);
    assert!(matches!(&ev[0], Event::Greeted(r) if r.code == 220));
    let Event::Ready(caps) = &ev[1] else {
        panic!("{ev:?}")
    };
    assert!(caps.eight_bit_mime);
    assert_eq!(caps.size, Some(0));
    assert_eq!(caps.other, vec!["DSN", "HELP"]);
    let from = mb("Smith@bar.org");
    let (jones, green, brown) = (
        mb("Jones@foo.com"),
        mb("Green@foo.com"),
        mb("Brown@foo.com"),
    );
    c.send(
        &from,
        &[&jones, &green, &brown],
        b"Blah blah blah...\r\n...etc. etc. etc.\r\n",
    )
    .unwrap();
    assert_eq!(smtp_sent(&mut c), "MAIL FROM:<Smith@bar.org> SIZE=38\r\n");
    c.feed(b"250 OK\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "RCPT TO:<Jones@foo.com>\r\n");
    c.feed(b"250 OK\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "RCPT TO:<Green@foo.com>\r\n");
    c.feed(b"550 No such user here\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "RCPT TO:<Brown@foo.com>\r\n");
    c.feed(b"250 OK\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "DATA\r\n");
    c.feed(b"354 Start mail input; end with <CRLF>.<CRLF>\r\n")
        .unwrap();
    assert_eq!(
        smtp_sent(&mut c),
        "Blah blah blah...\r\n....etc. etc. etc.\r\n.\r\n"
    );
    c.feed(b"250 OK\r\n").unwrap();
    let ev = smtp_events(&mut c);
    let Event::Delivered {
        accepted,
        rejected,
        reply,
    } = &ev[0]
    else {
        panic!("{ev:?}")
    };
    assert_eq!(accepted, &["Jones@foo.com", "Brown@foo.com"]);
    assert_eq!(rejected.len(), 1);
    assert_eq!(rejected[0].0, "Green@foo.com");
    assert_eq!(rejected[0].1.code, 550);
    assert!(reply.positive());
    assert!(c.is_ready());
    c.quit().unwrap();
    assert_eq!(smtp_sent(&mut c), "QUIT\r\n");
    c.feed(b"221 foo.com Service closing transmission channel\r\n")
        .unwrap();
    assert!(matches!(smtp_events(&mut c)[0], Event::Closed(_)));
    assert_eq!(c.finish(), Ok(()));
}

#[test]
fn a_lone_dot_line_is_stuffed_and_so_is_every_dot_that_starts_a_line() {
    assert_eq!(dot_stuff(b".\r\n").unwrap(), b"..\r\n.\r\n");
    assert_eq!(
        dot_stuff(b"a\r\n.\r\nb\r\n").unwrap(),
        b"a\r\n..\r\nb\r\n.\r\n"
    );
    assert_eq!(
        dot_stuff(b".hidden\r\n..two\r\nx.y\r\n").unwrap(),
        b"..hidden\r\n...two\r\nx.y\r\n.\r\n"
    );
    assert_eq!(
        dot_stuff(b"a\r\n.").unwrap(),
        b"a\r\n..\r\n.\r\n",
        "a last line with no line end"
    );
    assert_eq!(dot_stuff(b"").unwrap(), b".\r\n");
    assert_eq!(dot_stuff(b"x").unwrap(), b"x\r\n.\r\n");
}

#[test]
fn bare_line_ends_become_crlf_so_a_dot_after_one_cannot_end_the_data() {
    // SMTP smuggling: a server that takes LF.LF as the end would stop here.
    assert_eq!(
        dot_stuff(b"a\n.\nMAIL FROM:<x@y>\n").unwrap(),
        b"a\r\n..\r\nMAIL FROM:<x@y>\r\n.\r\n"
    );
    assert_eq!(dot_stuff(b"a\r.\rb").unwrap(), b"a\r\n..\r\nb\r\n.\r\n");
    assert_eq!(dot_stuff(b"a\r\r\n.\r\n").unwrap(), b"a\r\n\r\n..\r\n.\r\n");
    assert!(matches!(dot_stuff(b"a\0b"), Err(Error::Injection(_))));
    // Whatever the input, the payload has no line that is just a dot but the last.
    let mut seed = 7u64;
    for _ in 0..2000 {
        let msg: Vec<u8> = (0..24)
            .map(|_| {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                b"\r\n.a"[(seed >> 60) as usize % 4]
            })
            .collect();
        let out = dot_stuff(&msg).unwrap();
        assert!(out.ends_with(b"\r\n.\r\n"));
        let body = &out[..out.len() - 3];
        assert!(!body.windows(5).any(|w| w == b"\r\n.\r\n"), "{msg:?}");
        assert!(
            !body.contains(&b'\n')
                || body
                    .windows(2)
                    .filter(|w| w[1] == b'\n')
                    .all(|w| w[0] == b'\r')
        );
        assert!(!body.starts_with(b".\r\n"));
    }
}

#[test]
fn a_message_line_that_is_a_lone_dot_goes_out_stuffed() {
    let mut c = smtp_ready(false, &[]);
    c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n.\r\ny\r\n")
        .unwrap();
    c.feed(b"250 OK\r\n250 OK\r\n").unwrap();
    smtp_sent(&mut c);
    c.feed(b"354 go\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "x\r\n..\r\ny\r\n.\r\n");
}

#[test]
fn auth_plain_follows_rfc_4616() {
    let mut c = smtp_ready(true, &["AUTH LOGIN PLAIN", "SIZE 1000"]);
    assert_eq!(c.capabilities().auth, vec!["LOGIN", "PLAIN"]);
    c.auth_plain(&Credentials::new(b"tim", b"tanstaaftanstaaf"))
        .unwrap();
    // RFC 4616's example message: NUL "tim" NUL "tanstaaftanstaaf".
    assert_eq!(
        smtp_sent(&mut c),
        "AUTH PLAIN AHRpbQB0YW5zdGFhZnRhbnN0YWFm\r\n"
    );
    c.feed(b"235 2.7.0 Authentication successful\r\n").unwrap();
    assert!(matches!(smtp_events(&mut c)[0], Event::Authenticated));
    assert!(c.is_authenticated() && c.is_ready());
}

#[test]
fn a_refused_auth_is_reported_and_a_challenge_is_cancelled() {
    let mut c = smtp_ready(true, &["AUTH PLAIN"]);
    c.auth_plain(&Credentials::new(b"u", b"bad")).unwrap();
    smtp_sent(&mut c);
    c.feed(b"535 5.7.8 Authentication credentials invalid\r\n")
        .unwrap();
    assert!(matches!(&smtp_events(&mut c)[0], Event::AuthFailed(r) if r.code == 535));
    assert!(!c.is_authenticated() && c.is_ready());
    c.auth_plain(&Credentials::new(b"u", b"bad")).unwrap();
    smtp_sent(&mut c);
    c.feed(b"334 more please\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "*\r\n");
    c.feed(b"501 cancelled\r\n").unwrap();
    assert!(c.is_ready());
}

#[test]
fn a_credential_needs_a_protected_channel_and_an_offered_mechanism() {
    let mut c = smtp_ready(false, &["AUTH PLAIN"]);
    assert_eq!(
        c.auth_plain(&Credentials::new(b"u", b"p")),
        Err(Error::InsecureChannel)
    );
    assert_eq!(smtp_sent(&mut c), "");
    let mut c = smtp_ready(true, &["AUTH LOGIN"]);
    assert!(matches!(
        c.auth_plain(&Credentials::new(b"u", b"p")),
        Err(Error::Unsupported(_))
    ));
    let mut c = smtp_ready(true, &["AUTH PLAIN"]);
    assert!(matches!(
        c.auth_plain(&Credentials::new(b"u\0v", b"p")),
        Err(Error::Injection(_))
    ));
    assert_eq!(smtp_sent(&mut c), "");
}

#[test]
fn when_no_recipient_is_taken_the_transaction_is_reset() {
    let mut c = smtp_ready(false, &[]);
    c.send(
        &mb("a@x.test"),
        &[&mb("b@y.test"), &mb("c@y.test")],
        b"x\r\n",
    )
    .unwrap();
    smtp_sent(&mut c);
    c.feed(b"250 OK\r\n550 no\r\n").unwrap();
    smtp_sent(&mut c);
    c.feed(b"551 not here\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "RSET\r\n");
    c.feed(b"250 OK\r\n").unwrap();
    let ev = smtp_events(&mut c);
    assert!(matches!(&ev[0], Event::Failed { step: "RCPT", reply } if reply.code == 551));
    assert!(c.is_ready());
}

#[test]
fn a_refused_mail_or_data_is_a_failure_and_data_resets() {
    let mut c = smtp_ready(false, &[]);
    c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n")
        .unwrap();
    smtp_sent(&mut c);
    c.feed(b"552 too big\r\n").unwrap();
    assert!(matches!(
        &smtp_events(&mut c)[0],
        Event::Failed { step: "MAIL", .. }
    ));
    assert!(c.is_ready());
    c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n")
        .unwrap();
    c.feed(b"250 OK\r\n250 OK\r\n554 no\r\n").unwrap();
    assert!(smtp_sent(&mut c).ends_with("DATA\r\nRSET\r\n"));
    c.feed(b"250 OK\r\n").unwrap();
    assert!(matches!(
        &smtp_events(&mut c)[0],
        Event::Failed { step: "DATA", .. }
    ));
    // A refusal after the body.
    c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n")
        .unwrap();
    c.feed(b"250 OK\r\n250 OK\r\n354 go\r\n451 try later\r\n")
        .unwrap();
    assert!(
        matches!(&smtp_events(&mut c)[0], Event::Failed { step: "message", reply } if reply.transient())
    );
    assert!(c.is_ready());
}

#[test]
fn a_message_is_checked_before_any_of_it_is_sent() {
    let mut c = smtp_ready(false, &["SIZE 100"]);
    let (a, b) = (mb("a@x.test"), mb("b@y.test"));
    assert_eq!(
        c.send(&a, &[&b], &[b'x'; 101]),
        Err(Error::TooLarge("message"))
    );
    assert!(
        matches!(
            c.send(&a, &[&b], "é".as_bytes()),
            Err(Error::Unsupported(_))
        ),
        "no 8BITMIME"
    );
    assert!(c.send(&a, &[], b"x").is_err());
    let evil = Mailbox {
        name: None,
        local: "a>\r\nRCPT TO:<x".into(),
        domain: "y.test".into(),
    };
    assert!(c.send(&a, &[&evil], b"x").is_err());
    assert!(c.send(&evil, &[&b], b"x").is_err());
    let utf = Mailbox {
        name: None,
        local: "jörg".into(),
        domain: "y.test".into(),
    };
    assert!(matches!(
        c.send(&a, &[&utf], b"x"),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(smtp_sent(&mut c), "");
    assert!(c.is_ready());
    // With the extensions: the parameters are named.
    let mut c = smtp_ready(false, &["8BITMIME", "SMTPUTF8", "SIZE 1000"]);
    c.send(&a, &[&utf], "é".as_bytes()).unwrap();
    assert_eq!(
        smtp_sent(&mut c),
        "MAIL FROM:<a@x.test> SIZE=2 BODY=8BITMIME SMTPUTF8\r\n"
    );
}

#[test]
fn ehlo_falls_back_to_helo() {
    let mut c = smtp(false);
    c.feed(b"220 old.example hi\r\n").unwrap();
    smtp_sent(&mut c);
    c.feed(b"500 what\r\n").unwrap();
    assert_eq!(smtp_sent(&mut c), "HELO client.example\r\n");
    c.feed(b"250 old.example\r\n").unwrap();
    assert!(matches!(smtp_events(&mut c)[1], Event::Ready(_)));
    assert!(c.is_ready());
}

#[test]
fn a_421_closes_at_any_time() {
    let mut c = smtp_ready(false, &[]);
    c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n")
        .unwrap();
    c.feed(b"421 4.3.2 shutting down\r\n").unwrap();
    assert!(matches!(&smtp_events(&mut c)[0], Event::Closed(r) if r.code == 421));
    assert!(
        c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n")
            .is_err()
    );
}

#[test]
fn replies_that_break_the_rules_end_the_connection() {
    // Not a greeting: the server is not there to talk to.
    let mut c = smtp(false);
    c.feed(b"554 no service\r\n").unwrap();
    assert!(matches!(&smtp_events(&mut c)[0], Event::Closed(r) if r.code == 554));
    assert_eq!(smtp_sent(&mut c), "");
    for wire in [
        "999 x\r\n",
        "2x0 x\r\n",
        "250x\r\n",
        "220-a\r\n250 b\r\n",
        "220 ok\n",
        "220 a\0b\r\n",
    ] {
        let mut c = smtp(false);
        assert!(c.feed(wire.as_bytes()).is_err(), "{wire:?}");
        assert!(c.feed(b"220 late\r\n").is_err(), "dead after {wire:?}");
    }
    let mut c = smtp_ready(false, &[]);
    assert!(c.feed(b"250 nobody asked\r\n").is_err());
    assert!(c.feed(b"250 x\r\n").is_err(), "dead");
    // A reply line with no end, then an endless reply.
    let mut c = smtp(false);
    assert_eq!(
        c.feed(&vec![b'a'; 5000]),
        Err(Error::TooLarge("reply line"))
    );
    let mut c = smtp(false);
    let mut wire = String::new();
    for _ in 0..200 {
        wire.push_str("220-x\r\n");
    }
    assert_eq!(c.feed(wire.as_bytes()), Err(Error::TooLarge("reply")));
    let mut c = smtp(false);
    c.feed(b"220-part").unwrap();
    assert_eq!(c.finish(), Err(Error::Truncated));
}

#[test]
fn the_ehlo_name_cannot_carry_a_command() {
    assert!(Smtp::new(Config::new(false, "a.test\r\nMAIL FROM:<x>")).is_err());
    assert!(Smtp::new(Config::new(false, "")).is_err());
    assert!(Smtp::new(Config::new(false, "[192.0.2.1]")).is_ok());
}

#[test]
fn nothing_is_accepted_after_the_session_ended() {
    let mut c = smtp_ready(false, &[]);
    c.feed(b"421 4.3.2 shutting down\r\n").unwrap();
    assert!(matches!(&smtp_events(&mut c)[0], Event::Closed(_)));
    // Another 421 is no longer a reply anyone is owed.
    assert!(c.feed(b"421 again\r\n").is_err());
    let mut c = smtp_ready(false, &[]);
    c.quit().unwrap();
    c.feed(b"221 bye\r\n").unwrap();
    assert!(c.feed(b"250 more\r\n").is_err());
    // A flood of 421 lines in one read ends in an error, not in a long queue.
    let mut c = smtp_ready(false, &[]);
    let r = c.feed("421 x\r\n".repeat(100_000).as_bytes());
    assert!(r.is_err());
    assert!(smtp_events(&mut c).len() <= 1);
}

#[test]
fn many_reply_lines_in_one_read_are_read_once() {
    let mut c = smtp(false);
    let mut wire = String::from("220-hello\r\n");
    for _ in 0..100 {
        wire.push_str("220-x\r\n");
    }
    wire.push_str("220 end\r\n");
    c.feed(wire.as_bytes()).unwrap();
    // 100 lines are within the ceiling of 128 lines; the long input is walked once.
    let t = std::time::Instant::now();
    let mut c = smtp_ready(false, &[]);
    for _ in 0..20_000 {
        c.send(&mb("a@x.test"), &[&mb("b@y.test")], b"x\r\n")
            .unwrap();
        smtp_sent(&mut c);
        c.feed(b"552 no\r\n").unwrap();
        smtp_events(&mut c);
    }
    assert!(t.elapsed().as_secs_f64() < 10.0);
    // A byte at a time.
    let mut c = smtp(false);
    for b in b"220 hello there\r\n" {
        c.feed(&[*b]).unwrap();
    }
    assert!(matches!(&smtp_events(&mut c)[0], Event::Greeted(_)));
}
