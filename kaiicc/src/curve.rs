//! Tone curves: `curv` and `para`.

use crate::mathf::pow;
use crate::{Ceiling, Error, Limits, Sig, Unsupported};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind<'a> {
    Identity,
    Gamma(f64),
    /// The big-endian `u16` entries as they lie in the profile.
    Table(&'a [u8]),
    Para {
        func: u16,
        p: [f64; 7],
    },
}

/// A tone curve, from 0 to 1 onto 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Curve<'a>(Kind<'a>);

fn be16(d: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([d[at], d[at + 1]])
}

fn unit(y: f64) -> f64 {
    // Also turns a NaN into 0.
    if y >= 1.0 {
        1.0
    } else if y > 0.0 {
        y
    } else {
        0.0
    }
}

impl<'a> Curve<'a> {
    pub(crate) fn parse(sig: Sig, d: &'a [u8], limits: &Limits) -> Result<Self, Error> {
        if d.len() < 8 {
            return Err(Error::TagShort(sig));
        }
        match &d[..4] {
            b"curv" => {
                if d.len() < 12 {
                    return Err(Error::TagShort(sig));
                }
                let n = u32::from_be_bytes([d[8], d[9], d[10], d[11]]) as usize;
                if n > limits.max_curve {
                    return Err(Error::TooBig(Ceiling::Curve));
                }
                // n is under the ceiling, so 2n cannot overflow.
                if d.len() < 12 + 2 * n {
                    return Err(Error::TagShort(sig));
                }
                Ok(Curve(match n {
                    0 => Kind::Identity,
                    1 => Kind::Gamma(be16(d, 12) as f64 / 256.0),
                    _ => Kind::Table(&d[12..12 + 2 * n]),
                }))
            }
            b"para" => {
                if d.len() < 12 {
                    return Err(Error::TagShort(sig));
                }
                let func = be16(d, 8);
                let n = match func {
                    0 => 1,
                    1 => 3,
                    2 => 4,
                    3 => 5,
                    4 => 7,
                    f => return Err(Error::Unsupported(Unsupported::Para(f))),
                };
                if d.len() < 12 + 4 * n {
                    return Err(Error::TagShort(sig));
                }
                let mut p = [0.0; 7];
                for (i, v) in p.iter_mut().enumerate().take(n) {
                    let at = 12 + 4 * i;
                    let raw = i32::from_be_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
                    *v = raw as f64 / 65536.0;
                }
                // Types 1 and 2 divide by `a` to find where the curve starts.
                if (func == 1 || func == 2) && p[1] == 0.0 {
                    return Err(Error::Divide(sig));
                }
                Ok(Curve(Kind::Para { func, p }))
            }
            _ => Err(Error::Unsupported(Unsupported::CurveType([
                d[0], d[1], d[2], d[3],
            ]))),
        }
    }

    /// The curve at `x`, which is held to 0 to 1. The result is in 0 to 1.
    pub fn eval(&self, x: f64) -> f64 {
        let x = unit(x);
        let y = match self.0 {
            Kind::Identity => x,
            Kind::Gamma(g) => pow(x, g),
            Kind::Table(t) => {
                let n = t.len() / 2;
                let pos = x * (n - 1) as f64;
                let i = pos as usize;
                if i + 1 >= n {
                    be16(t, 2 * (n - 1)) as f64 / 65535.0
                } else {
                    let a = be16(t, 2 * i) as f64;
                    let b = be16(t, 2 * i + 2) as f64;
                    (a + (b - a) * (pos - i as f64)) / 65535.0
                }
            }
            Kind::Para { func, p } => {
                let [g, a, b, c, d, e, f] = p;
                match func {
                    0 => pow(x, g),
                    1 => {
                        if x >= -b / a {
                            pow(a * x + b, g)
                        } else {
                            0.0
                        }
                    }
                    2 => {
                        if x >= -b / a {
                            pow(a * x + b, g) + c
                        } else {
                            c
                        }
                    }
                    3 => {
                        if x >= d {
                            pow(a * x + b, g)
                        } else {
                            c * x
                        }
                    }
                    _ => {
                        if x >= d {
                            pow(a * x + b, g) + e
                        } else {
                            c * x + f
                        }
                    }
                }
            }
        };
        unit(y)
    }
}
