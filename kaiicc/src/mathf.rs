//! `ln`, `exp` and `pow` for the tone curves: `core` has none. Used when a
//! transform is built, never per pixel. Accurate to about 1e-15 relative,
//! and every result is finite whatever it is given.

const LN2: f64 = core::f64::consts::LN_2;

pub fn abs(x: f64) -> f64 {
    if x < 0.0 { -x } else { x }
}

/// Natural log of a positive finite number.
fn ln(x: f64) -> f64 {
    let mut bits = x.to_bits();
    let mut e = 0i32;
    if (bits >> 52) & 0x7ff == 0 {
        // Subnormal: scale up by 2^54 first.
        bits = (x * 18014398509481984.0).to_bits();
        e = -54;
    }
    e += ((bits >> 52) & 0x7ff) as i32 - 1023;
    let mut m = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    if m > core::f64::consts::SQRT_2 {
        m *= 0.5;
        e += 1;
    }
    // ln m = 2 atanh z, z = (m - 1) / (m + 1), |z| < 0.172.
    let z = (m - 1.0) / (m + 1.0);
    let z2 = z * z;
    let (mut term, mut sum, mut k) = (z, 0.0, 1.0);
    for _ in 0..14 {
        sum += term / k;
        term *= z2;
        k += 2.0;
    }
    2.0 * sum + e as f64 * LN2
}

/// `e^y`, with `y` held to -700 to 700 (so the result is a finite, positive
/// number); NaN gives 0.
fn exp(y: f64) -> f64 {
    if y.is_nan() {
        return 0.0;
    }
    let y = y.clamp(-700.0, 700.0);
    let kf = y / LN2;
    let k = if kf >= 0.0 { kf + 0.5 } else { kf - 0.5 } as i32;
    let r = y - k as f64 * LN2;
    let (mut term, mut sum) = (1.0, 1.0);
    for i in 1..=22 {
        term *= r / i as f64;
        sum += term;
    }
    // k is within +-1010, so the exponent field is valid.
    sum * f64::from_bits(((k + 1023) as u64) << 52)
}

/// `x^g` for `x` and `g` finite. A base of zero or less gives 0 (1 for a power
/// of 0): a curve is a function on 0 to 1 and never meant to go complex.
pub fn pow(x: f64, g: f64) -> f64 {
    if x.is_nan() || x <= 0.0 || !x.is_finite() || g.is_nan() {
        return if g == 0.0 { 1.0 } else { 0.0 };
    }
    exp(g * ln(x))
}
