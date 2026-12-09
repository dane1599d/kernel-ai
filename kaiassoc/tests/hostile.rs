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
fn ten_thousand_types_are_cut_at_the_cap() {
    let mut r = Registry::new();
    let exts: Vec<String> = (0..10_000).map(|i| format!("e{i}")).collect();
    let mimes: Vec<String> = (0..10_000).map(|i| format!("x/t{i}")).collect();
    let e: Vec<&str> = exts.iter().map(String::as_str).collect();
    let m: Vec<&str> = mimes.iter().map(String::as_str).collect();
    let added = r.add("many", &e, &m).unwrap();
    assert_eq!(added.kept, 2 * MAX_CLAIMS);
    assert_eq!(added.dropped, 20_000 - 2 * MAX_CLAIMS);
    assert_eq!(apps(&r, &format!("a.e{}", MAX_CLAIMS - 1)), ["many"]);
    assert!(apps(&r, &format!("a.e{MAX_CLAIMS}")).is_empty());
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
            ext_disagrees: true,
        };
        let res = r.resolve("a.jpg", f).unwrap();
        assert!(!res.mismatch, "{s:?}");
        assert_eq!(res.apps, ["photos"]);
    }
    // An upper-case sniffed type is the same type.
    let f = Facts {
        sniffed: Some("IMAGE/JPEG"),
        ext_disagrees: false,
    };
    assert_eq!(r.resolve("noext", f).unwrap().apps, ["photos"]);
}
