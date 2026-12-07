//! Natural numbers as little-endian decimal digits, no high zeros (zero is
//! empty). Schoolbook arithmetic: the callers keep the digit counts small.

use alloc::vec;
use alloc::vec::Vec;
use core::cmp::Ordering;

pub(crate) type Nat = Vec<u8>;

pub(crate) fn trim(v: &mut Nat) {
    while v.last() == Some(&0) {
        v.pop();
    }
}

pub(crate) fn small(mut v: u32) -> Nat {
    let mut out = Vec::new();
    while v > 0 {
        out.push((v % 10) as u8);
        v /= 10;
    }
    out
}

pub(crate) fn cmp(a: &[u8], b: &[u8]) -> Ordering {
    a.len()
        .cmp(&b.len())
        .then_with(|| a.iter().rev().cmp(b.iter().rev()))
}

pub(crate) fn add(a: &[u8], b: &[u8]) -> Nat {
    let (long, short) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut out = Vec::with_capacity(long.len() + 1);
    let mut carry = 0;
    for (i, d) in long.iter().enumerate() {
        let s = d + short.get(i).copied().unwrap_or(0) + carry;
        out.push(s % 10);
        carry = s / 10;
    }
    if carry > 0 {
        out.push(carry);
    }
    out
}

/// `a - b`, with `a >= b`.
pub(crate) fn sub(a: &[u8], b: &[u8]) -> Nat {
    let mut out = a.to_vec();
    sub_in(&mut out, b);
    out
}

pub(crate) fn sub_in(a: &mut Nat, b: &[u8]) {
    let mut borrow = 0i8;
    for (i, d) in a.iter_mut().enumerate() {
        let mut v = *d as i8 - borrow - b.get(i).map_or(0, |x| *x as i8);
        borrow = i8::from(v < 0);
        if v < 0 {
            v += 10;
        }
        *d = v as u8;
    }
    trim(a);
}

pub(crate) fn mul(a: &[u8], b: &[u8]) -> Nat {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let mut acc = vec![0u32; a.len() + b.len()];
    for (i, x) in a.iter().enumerate() {
        for (j, y) in b.iter().enumerate() {
            acc[i + j] += *x as u32 * *y as u32;
        }
    }
    let mut out = Vec::with_capacity(acc.len());
    let mut carry = 0;
    for v in acc {
        let v = v + carry;
        out.push((v % 10) as u8);
        carry = v / 10;
    }
    trim(&mut out);
    out
}

pub(crate) fn mul_small(a: &[u8], m: u32) -> Nat {
    let mut out = Vec::with_capacity(a.len() + 2);
    let mut carry = 0;
    for d in a {
        let v = *d as u32 * m + carry;
        out.push((v % 10) as u8);
        carry = v / 10;
    }
    while carry > 0 {
        out.push((carry % 10) as u8);
        carry /= 10;
    }
    trim(&mut out);
    out
}

/// `a * 10^k`.
pub(crate) fn shl(a: &[u8], k: usize) -> Nat {
    if a.is_empty() {
        return Vec::new();
    }
    let mut out = vec![0; k];
    out.extend_from_slice(a);
    out
}

/// Quotient of `a / b` (`b` not zero), by long division.
pub(crate) fn div(a: &[u8], b: &[u8]) -> Nat {
    let mut q = vec![0u8; a.len()];
    let mut r: Nat = Vec::new();
    for i in (0..a.len()).rev() {
        r.insert(0, a[i]);
        trim(&mut r);
        let mut d = 0;
        while cmp(&r, b) != Ordering::Less {
            sub_in(&mut r, b);
            d += 1;
        }
        q[i] = d;
    }
    trim(&mut q);
    q
}

/// The integer square root, digit by digit.
pub(crate) fn isqrt(n: &[u8]) -> Nat {
    let mut digits = n.to_vec();
    if digits.len() % 2 == 1 {
        digits.push(0);
    }
    let mut rem: Nat = Vec::new();
    let mut root: Nat = Vec::new();
    for i in (0..digits.len() / 2).rev() {
        let pair = digits[2 * i + 1] as u32 * 10 + digits[2 * i] as u32;
        rem = add(&shl(&rem, 2), &small(pair));
        let mut d = 9;
        loop {
            let t = mul_small(&add(&mul_small(&root, 20), &small(d)), d);
            if cmp(&t, &rem) != Ordering::Greater {
                rem = sub(&rem, &t);
                break;
            }
            d -= 1;
        }
        root.insert(0, d as u8);
        trim(&mut root);
    }
    root
}
