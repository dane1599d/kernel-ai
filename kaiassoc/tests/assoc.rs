use kaiassoc::*;

fn facts(sniffed: &str, ext_disagrees: bool) -> Facts<'_> {
    Facts {
        sniffed: Some(sniffed),
        ext_disagrees,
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

#[test]
fn a_file_opens_in_the_default_for_its_extension() {
    let mut r = reg();
    let res = r.resolve("a.JPG", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["photos"]);
    r.set_default(Key::ext("jpg").unwrap(), "photos").unwrap();
    let res = r.resolve("a.JPG", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Open("photos".into()));
    assert!(!res.mismatch && !res.stale_default);
    // The same with the type sniffed and agreeing.
    let res = r.resolve("a.jpg", facts("image/jpeg", false)).unwrap();
    assert_eq!(res.apps, ["photos"]);
}

#[test]
fn the_sniffed_type_wins_over_the_extension_and_the_list_is_marked() {
    let mut r = reg();
    r.set_default(Key::ext("jpg").unwrap(), "photos").unwrap();
    r.set_default(Key::mime("text/html").unwrap(), "browser")
        .unwrap();
    let res = r.resolve("photo.jpg", facts("text/html", true)).unwrap();
    assert!(res.mismatch);
    // It is HTML: the photo app's default is not used, and not listed.
    assert_eq!(res.apps, ["browser"]);
    assert_eq!(res.action, Action::Open("browser".into()));
    assert_eq!(res.key, Key::mime("text/html"));
    // With no app for what it really is, the extension's app is not offered.
    let res = r.resolve("photo.jpg", facts("video/mp4", true)).unwrap();
    assert!(res.mismatch && res.apps.is_empty());
    assert_eq!(res.action, Action::Ask);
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
        let res = r.resolve("a.png", facts(s, false)).unwrap();
        assert_eq!(res.apps, ["photos"], "{s:?}");
        assert!(!res.mismatch);
    }
    // A disagreement flag with nothing sniffed is not a mismatch.
    let res = r
        .resolve(
            "a.png",
            Facts {
                sniffed: None,
                ext_disagrees: true,
            },
        )
        .unwrap();
    assert!(!res.mismatch && res.apps == ["photos"]);
}

#[test]
fn a_zip_sniff_with_a_document_extension_falls_back_to_the_extension() {
    let mut r = reg();
    r.add(
        "office",
        &["docx"],
        &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
    )
    .unwrap();
    let res = r
        .resolve("a.docx", facts("application/zip", false))
        .unwrap();
    assert_eq!(res.apps, ["office"]);
}

#[test]
fn two_packages_claiming_one_type_are_both_listed_and_neither_wins_alone() {
    let mut r = reg();
    r.add("gallery", &["jpg"], &[]).unwrap();
    let res = r.resolve("a.jpg", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert_eq!(res.apps, ["gallery", "photos"]);
    r.set_default(Key::ext("jpg").unwrap(), "gallery").unwrap();
    assert_eq!(
        r.resolve("a.jpg", Facts::default()).unwrap().action,
        Action::Open("gallery".into())
    );
}

#[test]
fn a_removed_default_falls_back_to_asking_and_says_so() {
    let mut r = reg();
    r.add("gallery", &["jpg"], &[]).unwrap();
    r.set_default(Key::ext("jpg").unwrap(), "gallery").unwrap();
    assert!(r.remove("gallery"));
    let res = r.resolve("a.jpg", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert!(res.stale_default);
    assert_eq!(res.apps, ["photos"]);
    // The app comes back declaring something else: still not used.
    r.add("gallery", &["gif"], &[]).unwrap();
    let res = r.resolve("a.jpg", Facts::default()).unwrap();
    assert_eq!(res.action, Action::Ask);
    assert!(res.stale_default);
}

#[test]
fn a_default_for_a_type_nobody_declares_is_refused_or_never_used() {
    let mut r = reg();
    assert_eq!(
        r.set_default(Key::ext("zzz").unwrap(), "photos"),
        Err(Error::NotDeclared)
    );
    assert_eq!(
        r.set_default(Key::ext("jpg").unwrap(), "notes"),
        Err(Error::NotDeclared)
    );
    assert_eq!(
        r.set_default(Key::ext("jpg").unwrap(), "ghost"),
        Err(Error::NotDeclared)
    );
    assert_eq!(
        r.set_default(Key::ext("jpg").unwrap(), "A b"),
        Err(Error::App)
    );
    // Settings read back may hold one: it is kept and never used.
    r.restore_default(Key::ext("zzz").unwrap(), "photos")
        .unwrap();
    let res = r.resolve("a.zzz", Facts::default()).unwrap();
    assert_eq!((res.action, res.apps.len()), (Action::Ask, 0));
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
