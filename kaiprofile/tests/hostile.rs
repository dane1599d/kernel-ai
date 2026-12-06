//! A hostile `kai-profile 1` text, as a user might write one or one comes back
//! from disk: cut, mutated or bent at every byte, it is read or refused, never a
//! panic, and what reads writes back byte for byte.

#[path = "../../fuzz/profile_harness.rs"]
mod harness;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use kaiprofile::parse;

const SAMPLE: &str = "kai-profile 1\nname gaming\napp notes class=normal mem=2048 gpu=0\nfocused class=normal mem=- gpu=0\ngroup builds members=build-*+indexer class=background mem=65536 gpu=0\nothers class=background mem=- gpu=0\n";

/// The harness's `kai_profile`, with its work held to the input's size.
fn read(bytes: &[u8]) {
    let ((), peak) = hostile::peak_alloc(|| harness::kai_profile(bytes));
    assert!(
        peak <= 16 * 1024 + 16 * bytes.len(),
        "{peak} bytes for {} bytes",
        bytes.len()
    );
}

#[test]
fn the_sample_reads() {
    assert_eq!(parse(SAMPLE).unwrap().lines.len(), 4);
}

#[test]
fn mutated_profiles_are_read_or_refused() {
    hostile::fuzz(SAMPLE.as_bytes(), 8, 30_000, read);
    hostile::truncations(SAMPLE.as_bytes(), |_, cut| read(cut));
}

/// Writes the `kai_profile` target's seeds to `$FUZZ_SEED_DIR/kai_profile/`: the
/// sample, and the built-in profiles' texts.
#[test]
#[ignore = "writes the fuzz corpus seeds; fuzz.yml runs it"]
fn write_fuzz_seeds() {
    let dir = std::env::var("FUZZ_SEED_DIR").expect("FUZZ_SEED_DIR names the corpus folder");
    let folder = std::path::Path::new(&dir).join("kai_profile");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("sample"), SAMPLE).unwrap();
    for (n, profile) in kaiprofile::builtin().iter().enumerate() {
        std::fs::write(folder.join(format!("builtin-{n}")), profile.text()).unwrap();
    }
}
