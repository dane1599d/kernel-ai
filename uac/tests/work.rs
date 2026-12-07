//! Work follows the descriptors and the caps, not what they say: each parse
//! counts its steps in `Device::work`, and a counting allocator totals the
//! bytes the running thread asks for, which is none. The counts are per
//! thread, so the tests may run in parallel.

mod common;
use common::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::time::Instant;
use uac::iso::{Pacer, feedback};
use uac::request::{rates_reply, volume_range_reply};
use uac::{Device, Endpoint, MAX_ENTITIES, MAX_PINS, Speed};

struct Counting;
thread_local! {
    static ASKED: Cell<usize> = const { Cell::new(0) };
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + l.size()));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        ASKED.with(|a| a.set(a.get() + n.saturating_sub(l.size())));
        unsafe { System.realloc(p, l, n) }
    }
}

#[global_allocator]
static A: Counting = Counting;

fn asked<T>(f: impl FnOnce() -> T) -> (T, usize) {
    let before = ASKED.with(Cell::get);
    let out = f();
    (out, ASKED.with(Cell::get) - before)
}

/// Pads `parts` with `filler` until the configuration is as long as
/// wTotalLength allows.
fn fill(mut parts: Vec<Vec<u8>>, filler: &[Vec<u8>]) -> Vec<u8> {
    let mut size: usize = 9 + parts.iter().map(Vec::len).sum::<usize>();
    'out: loop {
        for part in filler {
            if size + part.len() > 0xFFFF {
                break 'out;
            }
            size += part.len();
            parts.push(part.clone());
        }
    }
    config(&parts)
}

fn descriptors(bytes: &[u8]) -> u32 {
    let (mut at, mut count) = (0, 0);
    while at < bytes.len() {
        at += usize::from(bytes[at]);
        count += 1;
    }
    count
}

#[test]
fn the_longest_configuration_is_one_step_a_descriptor() {
    // 21,000-odd class-specific endpoint descriptors of three bytes.
    let bytes = fill(headset(), &[desc(CS_ENDPOINT, &[1])]);
    assert!(bytes.len() > 0xFFF0);
    let (device, bytes_asked) = asked(|| Device::parse(&bytes));
    let device = device.unwrap();
    assert_eq!(bytes_asked, 0);
    let count = descriptors(&bytes);
    assert!(count > 21_000);
    // The descriptors, and a few dozen steps for the graph and the alts.
    assert!(device.work >= count - 1, "{} {count}", device.work);
    assert!(device.work <= count + 100, "{} {count}", device.work);
}

#[test]
fn a_flood_of_alt_settings_without_a_format_is_linear() {
    // Streaming alt settings with an endpoint and no format: each is passed
    // over, and none counts against the cap.
    let filler = [
        interface(1, 9, 1, 2, 0x20),
        endpoint(0x01, 0x05, 0x40, 1, None),
    ];
    let bytes = fill(headset(), &filler);
    let (device, bytes_asked) = asked(|| Device::parse(&bytes));
    let device = device.unwrap();
    assert_eq!(bytes_asked, 0);
    assert_eq!(device.alts().count(), 4);
    assert!(device.work <= descriptors(&bytes) + 100, "{}", device.work);
}

/// The headset with mixers up to the entity cap, each taking from as many
/// earlier entities as it may: the densest graph there is.
fn dense() -> Vec<u8> {
    let mut parts = headset();
    let mut ids = vec![1u8, 2, 4, 5];
    let mut added = vec![];
    for k in 0..(MAX_ENTITIES - 7) as u8 {
        let id = 0x40 + k;
        let pins: Vec<u8> = ids.iter().rev().take(MAX_PINS).copied().collect();
        let mut body = vec![4, id, pins.len() as u8];
        body.extend_from_slice(&pins);
        added.push(cs(&body));
        ids.push(id);
    }
    parts.splice(4..4, added);
    config(&parts)
}

#[test]
fn the_densest_graph_is_checked_in_steps_per_edge() {
    let bytes = dense();
    let (device, bytes_asked) = asked(|| Device::parse(&bytes));
    let device = device.unwrap();
    assert_eq!(bytes_asked, 0);
    assert_eq!(device.control.entities().count(), MAX_ENTITIES);
    let edges: usize = device
        .control
        .entities()
        .map(|e| e.sources().len() + e.clocks().count())
        .sum();
    // Each descriptor once; each edge twice (checked, then walked); each
    // entity twice (indexed, then left by the walk).
    let bound = descriptors(&bytes) as usize + 2 * edges + 2 * MAX_ENTITIES + 16;
    assert!(device.work as usize <= bound, "{} {bound}", device.work);
    let start = Instant::now();
    for _ in 0..2_000 {
        let _ = Device::parse(&bytes);
    }
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn a_long_chain_and_its_walks_are_bounded() {
    // A chain of selector units through the whole cap, its end at the
    // headphones: the walks from the terminals go its length at most.
    let mut parts = headset();
    let mut previous = 2u8;
    let mut chain = vec![];
    for k in 0..(MAX_ENTITIES - 7) as u8 {
        let id = 0x40 + k;
        chain.push(cs(&[5, id, 1, previous, 0]));
        previous = id;
    }
    parts.splice(4..4, chain);
    let at = find(&parts, &[CS_INTERFACE, 3, 3]);
    parts[at][7] = previous;
    let bytes = config(&parts);
    let device = Device::parse(&bytes).unwrap();
    let (found, bytes_asked) = asked(|| {
        (
            device.control.feature_before(3),
            device.control.output_after(1),
            (0..=255)
                .filter_map(|id| device.control.clock_source(id))
                .count(),
        )
    });
    assert_eq!(bytes_asked, 0);
    assert_eq!(found.0.map(|(id, _)| id), Some(2));
    assert_eq!(found.1, Some(3));
    assert_eq!(found.2, 4);
}

#[test]
fn pacing_and_replies_ask_for_nothing() {
    let endpoint = Endpoint {
        address: 1,
        attributes: 5,
        max_packet: 1023,
        extra: 2,
        interval: 1,
    };
    let (sum, bytes_asked) = asked(|| {
        let mut pacer = Pacer::new(44_100, Speed::High, &endpoint, 8).unwrap();
        pacer
            .feedback(feedback(Speed::High, &[0x33, 0x83, 5, 0]).unwrap())
            .unwrap();
        (0..80_000).map(|_| pacer.next_frames()).sum::<u32>()
    });
    assert!(sum > 440_000);
    assert_eq!(bytes_asked, 0);
    // A RANGE reply as long as a control transfer can be, its count at most.
    let mut reply = vec![0xFF; 0xFFFF];
    reply[..2].copy_from_slice(&16u16.to_le_bytes());
    let (_, bytes_asked) = asked(|| (rates_reply(&reply), volume_range_reply(&reply)));
    assert_eq!(bytes_asked, 0);
}
