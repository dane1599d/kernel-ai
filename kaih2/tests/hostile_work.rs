//! The HPACK bomb, work bounds, and mutated blocks. Work is counted in steps,
//! never time.

mod common;
use common::*;
use kaih2::{Decoder, Encoder, Error, Huffman, Indexing, Limits};

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn bytes(seed: &mut u64, max: u64) -> Vec<u8> {
    let len = rng(seed) % max;
    (0..len).map(|_| rng(seed) as u8).collect()
}

/// A decoder holding one entry with a 4000-octet value (4036 in the table),
/// reachable as index 62.
fn loaded(l: Limits) -> Decoder {
    let mut d = Decoder::new(l);
    let mut b = vec![0x40, 1, b'a', 0x7F, 0xA1, 0x1E]; // 127 + 0xFA1... = 4000
    b.extend_from_slice(&[b'v'; 4000]);
    d.decode(&b, |_| {}).unwrap();
    assert_eq!(d.table_size(), 4000 + 1 + 32);
    d
}

#[test]
fn the_hpack_bomb_is_stopped_by_the_header_list_cap() {
    // A megabyte of one-octet references to a 4 KiB entry would be 4 GiB of
    // fields. The cap stops it after a handful, at a handful of steps.
    let l = Limits::default();
    let mut d = loaded(l);
    let before = d.work();
    let bomb = vec![0xBE; 1 << 20];
    let mut seen = 0usize;
    assert_eq!(
        d.decode(&bomb, |_| seen += 1),
        Err(Error::HeaderListTooLarge)
    );
    let per = 4000 + 1 + 32;
    assert_eq!(seen, l.max_header_list / per);
    assert!(seen > 0);
    assert_eq!(
        d.work() - before,
        seen as u64 + 1,
        "one step per octet read"
    );
}

#[test]
fn the_same_bomb_through_a_literal_name_is_stopped_before_it_is_copied() {
    // Literal with indexing whose name is the 4 KiB newest entry: each copies
    // the name and puts a new 4 KiB entry in. The list cap charges the name
    // before the copy, so the copies stop with the cap.
    let l = Limits::default();
    let mut d = Decoder::new(l);
    let mut b = vec![0x40, 0x7F, 0xA1, 0x1E];
    b.extend_from_slice(&[b'n'; 4000]);
    b.push(0); // an empty value
    d.decode(&b, |_| {}).unwrap();
    let before = d.work();
    let bomb: Vec<u8> = [0x7E, 0x00].iter().copied().cycle().take(1 << 20).collect();
    let mut seen = 0usize;
    assert_eq!(
        d.decode(&bomb, |_| seen += 1),
        Err(Error::HeaderListTooLarge)
    );
    assert_eq!(seen, l.max_header_list / (4000 + 32));
    let steps = d.work() - before;
    assert!(
        steps <= 3 * (l.max_header_list as u64 + 4100),
        "{steps} steps for a bomb that was refused"
    );
}

#[test]
fn work_is_one_step_per_octet_for_indexed_fields() {
    let mut d = Decoder::new(Limits {
        max_header_list: usize::MAX,
        ..Limits::default()
    });
    let block = vec![0x82; 100_000];
    d.decode(&block, |_| {}).unwrap();
    assert_eq!(d.work(), 100_000);
    // Doubling the input doubles the work.
    let mut d = Decoder::new(Limits {
        max_header_list: usize::MAX,
        ..Limits::default()
    });
    d.decode(&vec![0x82; 200_000], |_| {}).unwrap();
    assert_eq!(d.work(), 200_000);
}

#[test]
fn work_is_bounded_by_the_block_and_what_it_lists() {
    // Blocks an encoder writes for random fields: the work stays within ten
    // steps an octet (a read, eight Huffman bits, a copy) plus two a listed
    // octet (a name copied from the table and into it).
    let mut seed = 0x1234_5678_9ABC_DEF1u64;
    let mut e = Encoder::new(Huffman::Smaller);
    let mut d = Decoder::new(Limits::default());
    for round in 0..300 {
        let n = 1 + rng(&mut seed) % 12;
        let mut owned = vec![];
        for _ in 0..n {
            let name = if rng(&mut seed).is_multiple_of(3) {
                b"x-common".to_vec()
            } else {
                bytes(&mut seed, 40)
            };
            let value = bytes(&mut seed, 200);
            let how =
                [Indexing::Add, Indexing::Without, Indexing::Never][(rng(&mut seed) % 3) as usize];
            owned.push((name, value, how));
        }
        let mut block = vec![];
        e.encode(
            owned.iter().map(|(n, v, h)| (&n[..], &v[..], *h)),
            &mut block,
        );
        let before = d.work();
        let mut listed = 0usize;
        let mut got = vec![];
        d.decode(&block, |f| {
            listed += f.name.len() + f.value.len();
            got.push((f.name.to_vec(), f.value.to_vec()));
        })
        .unwrap();
        let want: Vec<Pair> = owned
            .iter()
            .map(|(n, v, _)| (n.clone(), v.clone()))
            .collect();
        assert_eq!(got, want, "round {round}");
        let steps = d.work() - before;
        assert!(
            steps <= 10 * block.len() as u64 + 2 * listed as u64,
            "round {round}: {steps} steps, {} octets, {listed} listed",
            block.len()
        );
        assert_eq!(e.table_len(), d.table_len(), "tables diverged at {round}");
    }
}

#[test]
fn huffman_costs_one_step_a_bit() {
    let mut out = vec![];
    kaih2::huff::encode(&[b'a'; 1000], &mut out);
    let mut w = 0;
    let mut back = vec![];
    kaih2::huff::decode(&out, &mut back, 2000, &mut w).unwrap();
    assert_eq!(w, 8 * out.len() as u64);
    // A string of the shortest codes expands by 8/5 at most, so the decoded
    // octets never pass the cap by much: the cap stops it at the first octet
    // past.
    let big = vec![0u8; 4000]; // 32000 bits of '0': 6400 octets
    let mut w = 0;
    assert_eq!(
        kaih2::huff::decode(&big, &mut back, 100, &mut w),
        Err(Error::StringTooLong)
    );
    assert_eq!(back.len(), 100);
    assert_eq!(w, 5 * 101, "stopped at the first symbol past the cap");
}

#[test]
fn every_prefix_and_every_mutation_of_valid_blocks_ends_in_ok_or_an_error() {
    let blocks: Vec<Vec<u8>> = [
        "8286 8441 0f77 7777 2e65 7861 6d70 6c65 2e63 6f6d",
        "8286 84be 5886 a8eb 1064 9cbf",
        "8287 85bf 4088 25a8 49e9 5ba9 7d7f 8925 a849 e95b b8e8 b4bf",
        "4882 6402 5885 aec3 771a 4b61 96d0 7abe 9410 54d4 44a8 2005 9504 0b81 66e0 82a6 \
         2d1b ff6e 919d 29ad 1718 63c7 8f0b 97c8 e9ae 82ae 43d3",
        "3f9a 0a00 0a63 7573 746f 6d2d 6b65 7906 7365 6372 6574",
    ]
    .iter()
    .map(|h| hex(h))
    .collect();
    let mut seed = 0xDEAD_BEEF_CAFE_F00Du64;
    let l = Limits {
        max_string: 64,
        max_header_list: 512,
        max_table_size: 4096,
    };
    for b in &blocks {
        // Each strict prefix: a cut inside a field is Truncated (or a padding
        // error of a cut Huffman string is impossible: lengths are checked
        // first); a cut between fields is a good shorter block.
        for n in 0..b.len() {
            let r = Decoder::new(l).decode(&b[..n], |_| {});
            // (Some blocks name an entry an earlier block made: a fresh decoder
            // has none.)
            assert!(
                matches!(r, Ok(()) | Err(Error::Truncated | Error::InvalidIndex)),
                "prefix {n}: {r:?}"
            );
        }
        // Flip, insert and drop octets, with the decoder reused across blocks
        // (a failed one is then Broken) and fresh.
        let mut reused = Decoder::new(l);
        for _ in 0..3000 {
            let mut m = b.clone();
            for _ in 0..1 + rng(&mut seed) % 4 {
                let i = (rng(&mut seed) % m.len() as u64) as usize;
                match rng(&mut seed) % 4 {
                    0 => m[i] ^= 1 << (rng(&mut seed) % 8),
                    1 => m[i] = rng(&mut seed) as u8,
                    2 => m.insert(i, rng(&mut seed) as u8),
                    _ if m.len() > 1 => {
                        m.remove(i);
                    }
                    _ => {}
                }
            }
            let mut fresh = Decoder::new(l);
            let r = fresh.decode(&m, |_| {});
            // The work is bounded by the input, whatever it says.
            assert!(
                fresh.work() <= 10 * m.len() as u64 + 2 * 512 + 64,
                "{} steps for {} octets: {r:?}",
                fresh.work(),
                m.len()
            );
            if r.is_ok() {
                assert!(fresh.table_size() <= 4096);
            }
            let _ = reused.decode(&m, |_| {});
        }
    }
    // Pure noise, at every length to 64.
    for len in 0..64 {
        for _ in 0..500 {
            let m: Vec<u8> = (0..len).map(|_| rng(&mut seed) as u8).collect();
            let mut d = Decoder::new(l);
            let _ = d.decode(&m, |_| {});
            assert!(d.work() <= 10 * len as u64 + 2 * 512 + 64);
        }
    }
}

#[test]
fn encoder_and_decoder_tables_stay_equal_under_size_changes() {
    let mut seed = 99u64;
    // Both start at 4096; the peer's setting of 512 is applied on both ends.
    let mut e = Encoder::new(Huffman::Smaller);
    let mut d = Decoder::new(Limits::default());
    e.set_max_table_size(512);
    d.set_max_table_size(512).unwrap();
    for round in 0..400 {
        if rng(&mut seed).is_multiple_of(5) {
            let n = (rng(&mut seed) % 600) as usize;
            // The decoder's allowed size follows the setting, and the
            // encoder's update at the next block tells it the table's.
            e.set_max_table_size(n);
            d.set_max_table_size(n).unwrap();
        }
        let n = 1 + rng(&mut seed) % 6;
        let owned: Vec<(Vec<u8>, Vec<u8>, Indexing)> = (0..n)
            .map(|_| {
                let name = format!("h{}", rng(&mut seed) % 20).into_bytes();
                let value = format!("v{}", rng(&mut seed) % 50).into_bytes();
                (name, value, Indexing::Add)
            })
            .collect();
        let mut block = vec![];
        e.encode(
            owned.iter().map(|(n, v, h)| (&n[..], &v[..], *h)),
            &mut block,
        );
        let got = fields(&mut d, &block).unwrap();
        let want: Vec<Pair> = owned
            .iter()
            .map(|(n, v, _)| (n.clone(), v.clone()))
            .collect();
        assert_eq!(got, want, "round {round}");
        assert_eq!(e.table_len(), d.table_len(), "round {round}");
    }
}
