//! A scripted server: replies built field by field, and whole exchanges.
#![allow(dead_code)]

use kaintp::{Error, Query, Rules, Sample, Span, Time};

/// The fields of a server reply, honest by default.
#[derive(Clone, Copy)]
pub struct Srv {
    pub li: u8,
    pub vn: u8,
    pub mode: u8,
    pub stratum: u8,
    pub root_delay: u32,
    pub root_disp: u32,
    pub refid: [u8; 4],
    pub origin: u64,
    pub rx: u64,
    pub tx: u64,
}

impl Srv {
    pub fn honest(origin: u64, rx: Time, tx: Time) -> Srv {
        Srv {
            li: 0,
            vn: 4,
            mode: 4,
            stratum: 2,
            root_delay: 0x0000_0800, // 31 ms
            root_disp: 0x0000_0400,  // 16 ms
            refid: *b"GPS\0",
            origin,
            rx: rx.to_ntp(),
            tx: tx.to_ntp(),
        }
    }
    pub fn bytes(&self) -> [u8; 48] {
        let mut p = [0u8; 48];
        p[0] = (self.li << 6) | (self.vn << 3) | self.mode;
        p[1] = self.stratum;
        p[4..8].copy_from_slice(&self.root_delay.to_be_bytes());
        p[8..12].copy_from_slice(&self.root_disp.to_be_bytes());
        p[12..16].copy_from_slice(&self.refid);
        p[16..24].copy_from_slice(&self.tx.to_be_bytes());
        p[24..32].copy_from_slice(&self.origin.to_be_bytes());
        p[32..40].copy_from_slice(&self.rx.to_be_bytes());
        p[40..48].copy_from_slice(&self.tx.to_be_bytes());
        p
    }
}

pub fn nonce(n: u32) -> u64 {
    0x9E37_79B9_7F4A_7C15u64.wrapping_mul(u64::from(n) + 1) | 1
}

pub fn t(secs: i64, ms: u32) -> Time {
    Time::from_nanos(secs, ms * 1_000_000).unwrap()
}

pub fn ns(t: Time) -> i128 {
    (i128::from(t.secs()) * 1_000_000_000) + i128::from(t.nanos())
}

pub const T0: i64 = 1_800_000_000; // 2027-01-15

pub fn rules() -> Rules {
    Rules::new(Time::unix(1_700_000_000))
}

/// The query and the reply bytes for a server whose clock is `theta_ms` ahead
/// of ours, with a round trip of `rtt_ms` (split evenly) and 1 ms of hold.
pub fn exchange(
    source: u32,
    sent: Time,
    theta_ms: i64,
    rtt_ms: i64,
    edit: impl FnOnce(&mut Srv),
) -> (Query, Vec<u8>, Time) {
    let q = Query::new(source, nonce(source), sent).unwrap();
    let to_t = |ms: i64| {
        let total = ns(sent) + i128::from(ms) * 1_000_000;
        Time::from_nanos(
            total.div_euclid(1_000_000_000) as i64,
            total.rem_euclid(1_000_000_000) as u32,
        )
        .unwrap()
    };
    let rx = to_t(theta_ms + rtt_ms / 2);
    let tx = to_t(theta_ms + rtt_ms / 2 + 1);
    let got = to_t(rtt_ms + 1);
    let mut s = Srv::honest(nonce(source), rx, tx);
    edit(&mut s);
    (q, s.bytes().to_vec(), got)
}

/// A good sample from `source` whose server is `theta_ms` ahead.
pub fn sample(source: u32, theta_ms: i64) -> Sample {
    let (mut q, b, got) = exchange(source, Time::unix(T0), theta_ms, 40, |_| {});
    q.reply(&b, got, &rules()).unwrap()
}

pub fn run(source: u32, theta_ms: i64) -> Result<Sample, Error> {
    let (mut q, b, got) = exchange(source, Time::unix(T0), theta_ms, 40, |_| {});
    q.reply(&b, got, &rules())
}

pub fn ms(n: i32) -> Span {
    Span::from_millis(n)
}
