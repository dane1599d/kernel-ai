use kaisession::{Error, MAX_ENTRIES, MAX_STATE, MAX_TITLE, Session};

const A: &str = "https://a.test:443";
const B: &str = "https://b.test:443";

fn urls(s: &Session) -> Vec<&str> {
    s.entries().iter().map(|e| e.url.as_str()).collect()
}

fn three() -> Session {
    let mut s = Session::new();
    s.navigate("https://a.test/1", A, "one").unwrap();
    s.navigate("https://a.test/2", A, "two").unwrap();
    s.navigate("https://b.test/3", B, "three").unwrap();
    s
}

#[test]
fn navigation_appends_and_a_new_one_drops_the_forward_entries() {
    let mut s = three();
    assert_eq!((s.len(), s.index()), (3, 2));
    assert_eq!(s.current().unwrap().url, "https://b.test/3");
    assert_eq!(s.back().unwrap().url, "https://a.test/2");
    assert_eq!(s.back().unwrap().url, "https://a.test/1");
    assert!(!s.can_go_back() && s.can_go_forward());
    s.navigate("https://a.test/new", A, "new").unwrap();
    assert_eq!(urls(&s), ["https://a.test/1", "https://a.test/new"]);
    assert_eq!(s.index(), 1);
    assert!(!s.can_go_forward());
}

#[test]
fn go_back_and_forward_clamp() {
    let mut s = three();
    assert_eq!(s.go(-100).unwrap().url, "https://a.test/1");
    assert_eq!(s.index(), 0);
    assert_eq!(s.back().unwrap().url, "https://a.test/1");
    assert_eq!(s.go(1).unwrap().url, "https://a.test/2");
    assert_eq!(s.go(100).unwrap().url, "https://b.test/3");
    assert_eq!(s.forward().unwrap().url, "https://b.test/3");
    assert_eq!(s.go(0).unwrap().url, "https://b.test/3");
    assert_eq!(s.go(i32::MIN).unwrap().url, "https://a.test/1");
    assert_eq!(s.go(i32::MAX).unwrap().url, "https://b.test/3");
    assert!(Session::new().go(1).is_none());
    assert!(Session::new().back().is_none());
}

#[test]
fn push_state_adds_an_entry_within_the_origin() {
    let mut s = three();
    s.back();
    s.back();
    // From the first entry: the forward ones are dropped.
    s.push_state("https://a.test/1?page=2", A, b"state-1")
        .unwrap();
    assert_eq!(urls(&s), ["https://a.test/1", "https://a.test/1?page=2"]);
    assert_eq!(s.current().unwrap().state, b"state-1");
    assert_eq!(s.current().unwrap().origin, A);
    assert_eq!(s.current().unwrap().title, "");
    s.back();
    assert_eq!(s.current().unwrap().state, b"");
    s.forward();
    assert_eq!(s.current().unwrap().state, b"state-1");
}

#[test]
fn replace_state_changes_the_current_entry_only() {
    let mut s = three();
    s.back();
    s.replace_state("https://a.test/2?x=1", A, b"s").unwrap();
    assert_eq!(
        urls(&s),
        [
            "https://a.test/1",
            "https://a.test/2?x=1",
            "https://b.test/3"
        ]
    );
    assert_eq!(s.index(), 1);
    assert_eq!(s.current().unwrap().state, b"s");
    assert_eq!(s.current().unwrap().title, "two");
}

#[test]
fn a_state_call_to_another_origin_is_refused_and_changes_nothing() {
    // The current entry is on B.
    let mut s = three();
    let before = s.clone();
    assert_eq!(
        s.push_state("https://b.test/x", A, b"s"),
        Err(Error::CrossOrigin)
    );
    assert_eq!(
        s.replace_state("https://a.test/x", A, b"s"),
        Err(Error::CrossOrigin)
    );
    assert_eq!(
        s.push_state("https://b.test/x", "https://b.test:8443", b""),
        Err(Error::CrossOrigin)
    );
    assert_eq!(
        s.replace_state("https://b.test/x", "null#1", b""),
        Err(Error::CrossOrigin)
    );
    assert_eq!(s, before);
    // The same origin goes through.
    assert_eq!(s.replace_state("https://b.test/x", B, b"s"), Ok(()));
}

#[test]
fn the_state_is_capped() {
    let mut s = three();
    assert!(
        s.push_state("https://b.test/s", B, &vec![1; MAX_STATE])
            .is_ok()
    );
    let before = s.clone();
    assert_eq!(
        s.push_state("https://b.test/s", B, &vec![1; MAX_STATE + 1]),
        Err(Error::StateTooBig)
    );
    assert_eq!(
        s.replace_state("https://b.test/s", B, &vec![1; 10 << 20]),
        Err(Error::StateTooBig)
    );
    assert_eq!(s, before);
}

#[test]
fn titles_are_cut_and_set() {
    let mut s = Session::new();
    s.navigate("https://a.test/", A, &"é".repeat(MAX_TITLE))
        .unwrap();
    let t = &s.current().unwrap().title;
    assert!(t.len() <= MAX_TITLE && t.chars().all(|c| c == 'é'));
    s.set_title("new");
    assert_eq!(s.current().unwrap().title, "new");
    Session::new().set_title("nothing there");
}

#[test]
fn the_entry_count_is_capped_oldest_first_and_the_current_stays() {
    let mut s = Session::new();
    for i in 0..MAX_ENTRIES + 20 {
        s.navigate(&format!("https://a.test/{i}"), A, "").unwrap();
    }
    assert_eq!(s.len(), MAX_ENTRIES);
    assert_eq!(s.entries()[0].url, "https://a.test/20");
    assert_eq!(
        s.current().unwrap().url,
        format!("https://a.test/{}", MAX_ENTRIES + 19)
    );
    // Gone back to the oldest, then a push: the current is never the one dropped.
    s.go(-1000);
    assert_eq!(s.index(), 0);
    s.push_state("https://a.test/pushed", A, b"x").unwrap();
    assert_eq!(s.current().unwrap().url, "https://a.test/pushed");
    assert_eq!(s.len(), 2);
}

#[test]
fn the_total_state_is_capped_oldest_first() {
    let mut s = Session::new();
    s.navigate("https://a.test/", A, "").unwrap();
    for i in 0..20 {
        s.push_state(&format!("https://a.test/{i}"), A, &vec![i as u8; MAX_STATE])
            .unwrap();
    }
    let total: usize = s.entries().iter().map(|e| e.state.len()).sum();
    assert!(total <= 8 << 20, "{total}");
    // The newest are what is left, the current among them.
    assert_eq!(s.current().unwrap().url, "https://a.test/19");
    assert_eq!(s.current().unwrap().state[0], 19);
}

#[test]
fn urls_and_origins_are_checked() {
    let mut s = Session::new();
    for bad in [
        "",
        "https://a.test/\n",
        "https://a.test/\u{0}",
        &"a".repeat(33 * 1024),
    ] {
        assert_eq!(s.navigate(bad, A, ""), Err(Error::BadUrl), "{:.10}", bad);
    }
    assert_eq!(s.navigate("https://a.test/", "", ""), Err(Error::BadOrigin));
    assert_eq!(
        s.navigate("https://a.test/", &"o".repeat(300), ""),
        Err(Error::BadOrigin)
    );
    assert!(s.is_empty());
}

#[test]
fn a_session_comes_back_from_its_bytes() {
    let mut s = three();
    s.push_state("https://b.test/p", B, b"\x00\x01binary\xff")
        .unwrap();
    s.back();
    s.set_title("héllo");
    let bytes = s.encode();
    assert_eq!(Session::decode(&bytes).unwrap(), s);
    let empty = Session::new();
    assert_eq!(Session::decode(&empty.encode()).unwrap(), empty);
}
