//! RFC 7541 appendix C byte for byte: decoded, and encoded back, and the
//! integer and Huffman examples.

mod common;
use common::*;
use kaih2::{Decoder, Encoder, Huffman, Indexing, Limits, huff};

const REQ1: &[(&str, &str)] = &[
    (":method", "GET"),
    (":scheme", "http"),
    (":path", "/"),
    (":authority", "www.example.com"),
];
const REQ2: &[(&str, &str)] = &[
    (":method", "GET"),
    (":scheme", "http"),
    (":path", "/"),
    (":authority", "www.example.com"),
    ("cache-control", "no-cache"),
];
const REQ3: &[(&str, &str)] = &[
    (":method", "GET"),
    (":scheme", "https"),
    (":path", "/index.html"),
    (":authority", "www.example.com"),
    ("custom-key", "custom-value"),
];
const RES1: &[(&str, &str)] = &[
    (":status", "302"),
    ("cache-control", "private"),
    ("date", "Mon, 21 Oct 2013 20:13:21 GMT"),
    ("location", "https://www.example.com"),
];
const RES2: &[(&str, &str)] = &[
    (":status", "307"),
    ("cache-control", "private"),
    ("date", "Mon, 21 Oct 2013 20:13:21 GMT"),
    ("location", "https://www.example.com"),
];
const RES3: &[(&str, &str)] = &[
    (":status", "200"),
    ("cache-control", "private"),
    ("date", "Mon, 21 Oct 2013 20:13:22 GMT"),
    ("location", "https://www.example.com"),
    ("content-encoding", "gzip"),
    (
        "set-cookie",
        "foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; max-age=3600; version=1",
    ),
];

// C.3: requests without Huffman.
const C3: [&str; 3] = [
    "8286 8441 0f77 7777 2e65 7861 6d70 6c65 2e63 6f6d",
    "8286 84be 5808 6e6f 2d63 6163 6865",
    "8287 85bf 400a 6375 7374 6f6d 2d6b 6579 0c63 7573 746f 6d2d 7661 6c75 65",
];
// C.4: the same with Huffman.
const C4: [&str; 3] = [
    "8286 8441 8cf1 e3c2 e5f2 3a6b a0ab 90f4 ff",
    "8286 84be 5886 a8eb 1064 9cbf",
    "8287 85bf 4088 25a8 49e9 5ba9 7d7f 8925 a849 e95b b8e8 b4bf",
];
// C.5: responses without Huffman, a 256-octet table.
const C5: [&str; 3] = [
    "4803 3330 3258 0770 7269 7661 7465 611d 4d6f 6e2c 2032 3120 4f63 7420 3230 3133 \
     2032 303a 3133 3a32 3120 474d 546e 1768 7474 7073 3a2f 2f77 7777 2e65 7861 6d70 \
     6c65 2e63 6f6d",
    "4803 3330 37c1 c0bf",
    "88c1 611d 4d6f 6e2c 2032 3120 4f63 7420 3230 3133 2032 303a 3133 3a32 3220 474d \
     54c0 5a04 677a 6970 7738 666f 6f3d 4153 444a 4b48 514b 425a 584f 5157 454f 5049 \
     5541 5851 5745 4f49 553b 206d 6178 2d61 6765 3d33 3630 303b 2076 6572 7369 6f6e \
     3d31",
];
// C.6: responses with Huffman.
const C6: [&str; 3] = [
    "4882 6402 5885 aec3 771a 4b61 96d0 7abe 9410 54d4 44a8 2005 9504 0b81 66e0 82a6 \
     2d1b ff6e 919d 29ad 1718 63c7 8f0b 97c8 e9ae 82ae 43d3",
    "4883 640e ffc1 c0bf",
    "88c1 6196 d07a be94 1054 d444 a820 0595 040b 8166 e084 a62d 1bff c05a 839b d9ab \
     77ad 94e7 821d d7f2 e6c7 b335 dfdf cd5b 3960 d5af 2708 7f36 72c1 ab27 0fb5 291f \
     9587 3160 65c0 03ed 4ee5 b106 3d50 07",
];

fn decoder(max: usize) -> Decoder {
    let mut d = Decoder::new(Limits {
        max_table_size: max.max(4096),
        ..Limits::default()
    });
    if max != 4096 {
        d.set_max_table_size(max).unwrap();
    }
    d
}

fn sequence(
    hexes: &[&str; 3],
    lists: [&[(&str, &str)]; 3],
    sizes: [usize; 3],
    max: usize,
    h: Huffman,
) {
    // Both ends start at 4096; the RFC's responses use 256, so the first
    // block opens with the size update that says so (RFC 7541 4.2).
    let mut d = decoder(max);
    let mut e = Encoder::new(h);
    e.set_max_table_size(max);
    for k in 0..3 {
        let mut bytes = hex(hexes[k]);
        if k == 0 && max != 4096 {
            bytes = [size_update(max), bytes].concat();
        }
        assert_eq!(
            fields(&mut d, &bytes).unwrap(),
            pairs(lists[k]),
            "decode {k}"
        );
        assert_eq!(d.table_size(), sizes[k], "table size after {k}");
        assert_eq!(enc(&mut e, lists[k], Indexing::Add), bytes, "encode {k}");
    }
}

#[test]
fn c2_representations() {
    // C.2.1 literal with indexing, new name.
    let b = hex("400a 6375 7374 6f6d 2d6b 6579 0d63 7573 746f 6d2d 6865 6164 6572");
    let mut d = decoder(4096);
    let l = [("custom-key", "custom-header")];
    assert_eq!(fields(&mut d, &b).unwrap(), pairs(&l));
    assert_eq!((d.table_len(), d.table_size()), (1, 55));
    let mut e = Encoder::new(Huffman::Never);
    assert_eq!(enc(&mut e, &l, Indexing::Add), b);
    // C.2.2 literal without indexing, indexed name.
    let b = hex("040c 2f73 616d 706c 652f 7061 7468");
    let mut d = decoder(4096);
    let l = [(":path", "/sample/path")];
    assert_eq!(fields(&mut d, &b).unwrap(), pairs(&l));
    assert_eq!(d.table_len(), 0);
    let mut e = Encoder::new(Huffman::Never);
    assert_eq!(enc(&mut e, &l, Indexing::Without), b);
    // C.2.3 literal never indexed, and the flag reaches the caller.
    let b = hex("1008 7061 7373 776f 7264 0673 6563 7265 74");
    let mut d = decoder(4096);
    let mut seen = vec![];
    d.decode(&b, |f| {
        seen.push((f.name.to_vec(), f.value.to_vec(), f.never_indexed))
    })
    .unwrap();
    assert_eq!(seen, vec![(b"password".to_vec(), b"secret".to_vec(), true)]);
    assert_eq!(d.table_len(), 0);
    let mut e = Encoder::new(Huffman::Never);
    assert_eq!(enc(&mut e, &[("password", "secret")], Indexing::Never), b);
    // C.2.4 indexed.
    let mut d = decoder(4096);
    assert_eq!(
        fields(&mut d, &[0x82]).unwrap(),
        pairs(&[(":method", "GET")])
    );
    let mut e = Encoder::new(Huffman::Never);
    assert_eq!(enc(&mut e, &[(":method", "GET")], Indexing::Add), [0x82]);
}

#[test]
fn c3_requests_without_huffman() {
    let lists = [REQ1, REQ2, REQ3];
    sequence(&C3, lists, [57, 110, 164], 4096, Huffman::Never);
}

#[test]
fn c4_requests_with_huffman() {
    let lists = [REQ1, REQ2, REQ3];
    sequence(&C4, lists, [57, 110, 164], 4096, Huffman::Always);
}

#[test]
fn c5_responses_without_huffman() {
    let lists = [RES1, RES2, RES3];
    sequence(&C5, lists, [222, 222, 215], 256, Huffman::Never);
}

#[test]
fn c6_responses_with_huffman() {
    let lists = [RES1, RES2, RES3];
    sequence(&C6, lists, [222, 222, 215], 256, Huffman::Always);
}

#[test]
fn c1_integers_on_a_five_bit_prefix() {
    // A size update is `001` and a 5-bit prefix, so it reads an integer back
    // exactly: the decoder accepts it when its limit is that value and refuses
    // it when its limit is one less. (C.1.3's 8-bit prefix is not used by any
    // representation; strings use 7 and indices 7 or 6 or 4, tested below.)
    let vectors: [(u32, &[u8]); 8] = [
        (10, &[0x2A]),
        (30, &[0x3E]),
        (31, &[0x3F, 0x00]),
        (32, &[0x3F, 0x01]),
        (158, &[0x3F, 0x7F]),
        (159, &[0x3F, 0x80, 0x01]),
        (1337, &[0x3F, 0x9A, 0x0A]),
        (u32::MAX, &[0x3F, 0xE0, 0xFF, 0xFF, 0xFF, 0x0F]),
    ];
    for (v, bytes) in vectors {
        // A decoder whose limit is n takes the update, one whose limit is
        // n-1 refuses it.
        let at = |n: usize| {
            let mut d = Decoder::new(Limits {
                max_table_size: u32::MAX as usize,
                ..Limits::default()
            });
            d.set_max_table_size(n).unwrap();
            d
        };
        assert!(at(v as usize).decode(bytes, |_| {}).is_ok(), "{v}");
        assert_eq!(
            at(v as usize - 1).decode(bytes, |_| {}),
            Err(kaih2::Error::SizeUpdateTooLarge),
            "{v}"
        );
        // And the encoder writes the same octets (up to its own cap, which is
        // the starting size: no update then).
        if v < 4096 {
            let mut e = Encoder::new(Huffman::Never);
            e.set_max_table_size(v as usize);
            assert_eq!(enc(&mut e, &[], Indexing::Add), bytes, "{v}");
        }
    }
    // The index prefix is 7 bits: 127 is 7F 00, 128 is 7F 01 (and past the
    // table, so refused by name).
    let mut d = decoder(4096);
    assert_eq!(
        d.decode(&[0xFF, 0x00], |_| {}),
        Err(kaih2::Error::InvalidIndex)
    );
}

#[test]
fn huffman_round_trips_and_matches_the_rfc() {
    // www.example.com is f1e3 c2e5 f23a 6ba0 ab90 f4ff (C.4.1).
    let mut out = vec![];
    huff::encode(b"www.example.com", &mut out);
    assert_eq!(out, hex("f1e3 c2e5 f23a 6ba0 ab90 f4ff"));
    assert_eq!(huff::encoded_len(b"www.example.com"), 12);
    let (mut back, mut w) = (vec![], 0);
    huff::decode(&out, &mut back, 100, &mut w).unwrap();
    assert_eq!(back, b"www.example.com");
    assert_eq!(w, 96);
    // Every octet, singly and all together.
    let all: Vec<u8> = (0..=255).collect();
    for s in all.iter().map(|b| vec![*b]).chain([all.clone(), vec![]]) {
        let mut e = vec![];
        huff::encode(&s, &mut e);
        assert_eq!(e.len(), huff::encoded_len(&s));
        huff::decode(&e, &mut back, 1000, &mut w).unwrap();
        assert_eq!(back, s);
    }
}

#[test]
fn the_tree_is_complete_and_the_code_is_prefix_free() {
    // Decoding every pair of octets round-trips only if no code is a prefix of
    // another; the Kraft sum is checked where the table was made.
    let mut w = 0;
    let mut back = vec![];
    for a in 0..=255u8 {
        for b in [0u8, b'a', 0x7F, 0xFF] {
            let mut e = vec![];
            huff::encode(&[a, b], &mut e);
            huff::decode(&e, &mut back, 8, &mut w).unwrap();
            assert_eq!(back, [a, b]);
        }
    }
}

#[test]
fn a_size_update_shrinks_the_table_and_the_encoder_tells_the_peer() {
    let mut e = Encoder::new(Huffman::Never);
    let mut d = decoder(4096);
    let b = enc(&mut e, &[("a", "1"), ("b", "2")], Indexing::Add);
    d.decode(&b, |_| {}).unwrap();
    assert_eq!(d.table_len(), 2);
    // Down to 40 then up to 100 before the next block: both are sent, the
    // smaller first (RFC 7541 4.2), and the 34-octet entry that fits stays.
    e.set_max_table_size(40);
    e.set_max_table_size(100);
    assert_eq!(e.table_len(), 1);
    let b = enc(&mut e, &[("a", "1")], Indexing::Add);
    assert_eq!(b[..4], [0x3F, 0x09, 0x3F, 0x45]);
    assert_eq!(fields(&mut d, &b).unwrap(), pairs(&[("a", "1")]));
    assert_eq!((d.table_len(), d.table_size()), (2, 68));
    // Both ends agree on the indices afterwards.
    let b = enc(&mut e, &[("a", "1"), ("b", "2")], Indexing::Add);
    assert_eq!(b, [0xBE, 0xBF]);
    assert_eq!(
        fields(&mut d, &b).unwrap(),
        pairs(&[("a", "1"), ("b", "2")])
    );
}

#[test]
fn a_literal_name_index_reaches_each_prefix_width() {
    // 6-bit prefix (indexing), 4-bit (without, never): names past 14 and 62
    // need continuation octets. Static names go to 61, so use the dynamic
    // table: add 70 entries, then name the oldest by index.
    let mut d = Decoder::new(Limits::default());
    let mut e = Encoder::new(Huffman::Never);
    let names: Vec<String> = (0..70).map(|i| format!("n{i:02}")).collect();
    let owned: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), "v")).collect();
    let b = enc(&mut e, &owned, Indexing::Add);
    assert_eq!(fields(&mut d, &b).unwrap(), pairs(&owned));
    for how in [Indexing::Add, Indexing::Without, Indexing::Never] {
        let l = [("n00", "other")];
        let b = enc(&mut e, &l, how);
        assert_eq!(fields(&mut d, &b).unwrap(), pairs(&l), "{how:?}");
    }
}
