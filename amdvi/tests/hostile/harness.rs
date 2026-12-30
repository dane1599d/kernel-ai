//! The `amdvi_events` fuzz target's body (ADR 0007 section 12, P8 row 1):
//! `fuzz/fuzz_targets/amdvi_events.rs` includes this file by `#[path]` and
//! calls [`amdvi_events`] with libFuzzer's input; `amdvi/tests/hostile.rs`
//! runs it too. It must return for any input, and only a bug in `amdvi` may
//! panic.
//!
//! The input is `[head (u64 LE), tail (u64 LE), log size, commands]` and then
//! the event log's bytes as the IOMMU wrote them (cut or padded with zeros to
//! the log's size). The head and tail registers are read or refused; what is
//! read is exactly the entries between them, each decoded the same by both of
//! the decoder's entry points. The same head is the command ring's head
//! register: `commands` commands (each shaped by the log's bytes) are pushed
//! and each is written whole at the tail, refused as Full only when the tail
//! would meet the head, or refused for a head outside the ring.

#![allow(dead_code)]

use amdvi::command::{COMMAND_BYTES, Command, CommandError, CommandRing, POINTER, Pages};
use amdvi::event::{EVENT_BYTES, Event, EventError, EventLog};

pub const HEADER: usize = 18;

fn words(entry: &[u8]) -> [u32; 4] {
    let word = |i: usize| u32::from_le_bytes(entry[4 * i..4 * i + 4].try_into().unwrap());
    [word(0), word(1), word(2), word(3)]
}

/// The command a 16-byte slice of the input asks for.
fn command(bytes: &[u8]) -> Command {
    let w = words(bytes);
    let wide = u64::from(w[1]) << 32 | u64::from(w[0]);
    match w[3] % 3 {
        0 => Command::CompletionWait {
            store: (w[2] & 1 != 0).then_some((wide, wide.rotate_left(7))),
            interrupt: w[2] & 2 != 0,
            flush: w[2] & 4 != 0,
        },
        1 => Command::InvalidateDevtabEntry {
            device: w[0] as u16,
        },
        _ => Command::InvalidateIommuPages {
            domain: w[1] as u16,
            pde: w[2] & 1 != 0,
            pages: match w[2] >> 1 & 3 {
                0 => Pages::One(wide),
                1 => Pages::Range {
                    iova: wide,
                    count: u64::from(w[2] >> 8),
                },
                _ => Pages::All,
            },
        },
    }
}

pub fn amdvi_events(data: &[u8]) {
    let Some(head) = data.get(..HEADER) else {
        return;
    };
    let register = |at: usize| u64::from_le_bytes(head[at..at + 8].try_into().unwrap());
    let (head_reg, tail_reg) = (register(0), register(8));
    let entries = 256u32 << (head[16] & 3);
    let commands = usize::from(head[17]);
    let log = EventLog::new(entries).expect("a power of two from 256 to 2048");
    let mut ring = data[HEADER..].to_vec();
    ring.resize(log.bytes(), 0);
    // Every word decodes, and the two ways in agree.
    for entry in ring.as_chunks::<EVENT_BYTES>().0.iter() {
        assert_eq!(Event::from_bytes(*entry), Event::decode(words(entry)));
    }
    let (at, tail) = (head_reg & POINTER, tail_reg & POINTER);
    match log.drain(&ring, head_reg, tail_reg) {
        Ok((events, new_head)) => {
            assert!(at < log.bytes() as u64 && tail < log.bytes() as u64);
            assert_eq!(new_head, tail);
            let pending = (tail + log.bytes() as u64 - at) % log.bytes() as u64;
            assert_eq!(events.len() as u64, pending / EVENT_BYTES as u64);
            assert!(events.len() < entries as usize);
            for (n, event) in events.iter().enumerate() {
                let start = (at as usize + n * EVENT_BYTES) % log.bytes();
                let entry = &ring[start..start + EVENT_BYTES];
                assert_eq!(*event, Event::decode(words(entry)), "entry {n}");
            }
        }
        Err(EventError::Pointer(p)) => {
            assert!(p >= log.bytes() as u64 && (p == at || p == tail));
        }
        Err(other) => panic!("{other:?}"),
    }
    // A ring of the wrong size is refused by name.
    if ring.len() > EVENT_BYTES {
        assert_eq!(
            log.drain(&ring[..ring.len() - EVENT_BYTES], 0, 0),
            Err(EventError::RingBytes(ring.len() - EVENT_BYTES))
        );
    }
    // The command ring's head register is the same word.
    let mut commands_ring = CommandRing::new(256).unwrap();
    let mut memory = vec![0u8; commands_ring.bytes()];
    let source = ring.as_chunks::<COMMAND_BYTES>().0.iter().cycle();
    for entry in source.take(commands) {
        let before = commands_ring.tail();
        match commands_ring.push(&mut memory, head_reg, &command(entry)) {
            Ok(()) => {
                let after = commands_ring.tail();
                assert_eq!(after, (before + COMMAND_BYTES as u64) % memory.len() as u64);
                assert_ne!(after, at, "the tail met the head");
            }
            Err(CommandError::Head(h)) => {
                assert!(h == at && h >= memory.len() as u64);
                assert_eq!(commands_ring.tail(), before);
            }
            Err(CommandError::Full) => {
                let next = (before + COMMAND_BYTES as u64) % memory.len() as u64;
                assert_eq!(next, at);
                assert_eq!(commands_ring.tail(), before);
            }
            // A command that does not encode leaves the ring as it was.
            Err(_) => assert_eq!(commands_ring.tail(), before),
        }
    }
}

/// Samples: a log with entries between head and tail across the end, a head
/// outside the ring, and the event codes one at a time.
pub fn seeds() -> Vec<(&'static str, Vec<u8>)> {
    let input = |head: u64, tail: u64, size: u8, commands: u8, entries: &[[u32; 4]]| {
        let mut v = head.to_le_bytes().to_vec();
        v.extend_from_slice(&tail.to_le_bytes());
        v.extend_from_slice(&[size, commands]);
        for words in entries {
            for word in words {
                v.extend_from_slice(&word.to_le_bytes());
            }
        }
        v
    };
    let faults = [[0x18, 2 << 28 | 1 << 20 | 5, 0x1234_5000, 1]; 4];
    let codes: Vec<[u32; 4]> = (0..16u32)
        .map(|c| [0x10, c << 28 | 0x20, 0x30, 0x40])
        .collect();
    vec![
        ("amdvi_events", input(0, 64, 0, 20, &faults)),
        ("amdvi_events", input(4064, 32, 0, 3, &faults)),
        ("amdvi_events", input(0x10_0000, 0, 0, 5, &[])),
        ("amdvi_events", input(0, 16 * 15, 1, 255, &codes)),
        ("amdvi_events", input(16, 16, 3, 0, &[])),
    ]
}
