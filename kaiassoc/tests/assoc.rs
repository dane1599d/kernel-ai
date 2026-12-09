use ExtVerdict::{Agrees, Disagrees, Unknown};
use kaiassoc::*;

fn facts(sniffed: &str, ext: ExtVerdict) -> Facts<'_> {
    Facts {
        sniffed: Some(sniffed),
        ext,
    }
}

fn reg() -> Registry {
    let mut r = Registry::new();
    r.add(
        "photos",
        &["jpg", "jpeg", "png"],
        &["image/jpeg", "image/png"],
    )
    .unwrap();
    r.add("browser", &["html", "htm"], &["text/html"]).unwrap();
    r.add("notes", &["txt", "md"], &["text/plain"]).unwrap();
    r
}

fn k(ext: &str) -> Key {
    Key::ext(ext).unwrap()
}

fn m(mime: &str) -> Key {
    Key::mime(mime).unwrap()
}

#[test]
fn a_file_opens_in_the_default_for_its_extension() {
    let mut r = reg();
    let res = r.resolve("a.JPG", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["photos"]);
    r.set_default(k("jpg"), "photos").unwrap();
    let res = r.resolve("a.JPG", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Open("photos".into()));
    assert!(!res.mismatch && !res.stale_default && !res.spoofed && res.suggested.is_none());
    let res = r.resolve("a.jpg", facts("image/jpeg", Agrees)).unwrap();
    assert_eq!(res.action, Action::Open("photos".into()));
}

#[test]
fn a_mismatch_asks_with_the_sniffed_list_and_suggests_its_default() {
    let mut r = reg();
    r.set_default(k("jpg"), "photos").unwrap();
    r.set_default(m("text/html"), "browser").unwrap();
    let res = r
        .resolve("photo.jpg", facts("text/html", Disagrees))
        .unwrap();
    // It is HTML: never opened without asking, never as a photo.
    assert_eq!(res.action, Action::Ask);
    assert!(res.mismatch);
    assert_eq!(res.apps, ["browser"]);
    assert_eq!(res.suggested.as_deref(), Some("browser"));
    assert_eq!(
        (res.key.clone(), res.sniffed.clone(), res.ext.clone()),
        (Some(m("text/html")), Some(m("text/html")), Some(k("jpg")))
    );
    assert!(!res.stale_default);
    // With no app for what it really is, the key still says what it is.
    let res = r
        .resolve("photo.jpg", facts("video/mp4", Disagrees))
        .unwrap();
    assert!(res.mismatch && res.apps.is_empty() && res.suggested.is_none());
    assert_eq!(res.key, Some(m("video/mp4")));
    assert_eq!(res.action, Action::Ask);
}

#[test]
fn an_extension_kaisniff_does_not_know_does_not_beat_a_strong_sniff() {
    let mut r = reg();
    r.add("runner", &["exe", "sh"], &["application/x-msdownload"])
        .unwrap();
    r.set_default(k("exe"), "runner").unwrap();
    r.set_default(m("text/html"), "browser").unwrap();
    // game.exe that is HTML: marked, asked, and the browser is what is offered.
    let res = r.resolve("game.exe", facts("text/html", Unknown)).unwrap();
    assert!(res.mismatch);
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["browser"]);
    assert_eq!(res.suggested.as_deref(), Some("browser"));
    // Its apps do open the content: no mismatch.
    let res = r
        .resolve("game.exe", facts("application/x-msdownload", Unknown))
        .unwrap();
    assert!(!res.mismatch);
    assert_eq!(res.action, Action::Open("runner".into()));
    // A weak sniff says little: the exe runner stays.
    let res = r.resolve("run.sh", facts("text/plain", Unknown)).unwrap();
    assert!(!res.mismatch);
    // (No default is set for sh.)
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["runner"]);
    // An extension nobody opens does not vouch for the content either: asked,
    // marked, with the browser as the suggestion.
    let res = r.resolve("a.zzz", facts("text/html", Unknown)).unwrap();
    assert!(res.mismatch);
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.suggested.as_deref(), Some("browser"));
    // No extension at all is not an unknown one.
    let res = r.resolve("README", facts("text/html", Unknown)).unwrap();
    assert!(!res.mismatch);
    assert_eq!(res.action, Action::Open("browser".into()));
}

/// The extension's default is an app that does not itself open the content's
/// type, though another app of the extension does: it asks.
#[test]
fn an_extension_default_that_does_not_open_the_content_asks() {
    let mut r = reg();
    r.add("viewer", &["htm"], &[]).unwrap();
    r.set_default(k("htm"), "viewer").unwrap();
    let res = r.resolve("a.htm", facts("text/html", Unknown)).unwrap();
    assert!(res.mismatch);
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["browser"]);
    // With kaisniff vouching for the extension, the default stands.
    let res = r.resolve("a.htm", facts("text/html", Agrees)).unwrap();
    assert_eq!(res.action, Action::Open("viewer".into()));
}

#[test]
fn a_weak_sniff_does_not_take_over_a_more_specific_extension() {
    let mut r = reg();
    r.add(
        "office",
        &["docx"],
        &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
    )
    .unwrap();
    r.add("reader", &["epub"], &[]).unwrap();
    r.add("zipper", &[], &["application/zip"]).unwrap();
    r.add("editor", &["py"], &[]).unwrap();
    r.set_default(m("application/zip"), "zipper").unwrap();
    r.set_default(m("text/plain"), "notes").unwrap();
    r.set_default(k("docx"), "office").unwrap();
    r.set_default(k("epub"), "reader").unwrap();
    r.set_default(k("py"), "editor").unwrap();
    for (name, essence, app) in [
        ("a.docx", "application/zip", "office"),
        ("b.epub", "application/zip", "reader"),
        ("c.py", "text/plain", "editor"),
        // No extension default: the weak sniff's default applies.
        ("d.zip", "application/zip", "zipper"),
        ("README", "text/plain", "notes"),
    ] {
        let res = r.resolve(name, facts(essence, Unknown)).unwrap();
        assert_eq!(res.action, Action::Open(app.into()), "{name}");
        assert!(!res.mismatch, "{name}");
    }
    // When the extension disagrees the sniff still wins, weak or not.
    let res = r.resolve("a.docx", facts("text/plain", Disagrees)).unwrap();
    assert!(res.mismatch);
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.suggested.as_deref(), Some("notes"));
}

#[test]
fn a_generic_or_missing_sniff_leaves_the_extension_to_decide() {
    let r = reg();
    for s in [
        "application/octet-stream",
        "unknown/unknown",
        "application/unknown",
        "",
        "nonsense",
    ] {
        let res = r.resolve("a.png", facts(s, Unknown)).unwrap();
        assert_eq!(res.apps, ["photos"], "{s:?}");
        assert!(!res.mismatch);
    }
    // The extension was said to name another type, and the content says
    // nothing usable: ask, marked, not the extension's app.
    for sniffed in [None, Some("application/octet-stream"), Some("nonsense")] {
        let mut r = reg();
        r.set_default(k("png"), "photos").unwrap();
        let res = r
            .resolve(
                "a.png",
                Facts {
                    sniffed,
                    ext: Disagrees,
                },
            )
            .unwrap();
        assert!(res.mismatch, "{sniffed:?}");
        assert_eq!(res.action, Action::Ask);
        assert_eq!(res.suggested.as_deref(), Some("photos"));
    }
}

#[test]
fn two_packages_claiming_one_type_are_both_listed_and_neither_wins_alone() {
    let mut r = reg();
    r.add("gallery", &["jpg"], &[]).unwrap();
    let res = r.resolve("a.jpg", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["gallery", "photos"]);
    r.set_default(k("jpg"), "gallery").unwrap();
    assert_eq!(
        r.resolve("a.jpg", Facts::default()).unwrap().action,
        Action::Open("gallery".into())
    );
    // The default leads the list even when it sorts last.
    r.set_default(k("jpg"), "photos").unwrap();
    assert_eq!(
        r.resolve("a.jpg", Facts::default()).unwrap().apps,
        ["photos", "gallery"]
    );
}

#[test]
fn a_default_past_the_cut_of_the_list_is_still_a_default() {
    let mut r = Registry::new();
    for i in 0..40 {
        r.add(&format!("a{i:02}"), &["pdf"], &[]).unwrap();
    }
    r.add("pdfview", &["pdf"], &[]).unwrap();
    r.set_default(k("pdf"), "pdfview").unwrap();
    let res = r.resolve("x.pdf", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Open("pdfview".into()));
    assert!(!res.stale_default);
    assert_eq!(res.apps.len(), MAX_LIST);
    assert_eq!(res.apps[0], "pdfview");
}

#[test]
fn removing_an_app_drops_its_defaults_and_a_new_one_under_the_id_starts_clean() {
    let mut r = reg();
    r.add("gallery", &["jpg"], &[]).unwrap();
    r.set_default(k("jpg"), "gallery").unwrap();
    assert!(r.remove("gallery"));
    assert_eq!(r.default_for(&k("jpg")), None);
    let res = r.resolve("a.jpg", Facts::default()).unwrap();
    assert_eq!((res.action, res.stale_default), (Action::Ask, false));
    r.add("gallery", &["jpg"], &[]).unwrap();
    assert_eq!(
        r.resolve("a.jpg", Facts::default()).unwrap().action,
        Action::Ask
    );
    // An update in place keeps it.
    r.set_default(k("jpg"), "gallery").unwrap();
    r.add("gallery", &["jpg", "gif"], &[]).unwrap();
    assert_eq!(r.default_for(&k("jpg")), Some("gallery"));
}

#[test]
fn a_stale_default_asks_even_when_a_later_key_has_a_good_one() {
    let mut r = reg();
    r.add("sandbox", &[], &["text/html"]).unwrap();
    r.set_default(m("text/html"), "sandbox").unwrap();
    r.set_default(k("html"), "browser").unwrap();
    r.remove("sandbox");
    // remove drops the default; a default read back from Settings is stale.
    r.restore_default(m("text/html"), "sandbox").unwrap();
    let res = r.resolve("a.html", facts("text/html", Agrees)).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert!(res.stale_default);
    assert_eq!(res.apps, ["browser"]);
    // An app that dropped the type in an update is stale too.
    let mut r = reg();
    r.set_default(k("jpg"), "photos").unwrap();
    r.add("photos", &["gif"], &[]).unwrap();
    let res = r.resolve("a.jpg", Facts::default()).unwrap();
    assert_eq!((res.action, res.stale_default), (Action::Ask, true));
}

#[test]
fn a_default_for_a_type_nobody_declares_is_refused_or_never_used() {
    let mut r = reg();
    assert_eq!(r.set_default(k("zzz"), "photos"), Err(Error::NotDeclared));
    assert_eq!(r.set_default(k("jpg"), "notes"), Err(Error::NotDeclared));
    assert_eq!(r.set_default(k("jpg"), "ghost"), Err(Error::NotDeclared));
    assert_eq!(r.set_default(k("jpg"), "A b"), Err(Error::App));
    r.restore_default(k("zzz"), "photos").unwrap();
    let res = r.resolve("a.zzz", Facts::default()).unwrap();
    assert_eq!(
        (res.action, res.apps.len(), res.stale_default),
        (Action::Ask, 0, true)
    );
}

#[test]
fn replacing_a_package_replaces_its_claims() {
    let mut r = reg();
    r.add("photos", &["gif"], &[]).unwrap();
    assert!(
        r.resolve("a.jpg", Facts::default())
            .unwrap()
            .apps
            .is_empty()
    );
    assert_eq!(
        r.resolve("a.gif", Facts::default()).unwrap().apps,
        ["photos"]
    );
}

#[test]
fn keys_are_only_what_the_claim_rules_make() {
    for bad in ["", "*", "JPG ", "a.b", &"x".repeat(MAX_EXT + 1)] {
        assert!(Key::ext(bad).is_none(), "{bad:?}");
    }
    assert_eq!(Key::ext("JPG").unwrap().as_str(), "jpg");
    assert!(Key::mime("*/*").is_none() && Key::mime("image/*").is_none());
    assert_eq!(Key::mime("IMAGE/JPEG"), Key::mime("image/jpeg"));
    assert!(Key::ext("jpg").unwrap().is_ext() && !Key::mime("a/b").unwrap().is_ext());
}
