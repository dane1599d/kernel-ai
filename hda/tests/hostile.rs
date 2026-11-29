//! The `hda_codec` fuzz target's body (`hda/src/tests/harness.rs`) over its
//! samples and mutations of them, on the host: the bring-up and the graph
//! walks end in Ok or a named Err, the rings quiet after any Err and after the
//! teardown. Its samples also seed the target's corpus.

#[path = "../../testkit/hostile.rs"]
mod hostile;

#[path = "../src/tests/fake.rs"]
mod fake;
#[path = "../src/tests/harness.rs"]
mod harness;

#[test]
fn the_fuzz_target_returns_for_hostile_inputs() {
    for (n, (_, input)) in harness::seeds().into_iter().enumerate() {
        harness::hda_codec(&input);
        hostile::truncations(&input, |_, cut| _ = harness::hda_codec(cut));
        hostile::fuzz(&input, 0x4844_4100 + n as u64, 1_500, |b| {
            _ = harness::hda_codec(b)
        });
    }
}

#[test]
fn every_flag_and_seed_over_the_sample_codec() {
    let (_, sample) = harness::seeds().swap_remove(0);
    for flags in 0..16u8 {
        for seed in 1..=60u64 {
            let mut input = sample.clone();
            input[0] = flags;
            input[4..12].copy_from_slice(&(seed * 0x9E37_79B9).to_le_bytes());
            input[12..20].copy_from_slice(&(seed * 0x2545_F491).to_le_bytes());
            harness::hda_codec(&input);
        }
    }
}

#[test]
fn the_samples_reach_what_they_say() {
    let seeds = harness::seeds();
    assert!(harness::hda_codec(&seeds[0].1), "the duplex codec plays");
    assert!(!harness::hda_codec(&seeds[4].1), "a silent codec does not");
    assert!(
        !harness::hda_codec(&seeds[6].1),
        "a codec with no nodes does not"
    );
}

/// Writes [`harness::seeds`] to `$FUZZ_SEED_DIR/<target>/`, for
/// `.github/workflows/fuzz.yml` to run before libFuzzer.
#[test]
#[ignore = "writes the fuzz corpus seeds; fuzz.yml runs it"]
fn write_fuzz_seeds() {
    let dir = std::env::var("FUZZ_SEED_DIR").expect("FUZZ_SEED_DIR names the corpus folder");
    for (n, (target, bytes)) in harness::seeds().into_iter().enumerate() {
        let folder = std::path::Path::new(&dir).join(target);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("seed-{n}")), bytes).unwrap();
    }
}
