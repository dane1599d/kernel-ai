use kaisession::{DecodeError, Error, MAX_ENTRIES, MAX_STATE, Session};

const A: &str = "https://a.test:443";

#[test]
fn a_push_state_to_another_origin_and_on_an_empty_list() {
    let mut s = Session::new();
    assert_eq!(s.push_state("https://a.test/", A, b""), Err(Error::Empty));
    assert_eq!(
        s.replace_state("https://a.test/", A, b""),
        Err(Error::Empty)
    );
    assert!(s.is_empty());
    s.navigate("https://a.test/", A, "").unwrap();
    assert_eq!(
        s.push_state("https://evil.test/", "https://evil.test:443", b""),
        Err(Error::CrossOrigin)
    );
    assert_eq!(s.len(), 1);
}

#[test]
fn ten_megabytes_of_state_is_refused() {
    let mut s = Session::new();
    s.navigate("https://a.test/", A, "").unwrap();
    let big = vec![0u8; 10 << 20];
    assert_eq!(
        s.push_state("https://a.test/", A, &big),
        Err(Error::StateTooBig)
    );
    assert_eq!(
        s.replace_state("https://a.test/", A, &big),
        Err(Error::StateTooBig)
    );
    assert_eq!(s.current().unwrap().state, b"");
}

#[test]
fn a_hundred_thousand_push_states_stay_at_the_cap() {
    let mut s = Session::new();
    s.navigate("https://a.test/", A, "").unwrap();
    for i in 0..100_000u32 {
        s.push_state(&format!("https://a.test/{}", i % 7), A, &i.to_le_bytes())
            .unwrap();
        assert!(s.len() <= MAX_ENTRIES);
    }
    assert_eq!(s.len(), MAX_ENTRIES);
    assert_eq!(s.current().unwrap().state, 99_999u32.to_le_bytes());
    // And go(±2^31) from anywhere stays on an entry.
    for d in [i32::MIN, i32::MAX, -1, 1, 0] {
        assert!(s.go(d).is_some());
        assert!(s.index() < s.len());
    }
}

fn sample() -> Vec<u8> {
    let mut s = Session::new();
    s.navigate("https://a.test/1", A, "one").unwrap();
    s.push_state("https://a.test/2", A, b"state").unwrap();
    s.navigate("https://a.test/3", A, "three").unwrap();
    s.back();
    s.encode()
}

/// Rebuilds a blob after a change to its body, with a good checksum, so the
/// caps and the structure are what is tested, not the CRC.
fn reseal(mut body: Vec<u8>) -> Vec<u8> {
    let mut crc = !0u32;
    for &b in &body {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & 0u32.wrapping_sub(crc & 1));
        }
    }
    body.extend_from_slice(&(!crc).to_le_bytes());
    body
}

fn body(b: &[u8]) -> Vec<u8> {
    b[..b.len() - 4].to_vec()
}

#[test]
fn a_restore_blob_that_is_truncated_is_refused_at_every_length() {
    let b = sample();
    for n in 0..b.len() {
        let e = Session::decode(&b[..n]).unwrap_err();
        assert!(
            matches!(
                e,
                DecodeError::Truncated | DecodeError::Checksum | DecodeError::Magic
            ),
            "{n}: {e:?}"
        );
    }
    assert!(Session::decode(&b).is_ok());
}

#[test]
fn a_bad_checksum_and_every_flipped_bit_are_refused() {
    let b = sample();
    for i in 0..b.len() {
        for bit in 0..8 {
            let mut c = b.clone();
            c[i] ^= 1 << bit;
            assert!(Session::decode(&c).is_err(), "byte {i} bit {bit}");
        }
    }
}

#[test]
fn an_index_past_the_list_is_refused() {
    let mut b = body(&sample());
    // The index is the u32 at 8..12.
    b[8..12].copy_from_slice(&3u32.to_le_bytes());
    assert_eq!(Session::decode(&reseal(b.clone())), Err(DecodeError::Index));
    b[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(Session::decode(&reseal(b.clone())), Err(DecodeError::Index));
    // An empty list with an index.
    let mut e = body(&Session::new().encode());
    e[8..12].copy_from_slice(&1u32.to_le_bytes());
    assert_eq!(Session::decode(&reseal(e)), Err(DecodeError::Index));
}

#[test]
fn counts_and_lengths_bigger_than_the_bytes_or_the_caps_are_refused_without_memory() {
    let good = body(&sample());
    // A count the caps forbid, and one the bytes cannot hold.
    for n in [(MAX_ENTRIES + 1) as u32, 1_000_000, u32::MAX] {
        let mut b = good.clone();
        b[4..8].copy_from_slice(&n.to_le_bytes());
        let e = Session::decode(&reseal(b)).unwrap_err();
        assert!(
            matches!(e, DecodeError::TooBig | DecodeError::Truncated),
            "{n}: {e:?}"
        );
    }
    let mut b = good.clone();
    b[4..8].copy_from_slice(&50u32.to_le_bytes());
    assert_eq!(Session::decode(&reseal(b)), Err(DecodeError::Truncated));
    // The first field's length: past the cap, past the bytes.
    for n in [(1u32 << 20), u32::MAX, 1_000_000] {
        let mut b = good.clone();
        b[12..16].copy_from_slice(&n.to_le_bytes());
        let e = Session::decode(&reseal(b)).unwrap_err();
        assert!(
            matches!(e, DecodeError::TooBig | DecodeError::Truncated),
            "{n}: {e:?}"
        );
    }
}

#[test]
fn a_blob_with_state_over_the_caps_or_junk_in_a_field_is_refused() {
    // A hand-made blob: one entry with a state of MAX_STATE + 1.
    let mut b = Vec::new();
    b.extend_from_slice(b"KSH\x01");
    b.extend_from_slice(&1u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    for f in [
        &b"https://a.test/"[..],
        A.as_bytes(),
        b"",
        &vec![0u8; MAX_STATE + 1][..],
    ] {
        b.extend_from_slice(&(f.len() as u32).to_le_bytes());
        b.extend_from_slice(f);
    }
    assert_eq!(Session::decode(&reseal(b)), Err(DecodeError::TooBig));
    // Total state: 9 entries of MAX_STATE.
    let mut b = Vec::new();
    b.extend_from_slice(b"KSH\x01");
    b.extend_from_slice(&9u32.to_le_bytes());
    b.extend_from_slice(&0u32.to_le_bytes());
    for _ in 0..9 {
        for f in [
            &b"https://a.test/"[..],
            A.as_bytes(),
            b"",
            &vec![0u8; MAX_STATE][..],
        ] {
            b.extend_from_slice(&(f.len() as u32).to_le_bytes());
            b.extend_from_slice(f);
        }
    }
    assert_eq!(Session::decode(&reseal(b)), Err(DecodeError::TooBig));
    // Not UTF-8; an empty URL; a control character; trailing bytes; the version; the magic.
    let make = |url: &[u8], origin: &[u8]| {
        let mut b = Vec::new();
        b.extend_from_slice(b"KSH\x01");
        b.extend_from_slice(&1u32.to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes());
        for f in [url, origin, b"", b""] {
            b.extend_from_slice(&(f.len() as u32).to_le_bytes());
            b.extend_from_slice(f);
        }
        b
    };
    assert_eq!(
        Session::decode(&reseal(make(b"\xff\xfe", A.as_bytes()))),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        Session::decode(&reseal(make(b"", A.as_bytes()))),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        Session::decode(&reseal(make(b"a\nb", A.as_bytes()))),
        Err(DecodeError::Invalid)
    );
    assert_eq!(
        Session::decode(&reseal(make(b"https://a/", b""))),
        Err(DecodeError::Invalid)
    );
    let mut t = make(b"https://a/", A.as_bytes());
    t.push(0);
    assert_eq!(Session::decode(&reseal(t)), Err(DecodeError::Trailing));
    let mut v = make(b"https://a/", A.as_bytes());
    v[3] = 2;
    assert_eq!(Session::decode(&reseal(v)), Err(DecodeError::Version));
    let mut m = make(b"https://a/", A.as_bytes());
    m[0] = b'X';
    assert_eq!(Session::decode(&reseal(m)), Err(DecodeError::Magic));
    assert!(Session::decode(&reseal(make(b"https://a/", A.as_bytes()))).is_ok());
}

#[test]
fn nothing_decodes_into_more_than_the_caps() {
    // Any bytes at all: never a panic, and what does decode is within the caps.
    let mut x = 0xDEAD_BEEF_CAFE_F00Du64;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let seed = sample();
    for _ in 0..20_000 {
        let mut b = seed.clone();
        for _ in 0..(1 + next() % 4) {
            let i = (next() % b.len() as u64) as usize;
            b[i] = next() as u8;
        }
        if next() % 2 == 0 {
            b.truncate((next() % b.len() as u64) as usize);
        }
        if let Ok(s) = Session::decode(&b) {
            assert!(s.len() <= MAX_ENTRIES && (s.is_empty() || s.index() < s.len()));
        }
        let r: Vec<u8> = (0..(next() % 64)).map(|_| next() as u8).collect();
        let _ = Session::decode(&r);
    }
}
