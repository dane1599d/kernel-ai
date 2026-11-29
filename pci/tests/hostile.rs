//! Hostile configuration spaces for the DEV_CFG filter (ADR 0007 sections 5
//! and 12): QEMU-shaped spaces with every pointer, length and ID field at every
//! extreme, loops and out-of-range pointers, seeded mutations and random
//! capability chains, and every offset and width of a write. Each is a verdict
//! and never a panic, and an allowed write holds the harness's promise.

#[path = "hostile/harness.rs"]
mod harness;
#[path = "../../testkit/hostile.rs"]
mod hostile;

use hostile::XorShift;
use pci::cfg::allow_write;

const WIDTHS: [u8; 6] = [0, 1, 2, 3, 4, 8];
const VALUES: [u32; 6] = [0, 0xFFFF_FFFF, 0x0007, 0x0400, 0x5555_5555, 0x8000_0000];

fn put(space: &mut [u8], at: usize, bytes: &[u8]) {
    space[at..at + bytes.len()].copy_from_slice(bytes);
}

/// QEMU's virtio-net: vendor capabilities, then MSI-X.
fn virtio_net() -> Vec<u8> {
    let mut s = vec![0u8; 256];
    s[6] = 0x10;
    put(&mut s, 4, &[7, 0]);
    s[0x34] = 0x98;
    put(&mut s, 0x98, &[0x11, 0x84, 0x03, 0x80]);
    for (at, next) in [
        (0x84, 0x70),
        (0x70, 0x60),
        (0x60, 0x50),
        (0x50, 0x40),
        (0x40, 0),
    ] {
        put(&mut s, at, &[0x09, next, 0x14, 0x01]);
    }
    s
}

/// QEMU's xhci: MSI, MSI-X, PCIe; extended AER, then a Resizable BAR.
fn xhci() -> Vec<u8> {
    let mut s = vec![0u8; 4096];
    s[6] = 0x10;
    put(&mut s, 4, &[6, 0]);
    s[0x34] = 0x90;
    put(&mut s, 0x90, &[0x05, 0xA0, 0x80, 0x01]);
    put(&mut s, 0xA0, &[0x11, 0x70, 0x08, 0x00]);
    put(&mut s, 0x70, &[0x10, 0x00, 0x02, 0x00]);
    put(
        &mut s,
        0x100,
        &(0x0001u32 | 2 << 16 | 0x140 << 20).to_le_bytes(),
    );
    put(&mut s, 0x140, &(0x0015u32 | 1 << 16).to_le_bytes());
    s
}

/// Round 114's first layout: a 64-bit MSI at 0xF4 whose tail is at 0x100 and
/// 0x102, in a 4096-byte space (AER header at 0x100 in the second form).
fn msi_past_0xff(aer: bool) -> Vec<u8> {
    let mut s = vec![0u8; 4096];
    s[6] = 0x10;
    s[0x34] = 0xF4;
    put(&mut s, 0xF4, &[0x05, 0x00, 0x80, 0x00]);
    if aer {
        put(&mut s, 0x100, &(0x0001u32 | 2 << 16).to_le_bytes());
    }
    s
}

/// Round 114's second layout: SR-IOV at 0x100 whose next is 0x104.
fn sriov_with_a_capability_inside() -> Vec<u8> {
    let mut s = vec![0u8; 4096];
    put(&mut s, 0x100, &0x1041_0010u32.to_le_bytes());
    put(&mut s, 0x104, &1u32.to_le_bytes());
    s
}

fn spaces() -> Vec<Vec<u8>> {
    vec![
        virtio_net(),
        xhci(),
        msi_past_0xff(false),
        msi_past_0xff(true),
        sriov_with_a_capability_inside(),
        vec![0; 256],
        vec![0xFF; 256],
        vec![0xFF; 4096],
    ]
}

#[test]
fn the_two_layouts_that_got_through_are_refused() {
    use pci::cfg::Refused;
    for aer in [false, true] {
        let s = msi_past_0xff(aer);
        for offset in [0x100, 0x102, 0x104] {
            assert_eq!(allow_write(&s, offset, 2, 0x4041), Err(Refused::BadList));
        }
    }
    let s = sriov_with_a_capability_inside();
    assert_eq!(
        allow_write(&s, 0x124, 4, 0xFFFF_FFFF),
        Err(Refused::BadExtended)
    );
    assert_eq!(allow_write(&s, 0x108, 2, 0x0009), Err(Refused::BadExtended));
}

#[test]
fn every_offset_and_width_of_a_write_to_the_samples() {
    for space in spaces() {
        // Every offset of the header and the standard space, then each dword
        // and its neighbours of the extended space, then past the end.
        let all = (0..0x200u32).chain((0x200..space.len() as u32).step_by(3));
        for offset in all.chain(space.len() as u32..space.len() as u32 + 8) {
            for width in WIDTHS {
                for value in VALUES {
                    harness::check(&space, offset as u16, width, value);
                }
            }
        }
    }
}

#[test]
fn every_pointer_length_and_id_field_at_every_extreme() {
    for sample in [virtio_net(), xhci()] {
        let len = sample.len().min(0x180);
        hostile::sweep_fields(&sample, 0..len, |_, space| {
            let mut space = space.to_vec();
            space.resize(sample.len(), 0);
            // The writes that matter: the command register, the capability
            // bodies and the extended headers, at every width.
            for offset in (0..len as u16).step_by(4) {
                for width in [1u8, 2, 4] {
                    harness::check(&space, offset, width, 0xFFFF_FFFF);
                    harness::check(&space, offset, width, 0);
                }
            }
        });
    }
}

#[test]
fn seeded_mutations_of_the_whole_input() {
    for (i, space) in [virtio_net(), xhci()].iter().enumerate() {
        for offset in [4u16, 0x44, 0x98, 0xA0, 0x100, 0x104, 0x140, 0x144] {
            let input = harness::input(space, 4, offset, 0xFFFF_FFFF);
            hostile::fuzz(
                &input,
                0x5C00 + i as u64 * 16 + u64::from(offset),
                1_500,
                harness::dev_cfg,
            );
            hostile::truncations(&input[..input.len().min(600)], |_, b| harness::dev_cfg(b));
        }
    }
}

#[test]
fn random_capability_chains_are_judged_as_the_model_judges_them() {
    let mut rng = XorShift::new(0x000D_ECF6);
    for case in 0..1_000 {
        let wide = case % 2 == 0;
        let mut space = vec![0u8; if wide { 4096 } else { 256 }];
        space[6] = if rng.below(8) == 0 { 0 } else { 0x10 };
        // Standard chain: random pointers, IDs among MSI, MSI-X and others.
        space[0x34] = (0x40 + 4 * rng.below(48)) as u8;
        for slot in 0..48 {
            let at = 0x40 + 4 * slot;
            let id = [0x05, 0x11, 0x01, 0x09, 0x10, 0x00, 0x14, 0x08][rng.below(8)];
            let next = match rng.below(6) {
                0 => 0,
                1 => rng.below(256) as u8,
                _ => (0x40 + 4 * rng.below(48)) as u8,
            };
            put(
                &mut space,
                at,
                &[id, next, rng.below(256) as u8, rng.below(256) as u8],
            );
        }
        if wide {
            // Extended capabilities anywhere in 0x100..=0xFFC, a third of
            // them near 0xF80 where a body can run off the space.
            let place = |rng: &mut XorShift| match rng.below(3) {
                0 => 0xF80 + 4 * rng.below(32) as u32,
                _ => 0x100 + 4 * rng.below(0x3C0) as u32,
            };
            let mut next_at = 0x100;
            for _ in 0..16 {
                let at = next_at;
                let id = [
                    0x0001u32, 0x0010, 0x0015, 0x0024, 0x000E, 0x000D, 0x000F, 0x0013, 0x001B,
                    0x0012,
                ][rng.below(10)];
                let next = match rng.below(5) {
                    0 => 0,
                    1 => rng.below(4096) as u32,
                    _ => place(&mut rng),
                };
                put(&mut space, at, &(id | 1 << 16 | next << 20).to_le_bytes());
                if at + 8 <= 4096 && rng.below(2) == 0 {
                    put(&mut space, at + 4, &(rng.next() as u32).to_le_bytes());
                }
                next_at = match next {
                    0 => place(&mut rng) as usize,
                    n => (n & 0xFFC).max(0x100) as usize,
                };
            }
        }
        // Writes: everywhere the filter might wrongly allow, and random ones.
        for _ in 0..200 {
            let offset = rng.below(space.len()) as u16;
            let width = [1u8, 2, 4][rng.below(3)];
            harness::check(
                &space,
                offset & !(u16::from(width) - 1),
                width,
                rng.next() as u32,
            );
        }
    }
}

/// Every extended capability that owns a body, at the start, the end and
/// every placement near 0xF80, with each ACS register that sizes it: every
/// dword write in and around the body is judged as the model judges it.
#[test]
fn every_extended_capability_at_every_placement_near_the_ends() {
    let ids = [
        0x0001u32, 0x0010, 0x0015, 0x0024, 0x000D, 0x000F, 0x0013, 0x001B, 0x0012,
    ];
    let acs = [0u32, 0x20, 0x820, 0x2020, 0x2120, 0xFF20, 0x2000];
    let places = (0x104..0x1C0)
        .step_by(4)
        .chain((0xF00..0x1000).step_by(4))
        .chain([0x400, 0x7FC, 0x800]);
    for at in places {
        for id in ids {
            for register in if id == 0x000D { &acs[..] } else { &acs[..1] } {
                let mut space = vec![0u8; 4096];
                put(
                    &mut space,
                    0x100,
                    &(1u32 | 1 << 16 | (at as u32) << 20).to_le_bytes(),
                );
                put(&mut space, at, &(id | 1 << 16).to_le_bytes());
                if at + 8 <= 4096 {
                    put(&mut space, at + 4, &register.to_le_bytes());
                }
                let from = at.saturating_sub(8).max(0x100);
                for offset in (from..(at + 0x50).min(4096)).step_by(4) {
                    for width in [4u8, 2, 1] {
                        harness::check(
                            &space,
                            offset as u16,
                            width,
                            0xFFFF_FFFF >> (32 - 8 * u32::from(width)),
                        );
                    }
                }
                harness::check(&space, 0x800, 4, 0);
            }
        }
    }
}

#[test]
fn the_filter_is_a_function_of_the_space_alone() {
    // The same write against the same space gives the same verdict, and a
    // verdict never reads past the space it was given.
    for space in spaces() {
        for offset in (0..space.len() as u16).step_by(4) {
            assert_eq!(
                allow_write(&space, offset, 4, 0xDEAD_BEEF),
                allow_write(&space.clone(), offset, 4, 0xDEAD_BEEF)
            );
        }
    }
}

/// Writes the `dev_cfg` target's seeds, one file each, to
/// `$FUZZ_SEED_DIR/dev_cfg/`: a write to the command register, to an MSI-X
/// control word, to a BAR and into an extended header, for each sample space.
#[test]
#[ignore = "writes the fuzz corpus; run by the fuzz workflow"]
fn write_fuzz_seeds() {
    let dir = std::env::var("FUZZ_SEED_DIR").expect("FUZZ_SEED_DIR names the corpus folder");
    let folder = std::path::Path::new(&dir).join("dev_cfg");
    std::fs::create_dir_all(&folder).unwrap();
    let mut n = 0;
    let aer = msi_past_0xff(true);
    let sriov = sriov_with_a_capability_inside();
    for (name, space, writes) in [
        (
            "msi-past-0xff",
            &aer,
            [
                (0x100u16, 2u8, 0x4041u32),
                (0x104, 2, 0),
                (0x40, 4, 0),
                (0xF4, 2, 0),
            ],
        ),
        (
            "sriov-inside",
            &sriov,
            [
                (0x124, 4, 0xFFFF_FFFF),
                (0x108, 2, 0x0009),
                (0x104, 4, 0),
                (0x100, 4, 0),
            ],
        ),
    ] {
        for (offset, width, value) in writes {
            let input = harness::input(space, width, offset, value);
            std::fs::write(folder.join(format!("{name}-{n}")), input).unwrap();
            n += 1;
        }
    }
    for (name, space, writes) in [
        (
            "virtio-net",
            virtio_net(),
            [
                (4u16, 2u8, 0x0006u32),
                (0x9A, 2, 0xC000),
                (0x10, 4, 0xFFFF_FFFF),
                (0xA4, 4, 0),
            ],
        ),
        (
            "xhci",
            xhci(),
            [
                (4, 2, 0x0406),
                (0xA2, 2, 0xC000),
                (0x14, 4, 0),
                (0x144, 4, 0),
            ],
        ),
    ] {
        for (offset, width, value) in writes {
            let input = harness::input(&space, width, offset, value);
            std::fs::write(folder.join(format!("{name}-{n}")), input).unwrap();
            n += 1;
        }
    }
}
