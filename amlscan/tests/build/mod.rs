//! Builders of AML as firmware lays it out, shared by the tests.

#![allow(dead_code)]

use amlscan::{Found, HEADER, How, Refused, S5, Sleep, find};

/// `body` behind its PkgLength, whose count includes its own bytes.
pub fn pkg(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for follow in 0..=3usize {
        let total = body.len() + 1 + follow;
        let fits = match follow {
            0 => total < 0x40,
            n => total < 1 << (4 + 8 * n),
        };
        if !fits {
            continue;
        }
        if follow == 0 {
            out.push(total as u8);
        } else {
            out.push((follow as u8) << 6 | (total & 0xF) as u8);
            for i in 0..follow {
                out.push((total >> (4 + 8 * i)) as u8);
            }
        }
        break;
    }
    out.extend(body);
    out
}

/// Name(`name`, Package(n){elements}): `elements` already encoded.
pub fn name_package(name: &[u8], count: u8, elements: &[u8]) -> Vec<u8> {
    let mut out = vec![0x08];
    out.extend(name);
    out.push(0x12);
    let mut body = vec![count];
    body.extend(elements);
    out.extend(pkg(&body));
    out
}

/// Scope(name){terms}.
pub fn scope(name: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.extend(terms);
    let mut out = vec![0x10];
    out.extend(pkg(&body));
    out
}

/// Device(name){terms}.
pub fn device(name: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.extend(terms);
    let mut out = vec![0x5B, 0x82];
    out.extend(pkg(&body));
    out
}

/// Method(name, 0){body}.
pub fn method(name: &[u8], code: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.push(0);
    body.extend(code);
    let mut out = vec![0x14];
    out.extend(pkg(&body));
    out
}

/// If (`op` 0xA0), Else (0xA1, no predicate) or While (0xA2):
/// `op`(predicate){terms}.
pub fn branch(op: u8, predicate: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = predicate.to_vec();
    body.extend(terms);
    let mut out = vec![op];
    out.extend(pkg(&body));
    out
}

/// A DSDT (or `signature`) of `aml`, its length right.
pub fn table(signature: &[u8; 4], aml: &[u8]) -> Vec<u8> {
    let mut t = vec![0u8; HEADER];
    t[..4].copy_from_slice(signature);
    t.extend(aml);
    let len = t.len() as u32;
    t[4..8].copy_from_slice(&len.to_le_bytes());
    t
}

pub fn dsdt(aml: &[u8]) -> Vec<u8> {
    table(b"DSDT", aml)
}

/// A board's DSDT: a device with an operation region, a field and a method
/// whose body names "_S5_" in a string, then \_S5_ as Package(4){5, 0, 0, 0}.
pub fn board(s5: &[u8]) -> Vec<u8> {
    let mut lpc = vec![0x5B, 0x80];
    lpc.extend(b"PIRQ");
    lpc.extend([0x02, 0x0A, 0x60, 0x0A, 0x04]);
    lpc.extend([0x5B, 0x81]);
    lpc.extend(pkg(&[
        b'P', b'I', b'R', b'Q', 0x01, b'P', b'R', b'Q', b'A', 0x08,
    ]));
    lpc.extend(method(
        b"_STA",
        &[
            0x70, 0x0D, b'_', b'S', b'5', b'_', 0x00, 0x60, 0xA4, 0x0A, 0x0F,
        ],
    ));
    let mut sb = device(b"LPCB", &lpc);
    sb.extend([0x08]);
    sb.extend(b"_HID");
    sb.extend([0x0C, 0x41, 0xD0, 0x0A, 0x03]);
    let mut aml = scope(b"\\_SB_", &sb);
    aml.extend(s5);
    aml.extend(name_package(b"_S4_", 4, &[0x0A, 0x04, 0x00, 0x00, 0x00]));
    dsdt(&aml)
}

pub fn s5_of(table: &[u8]) -> Found {
    find(table, S5).expect("a table")
}

pub fn sleep(a: u8, b: u8) -> Result<Sleep, Refused> {
    Ok(Sleep { typ_a: a, typ_b: b })
}

/// find(), checked to allocate nothing on this thread.
pub fn found(table: &[u8], name: [u8; 4]) -> Found {
    let (found, peak) = crate::hostile::peak_alloc(|| find(table, name));
    assert_eq!(peak, 0, "find allocated");
    found.expect("a table")
}

/// Store (One, Local0): the walk stops at it.
pub const STORE: [u8; 3] = [0x70, 0x01, 0x60];

/// A DSDT of Store (One, Local0), then `aml`: what follows the stop is
/// scanned.
pub fn stopped(aml: &[u8]) -> Vec<u8> {
    let mut out = STORE.to_vec();
    out.extend(aml);
    dsdt(&out)
}

/// `op` and its bytes, then `tail`.
pub fn op(op: &[u8], path: &[u8], tail: &[u8]) -> Vec<u8> {
    let mut out = op.to_vec();
    out.extend(path);
    out.extend(tail);
    out
}

/// Name(`name`, `data`): `data` already encoded.
pub fn name(name: &[u8], data: &[u8]) -> Vec<u8> {
    op(&[0x08], name, data)
}

/// Name(`name`, "`text`").
pub fn string(name: &[u8], text: &[u8]) -> Vec<u8> {
    let mut data = vec![0x0D];
    data.extend(text);
    data.push(0);
    self::name(name, &data)
}

/// Name(`name`, Buffer(){`bytes`}).
pub fn buffer(name: &[u8], bytes: &[u8]) -> Vec<u8> {
    let mut contents = vec![0x0A, bytes.len() as u8];
    contents.extend(bytes);
    let mut data = vec![0x11];
    data.extend(pkg(&contents));
    self::name(name, &data)
}

/// `scope`(name){terms} for a Scope-like opcode with `fixed` bytes after
/// its name: Processor (5B 83) or PowerResource (5B 84), say.
pub fn kin(opcode: &[u8], name: &[u8], fixed: &[u8], terms: &[u8]) -> Vec<u8> {
    let mut body = name.to_vec();
    body.extend(fixed);
    body.extend(terms);
    let mut out = opcode.to_vec();
    out.extend(pkg(&body));
    out
}

/// Name(\_S5_, Package(2){5, 0}), the root's.
pub fn root_s5() -> Vec<u8> {
    name_package(b"\\_S5_", 2, &[0x0A, 0x05, 0x00])
}

/// The first definition, as [`Found`] holds it.
pub type First = Option<(usize, Result<Sleep, Refused>)>;

/// What `found` says, in one tuple.
pub fn said(found: Found) -> (How, u32, First) {
    (found.how, found.definitions, found.first)
}
