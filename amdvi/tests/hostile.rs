//! The `amdvi_events` fuzz target's body (`amdvi/tests/hostile/harness.rs`)
//! over its samples and mutations of them, and over every head and tail
//! pointer of a small ring. Its samples also seed the target's corpus.

#[path = "../../testkit/hostile.rs"]
mod hostile;

#[path = "hostile/harness.rs"]
mod harness;

#[test]
fn the_fuzz_target_returns_for_hostile_inputs() {
    for (n, (_, input)) in harness::seeds().into_iter().enumerate() {
        harness::amdvi_events(&input);
        hostile::truncations(&input[..input.len().min(400)], |_, cut| {
            harness::amdvi_events(cut)
        });
        hostile::fuzz(&input, 0xA3D5_0000 + n as u64, 2_000, harness::amdvi_events);
    }
}

#[test]
fn every_head_and_tail_of_the_smallest_log() {
    let (_, sample) = harness::seeds().swap_remove(0);
    for head in (0..0x1100u64)
        .step_by(16)
        .chain([0x7_fff0, 0x8_0000, u64::MAX])
    {
        for tail in (0..0x1100u64).step_by(16 * 5).chain([0x7_fff0, u64::MAX]) {
            let mut input = sample.clone();
            input[0..8].copy_from_slice(&head.to_le_bytes());
            input[8..16].copy_from_slice(&tail.to_le_bytes());
            harness::amdvi_events(&input);
        }
    }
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
