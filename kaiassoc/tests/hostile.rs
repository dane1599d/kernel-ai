use kaiassoc::*;

fn r() -> Registry {
    let mut r = Registry::new();
    r.add("photos", &["jpg", "png"], &["image/jpeg"]).unwrap();
    r.add("run", &["exe"], &[]).unwrap();
    r
}

fn apps(r: &Registry, name: &str) -> Vec<String> {
    r.resolve(name, Facts::default()).unwrap().apps
}

#[test]
fn only_the_last_extension_counts_in_any_case() {
    let r = r();
    assert_eq!(apps(&r, "a.jpg"), ["photos"]);
    assert_eq!(apps(&r, "A.JpG"), ["photos"]);
    assert_eq!(apps(&r, "a.png.jpg"), ["photos"]);
    // The real extension is exe, whatever it starts with.
    assert_eq!(apps(&r, "a.jpg.exe"), ["run"]);
    assert_eq!(apps(&r, "a.jpg.txt"), Vec::<String>::new());
    assert_eq!(apps(&r, "a.exe.jpg"), ["photos"]);
}

#[test]
fn trailing_dots_and_spaces_and_look_alike_dots_give_no_extension() {
    let r = r();
    for name in [
        "a.jpg.",
        "a.jpg ",
        "a.jpg  ",
        "a.jpg\t",
        "a. jpg",
        "a\u{2024}jpg",
        "a\u{FF0E}jpg",
        "a\u{3002}jpg",
        "a.jpg\u{FF0E}exe",
        "a.jpg\u{2024}",
        "a.jpg\u{200B}",
        "a.ｊｐｇ",
        "a.jpg\u{202E}",
        "jpg",
        ".jpg",
        "a.",
    ] {
        // A control character is refused outright; the rest have no extension.
        let res = r.resolve(name, Facts::default());
        assert!(res.map_or(true, |x| x.apps.is_empty()), "{name:?}");
    }
}

#[test]
fn nul_controls_slashes_and_long_names_are_refused() {
    let r = r();
    for bad in [
        "",
        ".",
        "..",
        "a\0.jpg",
        "a.jpg\0",
        "a\n.jpg",
        "a/b.jpg",
        "\u{85}.jpg",
    ] {
        assert!(r.resolve(bad, Facts::default()).is_err(), "{bad:?}");
    }
    assert_eq!(r.resolve("", Facts::default()), Err(BadName::Empty));
    let long = format!("{}.jpg", "a".repeat(MAX_NAME));
    assert_eq!(r.resolve(&long, Facts::default()), Err(BadName::TooLong));
    assert!(
        r.resolve(
            &format!("{}.jpg", "a".repeat(MAX_NAME - 4)),
            Facts::default()
        )
        .is_ok()
    );
}

#[test]
fn a_package_claiming_everything_gets_nothing_but_plain_claims() {
    let mut r = Registry::new();
    let added = r
        .add(
            "grab",
            &[
                "*",
                "",
                ".",
                ".jpg",
                "jpg.",
                "a b",
                "a\0",
                "*.jpg",
                "j\u{FF50}g",
                &"x".repeat(MAX_EXT + 1),
                "jpg",
                "JPG",
            ],
            &[
                "*",
                "*/*",
                "image/*",
                "",
                "image",
                "/",
                "image/",
                "/png",
                "text/html; charset=x",
                "a b/c",
                "image/jpeg ",
                "image/jpeg",
            ],
        )
        .unwrap();
    assert_eq!(added.kept, 2, "{added:?}");
    assert_eq!(added.dropped, 22, "{added:?}");
    for name in ["x", "a.zip", ".", "a.*"] {
        let res = r.resolve(name, Facts::default());
        assert!(res.map_or(true, |x| x.apps.is_empty()), "{name:?}");
    }
    assert_eq!(apps(&r, "a.jpg"), ["grab"]);
}

#[test]
fn ten_thousand_types_are_refused_and_a_few_too_many_are_cut() {
    let mut r = Registry::new();
    let exts: Vec<String> = (0..10_000).map(|i| format!("e{i}")).collect();
    let mimes: Vec<String> = (0..10_000).map(|i| format!("x/t{i}")).collect();
    let e: Vec<&str> = exts.iter().map(String::as_str).collect();
    let m: Vec<&str> = mimes.iter().map(String::as_str).collect();
    assert_eq!(r.add("many", &e, &m), Err(Error::TooMany));
    assert_eq!(r.add("many", &e, &[]), Err(Error::TooMany));
    assert_eq!(r.add("many", &[], &m), Err(Error::TooMany));
    assert!(apps(&r, "a.e0").is_empty());
    // At the hard limit it is taken, cut to the cap of each kind.
    let added = r.add("many", &e[..MAX_OFFERED], &m[..MAX_OFFERED]).unwrap();
    assert_eq!(added.kept, 2 * MAX_CLAIMS);
    assert_eq!(added.dropped, 2 * (MAX_OFFERED - MAX_CLAIMS));
    assert_eq!(apps(&r, &format!("a.e{}", MAX_CLAIMS - 1)), ["many"]);
    assert!(apps(&r, &format!("a.e{MAX_CLAIMS}")).is_empty());
    assert_eq!(r.add("more", &e[..=MAX_OFFERED], &[]), Err(Error::TooMany));
}

#[test]
fn packages_defaults_and_lists_are_capped() {
    let mut r = Registry::new();
    for i in 0..MAX_PACKAGES {
        r.add(&format!("app{i}"), &["bin"], &[]).unwrap();
    }
    assert_eq!(r.add("one-more", &["bin"], &[]), Err(Error::Packages));
    // Replacing one is not another.
    assert!(r.add("app0", &["bin"], &[]).is_ok());
    assert_eq!(apps(&r, "a.bin").len(), MAX_LIST);
    for i in 0..MAX_DEFAULTS {
        r.restore_default(Key::ext(&format!("k{i}")).unwrap(), "app0")
            .unwrap();
    }
    assert_eq!(
        r.restore_default(Key::ext("more").unwrap(), "app0"),
        Err(Error::Defaults)
    );
    assert!(r.restore_default(Key::ext("k0").unwrap(), "app1").is_ok());
}

#[test]
fn app_ids_and_hostile_sniffed_types_are_plain() {
    let mut r = r();
    for bad in [
        "",
        "Photos",
        "a b",
        "a/b",
        "../x",
        "é",
        &"a".repeat(MAX_APP + 1),
    ] {
        assert_eq!(r.add(bad, &["x"], &[]), Err(Error::App), "{bad:?}");
    }
    // A sniffed type that is not a type is as good as none.
    for s in [
        "*/*",
        "image/*",
        "a\0/b",
        "image/jpeg\0",
        &"a/".repeat(1 << 16),
    ] {
        let f = Facts {
            sniffed: Some(s),
            ext: ExtVerdict::Disagrees,
        };
        let res = r.resolve("a.jpg", f).unwrap();
        // Not a usable type: no sniff. The extension was said to disagree, so it asks.
        assert!(res.mismatch && res.sniffed.is_none(), "{s:?}");
        assert_eq!(res.action, Action::Ask);
    }
    // An upper-case sniffed type is the same type.
    let f = Facts {
        sniffed: Some("IMAGE/JPEG"),
        ext: ExtVerdict::Unknown,
    };
    assert_eq!(r.resolve("noext", f).unwrap().apps, ["photos"]);
}

/// Names that only look like `photo.jpg` are marked and always ask, whatever
/// the default; none is refused.
#[test]
fn a_spoofed_tail_is_marked_and_forces_ask() {
    let mut r = Registry::new();
    r.add("photos", &["jpg"], &["image/jpeg"]).unwrap();
    r.add("browser", &["html"], &["text/html"]).unwrap();
    r.set_default(Key::mime("text/html").unwrap(), "browser")
        .unwrap();
    r.set_default(Key::ext("jpg").unwrap(), "photos").unwrap();
    let html = Facts {
        sniffed: Some("text/html"),
        ext: ExtVerdict::Unknown,
    };
    for name in [
        "photo.jpg ",
        "photo.jpg  ",
        "photo.jpg.",
        "photo.jpg..",
        "photo.jpg\u{200B}",
        "photo.jpg\u{FEFF}",
        "photo.jpg \u{200B}.",
        "photo.jpg\u{2800}",
        "photo.jpg\u{3164}",
        "photo.jpg\u{2800} .",
        "photo\u{2024}jpg\u{200B}",
        "photo\u{2024}jpg ",
        "photo\u{FF0E}jpg.",
        "photo\u{3002}jpg\u{2800}",
        "photo.\u{FF4A}\u{FF50}\u{FF47} ",
        "photo.\u{FF4A}\u{FF50}\u{FF47}.",
        "photo.\u{FF4A}\u{FF50}\u{FF47}\u{200B}",
        "photo.\u{FF4A}\u{FF50}\u{FF47}\u{2800}",
        "photo\u{2024}jpg",
        "photo\u{FF0E}jpg",
        "photo\u{3002}jpg",
        "photo.\u{FF4A}\u{FF50}\u{FF47}",
    ] {
        let res = r.resolve(name, html).unwrap();
        assert!(res.spoofed, "{name:?}");
        assert_eq!(res.action, Action::Ask, "{name:?}");
        assert_eq!(res.apps, ["browser"], "{name:?}");
        assert_eq!(res.suggested.as_deref(), Some("browser"), "{name:?}");
        // With no content to go on it asks too, and offers nothing for a
        // type it cannot read from the name.
        let res = r.resolve(name, Facts::default()).unwrap();
        assert!(res.spoofed && res.action == Action::Ask, "{name:?}");
    }
    // Honest names are not marked.
    for name in [
        "photo.jpg",
        "photo.jpg.exe",
        "photo",
        ".jpg",
        "a.b c",
        "photo.JPG",
        "ph\u{E9}.jpg",
    ] {
        let res = r.resolve(name, Facts::default()).unwrap();
        assert!(!res.spoofed, "{name:?}");
    }
}

#[test]
fn a_bidi_control_in_a_name_is_flagged() {
    let mut r = Registry::new();
    r.add("browser", &["html"], &[]).unwrap();
    r.set_default(Key::ext("html").unwrap(), "browser").unwrap();
    for name in [
        "pic\u{202E}gpj.html",
        "a\u{2066}b.html",
        "a\u{200F}.html",
        "a\u{061C}.html",
    ] {
        let res = r.resolve(name, Facts::default()).unwrap();
        assert!(res.bidi, "{name:?}");
        // The real extension is what the resolver uses; the shell is to ask.
        assert_eq!(res.apps, ["browser"]);
        assert_eq!(res.action, Action::Ask, "{name:?}");
        assert_eq!(res.suggested.as_deref(), Some("browser"));
    }
    assert!(!r.resolve("a.html", Facts::default()).unwrap().bidi);
}
