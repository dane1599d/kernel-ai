//! The `hda_codec` fuzz target's body (ADR 0007 section 12, P8 row 1):
//! `fuzz/fuzz_targets/hda_codec.rs` includes this file and the fake
//! controller (`fake.rs`) by `#[path]` and calls [`hda_codec`] with
//! libFuzzer's input; `tests/hostile.rs` runs it too. It must return for any
//! input, and only a bug in the driver may panic.
//!
//! The input is a header, then one record per widget:
//!
//! - header (20 bytes): flags (1 chaos in the codec's answers, 2 an
//!   unsolicited response before each, 4 garbage in the RIRB, 8 a codec that
//!   answers nothing), the function group's type, its first node and count,
//!   the codec's seed and the RIRB's seed (8 bytes each);
//! - record (19 bytes): the node, flags (1 a long-form connection list, 2 a
//!   list length of its own), that length, the widget capability word, the pin
//!   capability word, the configuration default (4 bytes each) and two
//!   connection entries (2 bytes each, the flags' bits 2 and 3 say how many).
//!
//! The bring-up ends in Ok or a named Err within the verb budget, with the
//! rings and the stream stopped after any Err and after the teardown; and the
//! graph walks over the same codec end the same way, with no more than 32
//! connections to a node and no node twice on an output path.

#![allow(dead_code)]

use std::vec;
use std::vec::Vec;

use super::fake::*;
use hda::controller::VERB_BUDGET;
use hda::graph;
use hda::regs::*;
use hda::verb::param;
use hda::{Controller, Error, Regs};

pub const HEADER: usize = 20;
pub const RECORD: usize = 19;

/// The rings and the stream are stopped and point at nothing.
pub fn quiet(regs: &FakeRegs) {
    assert_eq!(regs.read8(CORBCTL) & RING_RUN, 0, "the CORB stopped");
    assert_eq!(regs.read8(RIRBCTL) & RING_RUN, 0, "the RIRB stopped");
    for base in [CORBLBASE, CORBUBASE, RIRBLBASE, RIRBUBASE] {
        assert_eq!(regs.read32(base), 0, "ring base {base:#x} cleared");
    }
    assert_eq!(regs.read8(sd(4, SD_CTL0)) & SD_RUN, 0, "the stream stopped");
    assert_eq!(regs.read32(sd(4, SD_BDPL)), 0);
    assert_eq!(regs.read32(sd(4, SD_BDPU)), 0);
}

/// The codec the input describes, and the flags and seeds it came with.
fn codec(data: &[u8]) -> Option<(FakeCodec, u8, u64, u64)> {
    let head = data.get(..HEADER)?;
    let seed = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
    let mut codec = FakeCodec::default();
    codec.node(0).params.extend([
        (param::VENDOR_ID, 0x1AF4_0022),
        (param::NODE_COUNT, 0x0001_0001),
    ]);
    codec.node(1).params.extend([
        (param::FUNCTION_GROUP_TYPE, u32::from(head[1])),
        (
            param::NODE_COUNT,
            u32::from(head[2]) << 16 | u32::from(head[3]),
        ),
    ]);
    for rec in data[HEADER..].as_chunks::<RECORD>().0.iter() {
        let word = |at: usize| u32::from_le_bytes(rec[at..at + 4].try_into().unwrap());
        let entry = |at: usize| u16::from_le_bytes([rec[at], rec[at + 1]]);
        let node = codec.widget(rec[0], word(3));
        node.params.insert(param::PIN_CAP, word(7));
        node.config = word(11);
        node.long = rec[1] & 1 != 0;
        node.length = (rec[1] & 2 != 0).then(|| u32::from(rec[2]));
        node.conns = [entry(15), entry(17)][..usize::from(rec[1] >> 2 & 3).min(2)].to_vec();
    }
    Some((codec, head[0], seed(4), seed(12)))
}

/// The `hda_codec` target.
/// True when the bring-up played.
pub fn hda_codec(data: &[u8]) -> bool {
    let Some((mut codec, flags, chaos, rirb)) = codec(data) else {
        return false;
    };
    forget();
    codec.chaos = (flags & 1 != 0).then_some(chaos);
    codec.silent = flags & 8 != 0;
    // The graph walks, over a copy of the same codec.
    let mut walked = codec.clone();
    for nid in data[HEADER..].as_chunks::<RECORD>().0.iter().map(|r| r[0]) {
        if let Ok(list) = graph::connections(&mut walked, nid) {
            assert!(list.as_slice().len() <= 32, "node {nid}");
        }
    }
    if let Ok(group) = graph::audio_function_group(&mut walked)
        && let Ok(path) = graph::output_path(&mut walked, &group)
    {
        {
            let hops = path.hops();
            assert_eq!(hops.first().map(|h| h.nid), Some(path.pin()));
            assert_eq!(hops.last().map(|h| h.nid), Some(path.dac()));
            for (n, hop) in hops.iter().enumerate() {
                assert!(
                    hops[..n].iter().all(|h| h.nid != hop.nid),
                    "{} twice",
                    hop.nid
                );
            }
        }
    }
    // The bring-up and its teardown.
    let regs = FakeRegs::new(codec);
    {
        let mut state = regs.state();
        state.unsolicited = flags & 2 != 0;
        state.hostile_rirb = (flags & 4 != 0).then_some(rirb);
    }
    let mut hda = Controller::new(FakeHost::default(), &regs);
    let got = hda.play_tone();
    assert!(regs.state().commands <= VERB_BUDGET as usize);
    if got.is_err() {
        quiet(&regs);
    }
    let stopped: Result<(), Error> = hda.stop();
    assert_eq!(
        stopped,
        Ok(()),
        "the teardown of a bring-up that ended in {got:?}"
    );
    quiet(&regs);
    got.is_ok()
}

/// A few inputs that reach the bring-up's stages: the sample codec's
/// answers, a maze, hostile answers and a hostile RIRB.
pub fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let record = |nid: u8, flags: u8, caps: u32, pin: u32, config: u32, conns: [u16; 2]| {
        let mut r = vec![nid, flags, 0];
        for word in [caps, pin, config] {
            r.extend_from_slice(&word.to_le_bytes());
        }
        for c in conns {
            r.extend_from_slice(&c.to_le_bytes());
        }
        r
    };
    let header = |flags: u8| {
        let mut h = vec![flags, 1, 2, 4];
        h.extend_from_slice(&0x9E37_79B9_7F4A_7C15u64.to_le_bytes());
        h.extend_from_slice(&0x2545_F491_4F6C_DD1Du64.to_le_bytes());
        h
    };
    // QEMU's hda-duplex: a DAC (2), a line-out pin (3) fed by it, an ADC (4)
    // and a line-in pin (5).
    let duplex = |flags: u8| {
        let mut s = header(flags);
        s.extend(record(2, 0, 0x0000_0017, 0, 0, [0; 2]));
        s.extend(record(3, 0b0100, 0x0040_0101, 0x10, 0x0101_0010, [2, 0]));
        s.extend(record(4, 0b0100, 0x0010_0103, 0, 0, [5, 0]));
        s.extend(record(5, 0, 0x0040_0001, 0x20, 0x0181_3030, [0; 2]));
        s
    };
    // A pin listing 32 others in long form: the length byte past the cap.
    let mut maze = header(0);
    maze.extend(record(
        2,
        0b0111,
        0x0040_0101,
        u32::MAX,
        0x0101_0010,
        [3, 4],
    ));
    maze[HEADER + 2] = 0x84;
    vec![
        ("hda_codec", duplex(0)),
        ("hda_codec", duplex(1)),
        ("hda_codec", duplex(2)),
        ("hda_codec", duplex(4)),
        ("hda_codec", duplex(8)),
        ("hda_codec", maze),
        ("hda_codec", header(0)),
    ]
}
