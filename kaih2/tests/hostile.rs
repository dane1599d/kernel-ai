//! Hostile blocks: every failure is the RFC's named error, never a panic, and
//! a failed decoder refuses what comes after.

mod common;
use common::*;
use kaih2::{Decoder, Error, Limits, huff};

fn dec() -> Decoder {
    Decoder::new(Limits::default())
}

fn run(block: &[u8]) -> Result<(), Error> {
    dec().decode(block, |_| {})
}

/// A decoder whose limit is `n` (set as the peer acknowledges it), before the
/// peer's size update.
fn raw(n: usize) -> Decoder {
    let mut d = Decoder::new(Limits {
        max_table_size: n,
        ..Limits::default()
    });
    d.set_max_table_size(n).unwrap();
    d
}

/// The same, after the peer's update.
fn capped(n: usize) -> Decoder {
    let mut d = raw(n);
    d.decode(&size_update(n), |_| {}).unwrap();
    d
}

fn lim(f: impl FnOnce(&mut Limits)) -> Decoder {
    let mut l = Limits::default();
    f(&mut l);
    Decoder::new(l)
}

#[test]
fn an_integer_that_overflows_is_refused_wherever_it_is_read() {
    // 32 bits is the most. 2^32 itself is 31 + 0xFFFFFFE1 on a 5-bit prefix.
    assert_eq!(
        run(&[0x3F, 0xE1, 0xFF, 0xFF, 0xFF, 0x0F]),
        Err(Error::IntegerOverflow)
    );
    // Whatever the prefix, a fifth octet that carries 35 bits is too much.
    let past = [0xFF, 0xFF, 0xFF, 0xFF, 0x7F];
    for lead in [0x3Fu8, 0x7F, 0xFF, 0x0F, 0x1F] {
        let mut b = vec![lead];
        b.extend_from_slice(&past);
        assert_eq!(run(&b), Err(Error::IntegerOverflow), "lead {lead:#x}");
    }
    // A string length (7-bit prefix) and a name index.
    assert_eq!(
        run(&[0x40, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]),
        Err(Error::IntegerOverflow)
    );
    assert_eq!(
        run(&[0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x7F]),
        Err(Error::IntegerOverflow)
    );
    // More than five continuation octets is refused even if every one is zero
    // (an endless run of 0x80 would otherwise be read for ever).
    let mut zeros = vec![0x3F];
    zeros.extend(std::iter::repeat_n(0x80, 6));
    zeros.push(0x00);
    assert_eq!(run(&zeros), Err(Error::IntegerOverflow));
    let mut endless = vec![0x3F];
    endless.extend(std::iter::repeat_n(0x80, 1 << 20));
    let mut d = dec();
    assert_eq!(d.decode(&endless, |_| {}), Err(Error::IntegerOverflow));
    assert!(d.work() < 10, "{} steps for an endless integer", d.work());
}

#[test]
fn an_integer_cut_short_is_truncated() {
    assert_eq!(run(&[0x3F]), Err(Error::Truncated));
    assert_eq!(run(&[0x3F, 0x80]), Err(Error::Truncated));
    assert_eq!(run(&[0xFF]), Err(Error::Truncated));
    assert_eq!(run(&[0xFF, 0xFF, 0xFF]), Err(Error::Truncated));
    assert_eq!(run(&[0x40]), Err(Error::Truncated)); // a name, then nothing
    assert_eq!(run(&[0x40, 0x7F]), Err(Error::Truncated)); // a length cut off
    assert_eq!(run(&[0x44]), Err(Error::Truncated)); // a value, then nothing
}

#[test]
fn a_string_length_past_the_input_is_truncated() {
    // Name and value, raw and Huffman, with lengths from one too many to 2^32-1.
    for len in [1u8, 5, 100, 127] {
        for flag in [0x00u8, 0x80] {
            let mut b = vec![0x40, flag | len];
            b.extend(std::iter::repeat_n(b'a', len as usize - 1));
            assert_eq!(run(&b), Err(Error::Truncated), "name {len} {flag:#x}");
            // The value of an indexed name.
            let mut b = vec![0x41, flag | len];
            b.extend(std::iter::repeat_n(b'a', len as usize - 1));
            assert_eq!(run(&b), Err(Error::Truncated), "value {len} {flag:#x}");
        }
    }
    // A huge length: the limit does not matter, the input is shorter.
    let b = [0x41, 0x7F, 0xFF, 0xFF, 0xFF, 0xFF, 0x07, b'a', b'b'];
    assert_eq!(run(&b), Err(Error::Truncated));
    let b = [0x41, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x07, b'a', b'b'];
    assert_eq!(run(&b), Err(Error::Truncated));
}

#[test]
fn a_string_over_the_cap_is_refused_before_it_is_read_or_decoded() {
    // Within the block, but past max_string.
    let mut d = lim(|l| l.max_string = 10);
    let mut b = vec![0x41, 11];
    b.extend_from_slice(&[b'a'; 11]);
    assert_eq!(d.decode(&b, |_| {}), Err(Error::StringTooLong));
    // Ten is fine.
    let mut d = lim(|l| l.max_string = 10);
    let mut b = vec![0x41, 10];
    b.extend_from_slice(&[b'a'; 10]);
    assert!(d.decode(&b, |_| {}).is_ok());
    // A Huffman string that is short on the wire and long decoded: eight
    // octets of the five-bit code for '0' (all zero bits) are 64 / 5 = 12
    // symbols.
    let mut d = lim(|l| l.max_string = 10);
    let mut b = vec![0x41, 0x80 | 8];
    b.extend_from_slice(&[0u8; 8]);
    assert_eq!(d.decode(&b, |_| {}), Err(Error::StringTooLong));
    let mut d = lim(|l| l.max_string = 12);
    let mut b2 = vec![0x41, 0x80 | 8];
    b2.extend_from_slice(&[0u8; 8]);
    // 64 bits: twelve '0's and four bits of padding that are not ones.
    assert_eq!(d.decode(&b2, |_| {}), Err(Error::HuffmanPaddingNotOnes));
    // A name over the cap as well.
    let mut d = lim(|l| l.max_string = 3);
    assert_eq!(
        d.decode(&[0x40, 4, b'a', b'b', b'c', b'd', 0], |_| {}),
        Err(Error::StringTooLong)
    );
}

#[test]
fn huffman_padding_is_checked() {
    let mut w = 0;
    let mut out = vec![];
    // 'a' is the five bits 00011; padding 111 is right.
    assert!(huff::decode(&[0x1F], &mut out, 10, &mut w).is_ok());
    assert_eq!(out, b"a");
    // Padding of a whole octet, or of eight bits after a complete symbol.
    assert_eq!(
        huff::decode(&[0x1F, 0xFF], &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingTooLong)
    );
    assert_eq!(
        huff::decode(&[0xFF], &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingTooLong)
    );
    // Padding that is not ones: 00011 000.
    assert_eq!(
        huff::decode(&[0x18], &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingNotOnes)
    );
    assert_eq!(
        huff::decode(&[0x1E], &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingNotOnes)
    );
    // Seven bits of padding is the most allowed: five 5-bit symbols are 25
    // bits, which leave seven.
    let mut e = vec![];
    huff::encode(b"aaaaa", &mut e);
    assert_eq!(e.len(), 4);
    assert_eq!(e[3] & 0x7F, 0x7F);
    assert!(huff::decode(&e, &mut out, 10, &mut w).is_ok());
    assert_eq!(out, b"aaaaa");
    // Eight bits of padding, as one more all-ones octet.
    e.push(0xFF);
    assert_eq!(
        huff::decode(&e, &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingTooLong)
    );
    // Padding that is a code prefix that is not EOS's: 0 then ones.
    assert_eq!(
        huff::decode(&[0x1D], &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingNotOnes)
    );
    // Through a block, so the error is the decoder's.
    assert_eq!(run(&[0x41, 0x81, 0x18]), Err(Error::HuffmanPaddingNotOnes));
    assert_eq!(
        run(&[0x41, 0x82, 0x1F, 0xFF]),
        Err(Error::HuffmanPaddingTooLong)
    );
}

#[test]
fn eos_inside_a_string_is_refused() {
    let mut w = 0;
    let mut out = vec![];
    // Thirty ones are EOS; four octets of ones hold it.
    assert_eq!(
        huff::decode(&[0xFF; 4], &mut out, 10, &mut w),
        Err(Error::HuffmanEos)
    );
    // After a symbol, and with trailing bits.
    assert_eq!(
        huff::decode(&[0x1F, 0xFF, 0xFF, 0xFF, 0xFF], &mut out, 10, &mut w),
        Err(Error::HuffmanEos)
    );
    assert_eq!(
        huff::decode(&[0xFF; 8], &mut out, 10, &mut w),
        Err(Error::HuffmanEos)
    );
    assert_eq!(
        run(&[0x41, 0x84, 0xFF, 0xFF, 0xFF, 0xFF]),
        Err(Error::HuffmanEos)
    );
    // Twenty-four ones are only padding that is too long.
    assert_eq!(
        huff::decode(&[0xFF, 0xFF, 0xFF], &mut out, 10, &mut w),
        Err(Error::HuffmanPaddingTooLong)
    );
}

#[test]
fn a_size_update_over_the_limit_is_refused() {
    // Both ends start at 4096 (RFC 9113 4.3.1), whatever limits say.
    assert!(dec().decode(&size_update(4096), |_| {}).is_ok());
    assert_eq!(
        dec().decode(&size_update(4097), |_| {}),
        Err(Error::SizeUpdateTooLarge)
    );
    let mut d = Decoder::new(Limits {
        max_table_size: 0,
        ..Limits::default()
    });
    assert!(d.decode(&size_update(4096), |_| {}).is_ok());
    // After set_max_table_size it is the new limit, not the old.
    assert_eq!(
        raw(100).decode(&size_update(101), |_| {}),
        Err(Error::SizeUpdateTooLarge)
    );
    assert!(raw(100).decode(&size_update(100), |_| {}).is_ok());
    let mut d = raw(100);
    d.set_max_table_size(50).unwrap();
    assert_eq!(
        d.decode(&size_update(52), |_| {}),
        Err(Error::SizeUpdateTooLarge)
    );
    let mut d = raw(100);
    d.set_max_table_size(50).unwrap();
    assert!(d.decode(&size_update(50), |_| {}).is_ok());
    // A setting above the ceiling is refused at once.
    assert_eq!(
        raw(100).set_max_table_size(101),
        Err(Error::SizeUpdateTooLarge)
    );
    // The largest value, against the smallest limit.
    assert_eq!(
        raw(0).decode(&[0x3F, 0xE0, 0xFF, 0xFF, 0xFF, 0x0F], |_| {}),
        Err(Error::SizeUpdateTooLarge)
    );
}

#[test]
fn after_a_shrink_the_next_block_must_open_with_a_size_update() {
    // nghttp2's rule: the peer has had our SETTINGS acknowledged, so its next
    // block must say the table is now at most what we allowed.
    let field = [0x82];
    let mut d = raw(512);
    assert_eq!(d.decode(&field, |_| {}), Err(Error::MissingSizeUpdate));
    assert_eq!(d.decode(&field, |_| {}), Err(Error::Broken));
    let mut d = raw(512);
    assert!(
        d.decode(&[&size_update(512)[..], &field].concat(), |_| {})
            .is_ok()
    );
    // Smaller than allowed is fine; larger is not.
    let mut d = raw(512);
    assert!(
        d.decode(&[&size_update(100)[..], &field].concat(), |_| {})
            .is_ok()
    );
    let mut d = raw(512);
    assert_eq!(
        d.decode(&[&size_update(600)[..], &field].concat(), |_| {}),
        Err(Error::SizeUpdateTooLarge)
    );
    // An empty block does not satisfy it, and does not fail: the next one must.
    let mut d = raw(512);
    assert!(d.decode(&[], |_| {}).is_ok());
    assert_eq!(d.decode(&field, |_| {}), Err(Error::MissingSizeUpdate));
    // Once met, later blocks need none.
    let mut d = capped(512);
    assert!(d.decode(&field, |_| {}).is_ok());
    assert!(d.decode(&field, |_| {}).is_ok());
    // Growing needs none, and neither does a setting that is no smaller than
    // the table.
    let mut d = Decoder::new(Limits {
        max_table_size: 8192,
        ..Limits::default()
    });
    d.set_max_table_size(8192).unwrap();
    assert!(d.decode(&field, |_| {}).is_ok());
    let mut d = dec();
    d.set_max_table_size(4096).unwrap();
    assert!(d.decode(&field, |_| {}).is_ok());
    // A block sent before the setting took hold may use the old table: the
    // starting 4096 holds an entry until the shrink drops it.
    let mut d = dec();
    d.decode(&[0x40, 1, b'a', 1, b'b'], |_| {}).unwrap();
    d.set_max_table_size(10).unwrap();
    assert_eq!(d.table_len(), 0);
}

#[test]
fn only_our_own_limits_are_not_malformed_input() {
    for e in [Error::StringTooLong, Error::HeaderListTooLarge] {
        assert!(e.is_own_limit());
    }
    for e in [
        Error::Truncated,
        Error::IntegerOverflow,
        Error::HuffmanEos,
        Error::InvalidIndex,
        Error::SizeUpdateTooLarge,
        Error::SizeUpdateNotFirst,
        Error::MissingSizeUpdate,
        Error::Broken,
    ] {
        assert!(!e.is_own_limit(), "{e:?}");
    }
}

#[test]
fn a_size_update_after_a_field_is_refused() {
    for block in [
        &[0x82, 0x20][..],
        &[0x82, 0x3F, 0x01][..],
        &[0x40, 1, b'a', 1, b'b', 0x20][..],
        &[0x00, 1, b'a', 1, b'b', 0x20][..],
        &[0x10, 1, b'a', 1, b'b', 0x20][..],
    ] {
        assert_eq!(run(block), Err(Error::SizeUpdateNotFirst), "{block:02x?}");
    }
    // Several at the start are fine.
    assert!(run(&[0x20, 0x3F, 0x01, 0x20, 0x82]).is_ok());
    // And a new block may open with one again.
    let mut d = dec();
    assert!(d.decode(&[0x82, 0x82], |_| {}).is_ok());
    assert!(d.decode(&[0x20, 0x82], |_| {}).is_ok());
}

#[test]
fn an_index_past_the_table_is_refused() {
    assert_eq!(run(&[0x80]), Err(Error::InvalidIndex)); // 0
    assert_eq!(run(&[0xBE]), Err(Error::InvalidIndex)); // 62, table empty
    assert_eq!(run(&[0xFF, 0xFF, 0xFF, 0x7F]), Err(Error::InvalidIndex));
    assert_eq!(run(&[0x7E, 1, b'v']), Err(Error::InvalidIndex)); // name 62
    assert_eq!(run(&[0x0F, 0x30, 1, b'v']), Err(Error::InvalidIndex)); // name 63
    assert_eq!(
        run(&[0x1F, 0xFF, 0xFF, 0x7F, 1, b'v']),
        Err(Error::InvalidIndex)
    );
    // 61 itself is fine (www-authenticate).
    assert!(run(&[0xBD]).is_ok());
    // One past the dynamic table after it holds one entry.
    let mut d = dec();
    d.decode(&[0x40, 1, b'a', 1, b'b'], |_| {}).unwrap();
    assert!(d.decode(&[0xBE], |_| {}).is_ok());
    assert_eq!(d.decode(&[0xBF], |_| {}), Err(Error::InvalidIndex));
}

#[test]
fn a_field_larger_than_the_table_empties_it_and_is_not_kept() {
    let mut d = capped(100);
    d.decode(&[0x40, 1, b'a', 1, b'b'], |_| {}).unwrap();
    assert_eq!(d.table_len(), 1);
    let mut b = vec![0x40, 1, b'c', 70];
    b.extend_from_slice(&[b'x'; 70]);
    let f = fields(&mut d, &b).unwrap();
    assert_eq!(f[0].0, b"c");
    assert_eq!((d.table_len(), d.table_size()), (0, 0));
    assert_eq!(d.decode(&[0xBE], |_| {}), Err(Error::InvalidIndex));
}

#[test]
fn a_name_that_the_insert_evicts_is_still_read_whole() {
    // The table holds one 37-octet entry; adding a 46-octet field that names
    // it evicts it. The name was copied first, so the field is intact.
    let mut d = capped(80);
    d.decode(&[0x40, 4, b'a', b'a', b'a', b'a', 1, b'x'], |_| {})
        .unwrap();
    let mut b = vec![0x7E, 10];
    b.extend_from_slice(&[b'y'; 10]);
    let f = fields(&mut d, &b).unwrap();
    assert_eq!(f, vec![(b"aaaa".to_vec(), vec![b'y'; 10])]);
    assert_eq!(d.table_len(), 1);
    let f = fields(&mut d, &[0xBE]).unwrap();
    assert_eq!(f[0].0, b"aaaa");
    assert_eq!(f[0].1, vec![b'y'; 10]);
}

#[test]
fn a_header_list_over_its_cap_is_refused() {
    // Each field counts name + value + 32.
    let one = [0x40, 1, b'a', 1, b'b'];
    let mut d = lim(|l| l.max_header_list = 34);
    assert!(d.decode(&one, |_| {}).is_ok());
    let mut d = lim(|l| l.max_header_list = 33);
    assert_eq!(d.decode(&one, |_| {}), Err(Error::HeaderListTooLarge));
    // Two fields past the sum.
    let two = [0x00, 1, b'a', 1, b'b', 0x00, 1, b'c', 1, b'd'];
    let mut d = lim(|l| l.max_header_list = 68);
    assert!(d.decode(&two, |_| {}).is_ok());
    let mut d = lim(|l| l.max_header_list = 67);
    let mut seen = 0;
    assert_eq!(
        d.decode(&two, |_| seen += 1),
        Err(Error::HeaderListTooLarge)
    );
    assert_eq!(seen, 1, "the first fits and is delivered");
    // An indexed static field: :method GET is 7 + 3 + 32.
    assert!(
        lim(|l| l.max_header_list = 42)
            .decode(&[0x82], |_| {})
            .is_ok()
    );
    assert_eq!(
        lim(|l| l.max_header_list = 41).decode(&[0x82], |_| {}),
        Err(Error::HeaderListTooLarge)
    );
    // A cap of zero refuses any field and accepts an empty block.
    assert_eq!(
        lim(|l| l.max_header_list = 0).decode(&[0x82], |_| {}),
        Err(Error::HeaderListTooLarge)
    );
    assert!(lim(|l| l.max_header_list = 0).decode(&[], |_| {}).is_ok());
    assert!(
        lim(|l| l.max_header_list = 0)
            .decode(&[0x20], |_| {})
            .is_ok()
    );
}

#[test]
fn an_error_leaves_the_decoder_refusing_every_later_block() {
    let mut d = dec();
    d.decode(&[0x40, 1, b'a', 1, b'b'], |_| {}).unwrap();
    assert_eq!(d.decode(&[0x80], |_| {}), Err(Error::InvalidIndex));
    assert_eq!(d.decode(&[0xBE], |_| {}), Err(Error::Broken));
    assert_eq!(d.decode(&[], |_| {}), Err(Error::Broken));
}

#[test]
fn zero_caps_are_refused_without_panics() {
    let mut d = Decoder::new(Limits {
        max_string: 0,
        max_header_list: 1000,
        max_table_size: 0,
    });
    assert!(d.decode(&[], |_| {}).is_ok());
    assert_eq!(
        d.decode(&[0x41, 1, b'a'], |_| {}),
        Err(Error::StringTooLong)
    );
    let mut d = Decoder::new(Limits {
        max_string: 0,
        max_header_list: 1000,
        max_table_size: 0,
    });
    d.set_max_table_size(0).unwrap();
    // Empty strings pass, and nothing is kept.
    assert!(d.decode(&[0x20, 0x40, 0, 0], |_| {}).is_ok());
    assert_eq!(d.table_len(), 0);
    assert!(d.decode(&[0x20], |_| {}).is_ok());
    assert!(d.set_max_table_size(0).is_ok());
}

#[test]
fn the_encoder_keeps_its_own_cap_whatever_the_peer_allows() {
    use kaih2::{ENCODER_TABLE_CAP, Encoder, Huffman, Indexing};
    // A peer allowing 2^32-1 changes nothing: no update, and the table stays
    // within 4096 however many fields go through it.
    let mut e = Encoder::new(Huffman::Never);
    e.set_max_table_size(u32::MAX as usize);
    let mut d = dec();
    let mut total = 0;
    for i in 0..2000 {
        let (n, v) = (format!("name-{i}"), format!("value-{i}"));
        let mut out = vec![];
        e.encode([(n.as_bytes(), v.as_bytes(), Indexing::Add)], &mut out);
        assert_eq!(out[0], 0x40, "no size update opens block {i}");
        d.decode(&out, |_| total += 1).unwrap();
        assert!(e.table_len() <= ENCODER_TABLE_CAP / 32);
        assert_eq!(e.table_len(), d.table_len());
    }
    assert_eq!(total, 2000);
    // A smaller setting is signalled; a larger one afterwards goes back to the
    // cap, again with the smaller first.
    let mut e = Encoder::new(Huffman::Never);
    e.set_max_table_size(0);
    e.set_max_table_size(1 << 30);
    let mut out = vec![];
    e.encode([(&b"a"[..], &b"b"[..], Indexing::Add)], &mut out);
    assert_eq!(out[..2], [0x20, 0x3F]);
    assert!(dec().decode(&out, |_| {}).is_ok());
    // The same setting again says nothing.
    let mut e = Encoder::new(Huffman::Never);
    e.set_max_table_size(4096);
    e.set_max_table_size(8192);
    let mut out = vec![];
    e.encode([(&b"a"[..], &b"b"[..], Indexing::Add)], &mut out);
    assert_eq!(out[0], 0x40);
}
