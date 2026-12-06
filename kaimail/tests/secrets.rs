//! A credential is never printed: no `Debug` of a type that held one shows it,
//! in a form it was given in, on the wire or encoded.

mod common;
use common::*;
use kaimail::smtp::Event;
use kaimail::text::base64_encode;
use kaimail::{Credentials, Secret};

const USER: &[u8] = b"zebra.user@mail.test";
const PASS: &[u8] = b"hunter2-correct-horse";

fn forms() -> Vec<String> {
    let mut plain = vec![0u8];
    plain.extend_from_slice(USER);
    plain.push(0);
    plain.extend_from_slice(PASS);
    vec![
        String::from_utf8_lossy(USER).into_owned(),
        String::from_utf8_lossy(PASS).into_owned(),
        base64_encode(&plain),
        base64_encode(PASS),
        "hunter2".into(),
        "correct-horse".into(),
    ]
}

fn clean(shown: &str) {
    for f in forms() {
        assert!(!shown.contains(&f), "{shown:?} shows {f:?}");
    }
}

#[test]
fn secret_and_credentials_print_nothing_of_the_bytes() {
    let s = Secret::from_slice(PASS);
    assert_eq!(format!("{s:?}"), "Secret(<redacted>)");
    assert_eq!(format!("{s:#?}"), "Secret(<redacted>)");
    let c = Credentials::new(USER, PASS);
    clean(&format!("{c:?}"));
    clean(&format!("{c:#?}"));
    assert_eq!(format!("{c:?}"), "Credentials(<redacted>)");
    // Inside another type that derives Debug.
    #[derive(Debug)]
    #[allow(dead_code)]
    struct Holder(Credentials, Secret, Vec<Secret>, Option<Secret>);
    let h = Holder(
        Credentials::new(USER, PASS),
        Secret::from_slice(PASS),
        vec![Secret::from_slice(USER)],
        Some(Secret::new(PASS.to_vec())),
    );
    clean(&format!("{h:?}"));
    clean(&format!("{h:#?}"));
}

#[test]
fn the_imap_client_does_not_print_a_credential_at_any_point() {
    for sasl_ir in [true, false] {
        let mut c = imap(true);
        let caps = if sasl_ir {
            "IMAP4rev2 AUTH=PLAIN SASL-IR"
        } else {
            "IMAP4rev2 AUTH=PLAIN"
        };
        serve(&mut c, &format!("* OK [CAPABILITY {caps}] ready\r\n"));
        clean(&format!("{c:?}"));
        let cred = Credentials::new(USER, PASS);
        let tag = c.authenticate_plain(&cred).unwrap();
        // Its command, its pending state and its events, before the output is taken.
        clean(&format!("{c:?}"));
        clean(&format!("{c:#?}"));
        let out = sent(&mut c);
        assert!(out.contains("AUTHENTICATE PLAIN"));
        clean(&format!("{c:?}"));
        if !sasl_ir {
            c.feed(b"+ \r\n").unwrap();
            clean(&format!("{c:?}"));
            sent(&mut c);
        }
        let ev = serve(&mut c, &format!("{tag} NO [AUTHENTICATIONFAILED] nope\r\n"));
        clean(&format!("{ev:?}"));
        clean(&format!("{c:?}"));
        let tag = c.login(&cred).unwrap();
        clean(&format!("{c:?}"));
        clean(&format!("{:?}", sent(&mut c).len()));
        let _ = tag;
    }
}

#[test]
fn the_smtp_client_does_not_print_a_credential_at_any_point() {
    let mut c = smtp_ready(true, &["AUTH PLAIN"]);
    clean(&format!("{c:?}"));
    c.auth_plain(&Credentials::new(USER, PASS)).unwrap();
    clean(&format!("{c:?}"));
    clean(&format!("{c:#?}"));
    assert!(smtp_sent(&mut c).starts_with("AUTH PLAIN "));
    c.feed(b"535 5.7.8 no\r\n").unwrap();
    let ev = smtp_events(&mut c);
    assert!(matches!(ev[0], Event::AuthFailed(_)));
    clean(&format!("{ev:?}"));
    clean(&format!("{c:?}"));
}

#[test]
fn errors_name_a_rule_never_the_data() {
    let mut c = imap(true);
    serve(&mut c, "* OK ready\r\n");
    let e = c
        .login(&Credentials::new(b"u", b"pass\r\nword-secret"))
        .unwrap_err();
    clean(&format!("{e:?}"));
    assert!(!format!("{e:?}").contains("word-secret"));
}
