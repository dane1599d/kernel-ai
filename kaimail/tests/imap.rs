//! The IMAP client against scripted servers: the transcripts of RFC 9051's
//! examples, split into every possible two pieces and into single bytes.

mod common;
use common::*;
use kaimail::imap::*;
use kaimail::{Credentials, Error};

fn base64_user_pass() -> &'static str {
    // base64 of "\0u\0p"
    "AHUAcA=="
}

#[test]
fn the_greeting_gives_the_state_and_the_capabilities() {
    let mut c = imap(true);
    assert_eq!(c.state(), State::Greeting);
    let r = serve(
        &mut c,
        "* OK [CAPABILITY IMAP4rev2 STARTTLS AUTH=PLAIN] IMAP4rev2 server ready\r\n",
    );
    assert_eq!(c.state(), State::NotAuthenticated);
    assert!(c.has_capability("imap4rev2") && c.has_capability("AUTH=PLAIN"));
    assert!(matches!(
        &r[0],
        Response::Untagged(Untagged::Status { status: Status::Ok, code: Some(code), text })
            if code.name == "CAPABILITY" && text == "IMAP4rev2 server ready"
    ));
    let mut p = imap(true);
    serve(&mut p, "* PREAUTH IMAP4rev2 logged in as Smith\r\n");
    assert_eq!(p.state(), State::Authenticated);
    let mut b = imap(true);
    serve(&mut b, "* BYE server is shutting down\r\n");
    assert_eq!(b.state(), State::Closed);
    assert!(b.login(&Credentials::new(b"u", b"p")).is_err());
    assert_eq!(b.finish(), Ok(()));
}

#[test]
fn login_is_quoted_and_moves_to_authenticated() {
    let mut c = imap(true);
    serve(&mut c, "* OK ready\r\n");
    let tag = c
        .login(&Credentials::new(b"SMITH", br#"SE"SA\ME"#))
        .unwrap();
    assert_eq!(
        sent(&mut c),
        format!("{tag} LOGIN \"SMITH\" \"SE\\\"SA\\\\ME\"\r\n")
    );
    // Another command waits for this one.
    assert_eq!(c.noop(), Err(Error::State("a command is already pending")));
    let r = serve(
        &mut c,
        &format!("{tag} OK [CAPABILITY IMAP4rev2 IDLE] LOGIN completed\r\n"),
    );
    assert_eq!(c.state(), State::Authenticated);
    assert!(c.has_capability("IDLE") && !c.has_capability("STARTTLS"));
    assert!(matches!(
        &r[0],
        Response::Tagged {
            status: Status::Ok,
            ..
        }
    ));
}

#[test]
fn a_failed_login_leaves_the_state() {
    let mut c = imap(true);
    serve(&mut c, "* OK ready\r\n");
    let tag = c.login(&Credentials::new(b"a", b"b")).unwrap();
    serve(
        &mut c,
        &format!("{tag} NO [AUTHENTICATIONFAILED] bad credentials\r\n"),
    );
    assert_eq!(c.state(), State::NotAuthenticated);
    assert!(c.login(&Credentials::new(b"a", b"b")).is_ok());
}

#[test]
fn a_credential_goes_only_over_a_protected_channel_and_never_when_login_is_disabled() {
    let mut c = imap(false);
    serve(&mut c, "* OK ready\r\n");
    assert_eq!(
        c.login(&Credentials::new(b"u", b"p")),
        Err(Error::InsecureChannel)
    );
    assert_eq!(
        c.authenticate_plain(&Credentials::new(b"u", b"p")),
        Err(Error::InsecureChannel)
    );
    assert_eq!(sent(&mut c), "");
    let mut d = imap(true);
    serve(
        &mut d,
        "* OK [CAPABILITY IMAP4rev2 LOGINDISABLED] ready\r\n",
    );
    assert_eq!(
        d.login(&Credentials::new(b"u", b"p")),
        Err(Error::InsecureChannel)
    );
    assert_eq!(sent(&mut d), "");
}

#[test]
fn authenticate_plain_rides_on_the_command_with_sasl_ir() {
    let mut c = imap(true);
    serve(
        &mut c,
        "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN SASL-IR] ready\r\n",
    );
    let tag = c.authenticate_plain(&Credentials::new(b"u", b"p")).unwrap();
    assert_eq!(
        sent(&mut c),
        format!("{tag} AUTHENTICATE PLAIN {}\r\n", base64_user_pass())
    );
    serve(&mut c, &format!("{tag} OK authenticated\r\n"));
    assert_eq!(c.state(), State::Authenticated);
}

#[test]
fn authenticate_plain_answers_the_continuation_without_sasl_ir() {
    let mut c = imap(true);
    serve(&mut c, "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN] ready\r\n");
    let tag = c.authenticate_plain(&Credentials::new(b"u", b"p")).unwrap();
    assert_eq!(sent(&mut c), format!("{tag} AUTHENTICATE PLAIN\r\n"));
    serve(&mut c, "+ \r\n");
    assert_eq!(sent(&mut c), format!("{}\r\n", base64_user_pass()));
    // A second `+` means it was refused: cancel with `*`.
    serve(&mut c, "+ again\r\n");
    assert_eq!(sent(&mut c), "*\r\n");
    serve(&mut c, &format!("{tag} BAD cancelled\r\n"));
    assert_eq!(c.state(), State::NotAuthenticated);
    // NUL in a credential would split the PLAIN message.
    assert!(matches!(
        c.authenticate_plain(&Credentials::new(b"u\0x", b"p")),
        Err(Error::Injection(_))
    ));
}

#[test]
fn list_reads_attributes_delimiters_and_literal_names() {
    let mut c = logged_in();
    let tag = c.list("", "*").unwrap();
    assert_eq!(sent(&mut c), format!("{tag} LIST \"\" \"*\"\r\n"));
    let r = serve(
        &mut c,
        &format!(
            "* LIST (\\HasNoChildren) \"/\" INBOX\r\n\
             * LIST (\\Noselect \\HasChildren) \"/\" \"Archive\"\r\n\
             * LIST () NIL {{7}}\r\nA B\"c\\d\r\n\
             * LIST (\\Noselect) \"/\" ~/Mail/foo\r\n\
             {tag} OK LIST completed\r\n"
        ),
    );
    let names: Vec<_> = r
        .iter()
        .filter_map(|r| match r {
            Response::Untagged(Untagged::List(l)) => {
                Some((l.name.clone(), l.delimiter, l.attributes.clone()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        names[0],
        ("INBOX".into(), Some('/'), vec!["\\HasNoChildren".into()])
    );
    assert_eq!(names[1].0, "Archive");
    assert_eq!(names[1].2, vec!["\\Noselect", "\\HasChildren"]);
    assert_eq!(names[2], ("A B\"c\\d".into(), None, vec![]));
    assert_eq!(names[3].0, "~/Mail/foo");
}

#[test]
fn select_follows_the_rfc_9051_example() {
    let mut c = logged_in();
    let tag = c.select("INBOX", false).unwrap();
    assert_eq!(sent(&mut c), format!("{tag} SELECT \"INBOX\"\r\n"));
    let r = serve(
        &mut c,
        &format!(
            "* 172 EXISTS\r\n\
             * OK [UIDVALIDITY 3857529045] UIDs valid\r\n\
             * OK [UIDNEXT 4392] Predicted next UID\r\n\
             * FLAGS (\\Answered \\Flagged \\Deleted \\Seen \\Draft)\r\n\
             * OK [PERMANENTFLAGS (\\Deleted \\Seen \\*)] Limited\r\n\
             * LIST () \"/\" INBOX\r\n\
             {tag} OK [READ-WRITE] SELECT completed\r\n"
        ),
    );
    assert_eq!(c.state(), State::Selected);
    assert_eq!(r[0], Response::Untagged(Untagged::Exists(172)));
    assert!(
        matches!(&r[1], Response::Untagged(Untagged::Status { code: Some(k), .. })
        if k.name == "UIDVALIDITY" && k.arg == "3857529045")
    );
    assert!(
        matches!(&r[3], Response::Untagged(Untagged::Flags(f)) if f.len() == 5 && f[3] == "\\Seen")
    );
    assert!(
        matches!(&r[4], Response::Untagged(Untagged::Status { code: Some(k), .. })
        if k.name == "PERMANENTFLAGS" && k.arg == "(\\Deleted \\Seen \\*)")
    );
    // A failed select leaves the selected state.
    let t2 = c.select("Nope", false).unwrap();
    serve(
        &mut c,
        &format!("{t2} NO [NONEXISTENT] no such mailbox\r\n"),
    );
    assert_eq!(c.state(), State::Authenticated);
    sent(&mut c);
    assert_eq!(
        c.select("a\"b\\c", true)
            .map(|_| sent(&mut c))
            .unwrap()
            .split_once(' ')
            .unwrap()
            .1,
        "EXAMINE \"a\\\"b\\\\c\"\r\n"
    );
}

const ENVELOPE: &str = "* 12 FETCH (FLAGS (\\Seen) INTERNALDATE \"17-Jul-1996 02:44:25 -0700\" \
RFC822.SIZE 4286 ENVELOPE (\"Wed, 17 Jul 1996 02:23:25 -0700 (PDT)\" \
\"IMAP4rev2 WG mtg summary and minutes\" \
((\"Terry Gray\" NIL \"gray\" \"cac.washington.edu\")) \
((\"Terry Gray\" NIL \"gray\" \"cac.washington.edu\")) \
((\"Terry Gray\" NIL \"gray\" \"cac.washington.edu\")) \
((NIL NIL \"imap\" \"cac.washington.edu\")) \
((NIL NIL \"minutes\" \"CNRI.Reston.VA.US\") (\"John Klensin\" NIL \"KLENSIN\" \"MIT.EDU\")) NIL NIL \
\"<B27397-0100000@cac.washington.edu>\") \
BODY (\"TEXT\" \"PLAIN\" (\"CHARSET\" \"US-ASCII\") NIL NIL \"7BIT\" 3028 92) UID 4827313)\r\n";

#[test]
fn fetch_reads_the_rfc_9051_envelope_example() {
    let mut c = logged_in();
    let t = c.select("INBOX", true).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.take_output();
    let tag = c
        .fetch(
            "12",
            &[
                FetchAttr::Flags,
                FetchAttr::Envelope,
                FetchAttr::Uid,
                FetchAttr::Size,
            ],
            false,
        )
        .unwrap();
    assert_eq!(
        sent(&mut c),
        format!("{tag} FETCH 12 (FLAGS ENVELOPE UID RFC822.SIZE)\r\n")
    );
    let r = serve(&mut c, &format!("{ENVELOPE}{tag} OK FETCH completed\r\n"));
    let Response::Untagged(Untagged::Fetch { seq: 12, items }) = &r[0] else {
        panic!("{r:?}")
    };
    assert_eq!(items[0], FetchItem::Flags(vec!["\\Seen".into()]));
    assert_eq!(
        items[1],
        FetchItem::InternalDate("17-Jul-1996 02:44:25 -0700".into())
    );
    assert_eq!(items[2], FetchItem::Size(4286));
    let FetchItem::Envelope(e) = &items[3] else {
        panic!()
    };
    assert_eq!(
        e.subject.as_deref(),
        Some("IMAP4rev2 WG mtg summary and minutes")
    );
    assert_eq!(e.from[0].name.as_deref(), Some("Terry Gray"));
    assert_eq!(
        (e.from[0].local.as_str(), e.from[0].domain.as_str()),
        ("gray", "cac.washington.edu")
    );
    assert_eq!(e.to[0].name, None);
    assert_eq!(e.cc.len(), 2);
    assert_eq!(e.cc[1].name.as_deref(), Some("John Klensin"));
    assert_eq!(e.bcc.len(), 0);
    assert_eq!(e.in_reply_to, None);
    assert_eq!(
        e.message_id.as_deref(),
        Some("<B27397-0100000@cac.washington.edu>")
    );
    assert!(matches!(&items[4], FetchItem::BodyStructure(Value::List(l)) if l.len() == 8));
    assert_eq!(items[5], FetchItem::Uid(4827313));
}

#[test]
fn an_encoded_word_in_an_envelope_is_decoded() {
    let mut c = logged_in();
    let t = c.select("INBOX", true).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    let r = serve(
        &mut c,
        "* 1 FETCH (ENVELOPE (NIL \"=?utf-8?B?SGVsbG8gd8O2cmxk?=\" ((\"=?ISO-8859-1?Q?Andr=E9?= Pirard\" NIL \"a\" \"b.c\")) NIL NIL NIL NIL NIL NIL NIL))\r\n",
    );
    let Response::Untagged(Untagged::Fetch { items, .. }) = &r[0] else {
        panic!()
    };
    let FetchItem::Envelope(e) = &items[0] else {
        panic!()
    };
    assert_eq!(e.subject.as_deref(), Some("Hello wörld"));
    assert_eq!(e.from[0].name.as_deref(), Some("André Pirard"));
}

#[test]
fn a_body_literal_is_read_whole_with_its_section_and_origin() {
    let mut c = logged_in();
    let t = c.select("INBOX", true).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.take_output();
    let tag = c
        .fetch(
            "4:7,9",
            &[
                FetchAttr::Body {
                    section: Section::HeaderFields(vec!["Date".into(), "From".into()]),
                    peek: true,
                    partial: None,
                },
                FetchAttr::Body {
                    section: Section::Part(vec![1, 2]),
                    peek: false,
                    partial: Some((0, 64)),
                },
                FetchAttr::Body {
                    section: Section::PartMime(vec![2]),
                    peek: true,
                    partial: None,
                },
                FetchAttr::Body {
                    section: Section::Whole,
                    peek: true,
                    partial: None,
                },
                FetchAttr::BodyStructure,
                FetchAttr::InternalDate,
            ],
            true,
        )
        .unwrap();
    assert_eq!(
        sent(&mut c),
        format!(
            "{tag} UID FETCH 4:7,9 (BODY.PEEK[HEADER.FIELDS (Date From)] BODY[1.2]<0.64> BODY.PEEK[2.MIME] BODY.PEEK[] BODYSTRUCTURE INTERNALDATE)\r\n"
        )
    );
    let head = "Date: Wed, 17 Jul 1996 02:23:25 -0700\r\nFrom: a@b.c\r\n\r\n";
    let r = serve(
        &mut c,
        &format!(
            "* 4 FETCH (UID 99 BODY[HEADER.FIELDS (DATE FROM)] {{{}}}\r\n{head}\
             BODY[1.2]<0> \"hi\" BODY[2.MIME] NIL)\r\n{tag} OK done\r\n",
            head.len()
        ),
    );
    let Response::Untagged(Untagged::Fetch { items, .. }) = &r[0] else {
        panic!("{r:?}")
    };
    assert_eq!(items[0], FetchItem::Uid(99));
    assert_eq!(
        items[1],
        FetchItem::Body {
            section: "HEADER.FIELDS (DATE FROM)".into(),
            origin: None,
            data: Some(head.as_bytes().to_vec())
        }
    );
    assert_eq!(
        items[2],
        FetchItem::Body {
            section: "1.2".into(),
            origin: Some(0),
            data: Some(b"hi".to_vec())
        }
    );
    assert_eq!(
        items[3],
        FetchItem::Body {
            section: "2.MIME".into(),
            origin: None,
            data: None
        }
    );
}

#[test]
fn fetch_refuses_what_is_not_a_sequence_set_or_a_field_name() {
    let mut c = logged_in();
    let t = c.select("INBOX", true).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.take_output();
    for bad in [
        "",
        "0",
        "1:2:3",
        "1,,2",
        "1\r\nA LOGOUT",
        "a",
        "1 2",
        "*:",
        "1:*x",
    ] {
        assert!(c.fetch(bad, &[FetchAttr::Flags], false).is_err(), "{bad:?}");
    }
    let hf = |n: &str| FetchAttr::Body {
        section: Section::HeaderFields(vec![n.into()]),
        peek: true,
        partial: None,
    };
    for bad in ["", "A B", "X)\r\nA LOGOUT", "a\"b"] {
        assert!(c.fetch("1", &[hf(bad)], false).is_err(), "{bad:?}");
    }
    assert!(c.fetch("1", &[], false).is_err());
    assert_eq!(sent(&mut c), "");
    // None of it left a command pending.
    assert!(c.noop().is_ok());
}

#[test]
fn idle_runs_until_done() {
    let mut c = logged_in();
    let t = c.select("INBOX", false).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.take_output();
    assert_eq!(c.done(), Err(Error::State("not idling")));
    let tag = c.idle().unwrap();
    assert_eq!(sent(&mut c), format!("{tag} IDLE\r\n"));
    assert_eq!(c.done(), Err(Error::State("not idling")));
    let r = serve(
        &mut c,
        "+ idling\r\n* 4 EXISTS\r\n* 2 EXPUNGE\r\n* 3 FETCH (FLAGS (\\Seen))\r\n",
    );
    assert!(matches!(r[0], Response::Continuation(_)));
    assert_eq!(r[1], Response::Untagged(Untagged::Exists(4)));
    assert_eq!(r[2], Response::Untagged(Untagged::Expunge(2)));
    assert!(matches!(
        &r[3],
        Response::Untagged(Untagged::Fetch { seq: 3, .. })
    ));
    // Only DONE goes while idling.
    assert!(c.noop().is_err());
    c.done().unwrap();
    assert_eq!(sent(&mut c), "DONE\r\n");
    serve(&mut c, &format!("{tag} OK IDLE terminated\r\n"));
    assert_eq!(c.state(), State::Selected);
    assert!(c.noop().is_ok());
}

#[test]
fn logout_ends_the_session() {
    let mut c = logged_in();
    let tag = c.logout().unwrap();
    assert_eq!(sent(&mut c), format!("{tag} LOGOUT\r\n"));
    serve(
        &mut c,
        &format!("* BYE IMAP4rev2 server terminating connection\r\n{tag} OK LOGOUT completed\r\n"),
    );
    assert_eq!(c.state(), State::Closed);
    assert_eq!(c.finish(), Ok(()));
}

#[test]
fn commands_are_checked_against_the_state() {
    let mut c = imap(true);
    assert!(c.noop().is_err(), "before the greeting");
    serve(&mut c, "* OK ready\r\n");
    assert!(c.select("INBOX", false).is_err());
    assert!(c.list("", "*").is_err());
    assert!(c.fetch("1", &[FetchAttr::Flags], false).is_err());
    assert!(c.idle().is_err());
}

#[test]
fn any_split_of_a_transcript_reads_the_same() {
    let wire = format!(
        "* OK [CAPABILITY IMAP4rev2] hi\r\n* LIST () \"/\" {{3}}\r\nA\"B\r\n{ENVELOPE}* 3 EXISTS\r\n"
    );
    let whole = {
        let mut c = imap(true);
        serve(&mut c, &wire)
    };
    assert_eq!(whole.len(), 4);
    for cut in 0..=wire.len() {
        let mut c = imap(true);
        c.feed(&wire.as_bytes()[..cut]).unwrap();
        c.feed(&wire.as_bytes()[cut..]).unwrap();
        assert_eq!(drain(&mut c), whole, "cut at {cut}");
    }
    let mut c = imap(true);
    let mut got = Vec::new();
    for b in wire.as_bytes() {
        c.feed(&[*b]).unwrap();
        got.extend(drain(&mut c));
    }
    assert_eq!(got, whole);
}

#[test]
fn authenticate_plain_needs_what_login_needs_and_the_mechanism() {
    for caps in [
        "IMAP4rev2 AUTH=PLAIN SASL-IR LOGINDISABLED",
        "IMAP4rev2 AUTH=PLAIN LOGINDISABLED",
    ] {
        let mut c = imap(true);
        serve(&mut c, &format!("* OK [CAPABILITY {caps}] ready\r\n"));
        assert_eq!(
            c.authenticate_plain(&Credentials::new(b"u", b"p")),
            Err(Error::InsecureChannel),
            "{caps}"
        );
        assert_eq!(sent(&mut c), "");
        assert!(c.noop().is_ok(), "nothing was left pending");
    }
    for caps in ["IMAP4rev2 SASL-IR", "IMAP4rev2 AUTH=XOAUTH2 SASL-IR"] {
        let mut c = imap(true);
        serve(&mut c, &format!("* OK [CAPABILITY {caps}] ready\r\n"));
        assert!(
            matches!(
                c.authenticate_plain(&Credentials::new(b"u", b"p")),
                Err(Error::Unsupported(_))
            ),
            "{caps}"
        );
        assert_eq!(sent(&mut c), "");
    }
}

#[test]
fn a_capability_list_the_server_sent_during_login_survives_a_plain_ok() {
    // Gmail's way: an untagged CAPABILITY, then a tagged OK with no code.
    let mut c = imap(true);
    serve(&mut c, "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN] ready\r\n");
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(
        &mut c,
        &format!("* CAPABILITY IMAP4rev2 IDLE MOVE\r\n{tag} OK logged in\r\n"),
    );
    assert_eq!(c.state(), State::Authenticated);
    assert!(c.has_capability("IDLE") && c.has_capability("MOVE"));
    // With a code, the code is the list.
    let mut c = imap(true);
    serve(&mut c, "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN] ready\r\n");
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(
        &mut c,
        &format!("{tag} OK [CAPABILITY IMAP4rev2 QUOTA] ok\r\n"),
    );
    assert!(c.has_capability("QUOTA") && !c.has_capability("AUTH=PLAIN"));
    // A refused login changes nothing the server said before.
    let mut c = imap(true);
    serve(&mut c, "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN] ready\r\n");
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(&mut c, &format!("{tag} NO nope\r\n"));
    assert!(c.has_capability("AUTH=PLAIN"));
}

#[test]
fn nothing_moves_the_state_after_a_bye() {
    let mut c = imap(true);
    serve(&mut c, "* OK [CAPABILITY IMAP4rev2] ready\r\n");
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(&mut c, &format!("* BYE going away\r\n{tag} OK done\r\n"));
    assert_eq!(c.state(), State::Closed);
    assert!(c.noop().is_err());
}

#[test]
fn non_ascii_text_needs_imap4rev2_and_utf8() {
    let mut old = imap(true);
    serve(&mut old, "* OK [CAPABILITY IMAP4rev1] ready\r\n");
    assert!(matches!(
        old.login(&Credentials::new("jörg".as_bytes(), b"p")),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(sent(&mut old), "");
    let mut c = logged_in();
    c.select("Entwürfe", false).unwrap();
    assert!(sent(&mut c).ends_with("SELECT \"Entwürfe\"\r\n"));
    let mut c = logged_in();
    assert!(matches!(c.list("", "\u{0}"), Err(Error::Injection(_))));
    let mut o = imap(true);
    serve(&mut o, "* OK [CAPABILITY IMAP4rev1] ready\r\n");
    let tag = o.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(&mut o, &format!("{tag} OK done\r\n"));
    assert!(matches!(
        o.select("Entwürfe", false),
        Err(Error::Unsupported(_))
    ));
    assert!(o.select("Drafts", false).is_ok());
}

#[test]
fn fetch_sets_are_numbers_the_server_can_take() {
    let mut c = logged_in();
    let t = c.select("INBOX", true).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.take_output();
    for ok in ["1", "4294967295", "1:*", "*", "2:4,7,9:*"] {
        c.fetch(ok, &[FetchAttr::Flags], false).unwrap();
        let t = sent(&mut c);
        let tag = t.split(' ').next().unwrap().to_string();
        serve(&mut c, &format!("{tag} OK done\r\n"));
    }
    for bad in [
        "4294967296",
        "99999999999",
        "01",
        "1:007",
        "0:5",
        "-1",
        "1:2:3",
    ] {
        assert!(c.fetch(bad, &[FetchAttr::Flags], false).is_err(), "{bad}");
    }
    let part = |n| FetchAttr::Body {
        section: Section::Whole,
        peek: true,
        partial: Some((0, n)),
    };
    assert!(c.fetch("1", &[part(0)], false).is_err());
    assert!(c.fetch("1", &[part(1)], false).is_ok());
}

fn dual_server() -> Imap {
    let mut c = imap(true);
    serve(
        &mut c,
        "* OK [CAPABILITY IMAP4rev1 IMAP4rev2 AUTH=PLAIN ENABLE] ready\r\n",
    );
    c
}

#[test]
fn a_server_that_lists_both_versions_is_in_rev1_until_it_enables_rev2() {
    // Before authentication: no way to enable, so non-ASCII is refused.
    let mut c = dual_server();
    assert!(matches!(
        c.login(&Credentials::new("jörg".as_bytes(), b"p")),
        Err(Error::Unsupported(_))
    ));
    assert_eq!(sent(&mut c), "");
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    sent(&mut c);
    serve(
        &mut c,
        &format!("{tag} OK [CAPABILITY IMAP4rev1 IMAP4rev2 ENABLE] done\r\n"),
    );
    // Authenticated but not enabled: still refused.
    assert!(matches!(
        c.select("Entwürfe", false),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(c.list("", "Entwürfe"), Err(Error::Unsupported(_))));
    // ENABLE, and the server's answer.
    let en = c.enable(&["IMAP4rev2"]).unwrap();
    assert_eq!(sent(&mut c), format!("{en} ENABLE IMAP4rev2\r\n"));
    assert!(
        c.select("Entwürfe", false).is_err(),
        "not yet, and one command at a time"
    );
    serve(
        &mut c,
        &format!("* ENABLED IMAP4rev2\r\n{en} OK ENABLE completed\r\n"),
    );
    c.select("Entwürfe", false).unwrap();
    assert!(sent(&mut c).ends_with("SELECT \"Entwürfe\"\r\n"));
    // A refusal enables nothing.
    let mut c = dual_server();
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(
        &mut c,
        &format!("{tag} OK [CAPABILITY IMAP4rev1 IMAP4rev2 ENABLE] done\r\n"),
    );
    let en = c.enable(&["IMAP4rev2"]).unwrap();
    serve(&mut c, &format!("{en} NO not that\r\n"));
    assert!(matches!(
        c.select("Entwürfe", false),
        Err(Error::Unsupported(_))
    ));
    // `UTF8=ACCEPT` counts, and a rev2-only server needs no ENABLE.
    let mut c = dual_server();
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(&mut c, &format!("{tag} OK done\r\n"));
    let en = c.enable(&["UTF8=ACCEPT"]).unwrap();
    serve(&mut c, &format!("* ENABLED UTF8=ACCEPT\r\n{en} OK\r\n"));
    assert!(c.select("Entwürfe", false).is_ok());
    let mut c = logged_in();
    assert!(c.select("Entwürfe", false).is_ok());
}

#[test]
fn enable_takes_names_and_only_when_authenticated() {
    let mut c = dual_server();
    assert!(matches!(c.enable(&["IMAP4rev2"]), Err(Error::State(_))));
    let mut c = logged_in();
    for bad in [&[][..], &[""], &["A B"], &["A\r\nB"], &["a\"b"]] {
        assert!(c.enable(bad).is_err(), "{bad:?}");
    }
    assert_eq!(sent(&mut c), "");
}

#[test]
fn a_status_or_continuation_line_may_end_in_braces() {
    let mut c = imap(true);
    c.feed(b"* OK hi\r\n").unwrap();
    for wire in [
        "* OK [ALERT] quota {1+1}\r\n",
        "* NO trouble {+}\r\n",
        "* BYE going {99999999999999999999}\r\n",
    ] {
        let mut c = imap(true);
        c.feed(b"* OK hi\r\n").unwrap();
        assert!(c.feed(wire.as_bytes()).is_ok(), "{wire:?}");
    }
    let mut c = logged_in();
    let tag = c.noop().unwrap();
    assert!(
        c.feed(format!("{tag} NO no such mailbox a{{+}}\r\n").as_bytes())
            .is_ok()
    );
    let mut c = logged_in();
    let t = c.select("INBOX", false).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.idle().unwrap();
    assert!(c.feed(b"+ idling {+5++}\r\n").is_ok());
}

#[test]
fn after_a_bye_nothing_more_is_written() {
    let mut c = imap(true);
    serve(&mut c, "* OK [CAPABILITY IMAP4rev2 AUTH=PLAIN] ready\r\n");
    c.authenticate_plain(&Credentials::new(b"u", b"p")).unwrap();
    sent(&mut c);
    serve(&mut c, "* BYE closing\r\n+ \r\n");
    assert_eq!(
        sent(&mut c),
        "",
        "the credential is not written to a server that is closing"
    );
    let mut c = logged_in();
    let t = c.select("INBOX", false).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    c.idle().unwrap();
    sent(&mut c);
    serve(&mut c, "+ idling\r\n* BYE closing\r\n");
    assert!(c.done().is_err());
    assert_eq!(sent(&mut c), "");
}

#[test]
fn text_with_control_characters_in_an_envelope_is_defused() {
    let mut c = logged_in();
    let t = c.select("INBOX", true).unwrap();
    serve(&mut c, &format!("{t} OK done\r\n"));
    let r = serve(
        &mut c,
        "* 1 FETCH (INTERNALDATE \"17-Jul\x1b[31m\" ENVELOPE (\"d\x07\" \"s\" ((\"n\" NIL \"lo\x1bcal\" \"x.test\") (\"ok\" NIL \"a\" \"b.test\") (NIL NIL \"a\" \"d\u{85}om\")) NIL NIL NIL NIL NIL \"<irt\x01>\" \"<id\x1b>\"))\r\n",
    );
    let Response::Untagged(Untagged::Fetch { items, .. }) = &r[0] else {
        panic!("{r:?}")
    };
    assert_eq!(
        items[0],
        FetchItem::InternalDate("17-Jul\u{FFFD}[31m".into())
    );
    let FetchItem::Envelope(e) = &items[1] else {
        panic!()
    };
    assert_eq!(e.date.as_deref(), Some("d\u{FFFD}"));
    assert_eq!(e.in_reply_to.as_deref(), Some("<irt\u{FFFD}>"));
    assert_eq!(e.message_id.as_deref(), Some("<id\u{FFFD}>"));
    assert_eq!(
        e.from.len(),
        1,
        "an address with a control character in it is dropped"
    );
    assert_eq!(e.from[0].local, "a");
}

#[test]
fn enabled_counts_only_for_an_enable_that_succeeds() {
    // Unsolicited, before login: an error, and rev1 stays.
    let mut c = dual_server();
    assert!(c.feed(b"* ENABLED IMAP4rev2\r\n").is_err());
    // After a refusal: nothing is enabled.
    let mut c = dual_server();
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(
        &mut c,
        &format!("{tag} OK [CAPABILITY IMAP4rev1 IMAP4rev2 ENABLE] done\r\n"),
    );
    let en = c.enable(&["IMAP4rev2"]).unwrap();
    serve(
        &mut c,
        &format!("* ENABLED IMAP4rev2\r\n{en} NO not that\r\n"),
    );
    assert!(matches!(
        c.select("Entwürfe", false),
        Err(Error::Unsupported(_))
    ));
    // Unsolicited later, with nothing pending: an error.
    assert!(c.feed(b"* ENABLED IMAP4rev2\r\n").is_err());
    // And a repeated one is a pair of flags, not a list that grows.
    let mut c = dual_server();
    let tag = c.login(&Credentials::new(b"u", b"p")).unwrap();
    serve(&mut c, &format!("{tag} OK done\r\n"));
    let en = c.enable(&["IMAP4rev2"]).unwrap();
    let flood = "* ENABLED A A A A A A A A A A A A A A A A A A A A\r\n".repeat(300);
    serve(
        &mut c,
        &format!("{flood}* ENABLED IMAP4rev2\r\n{en} OK ok\r\n"),
    );
    assert!(c.select("Entwürfe", false).is_ok());
}
