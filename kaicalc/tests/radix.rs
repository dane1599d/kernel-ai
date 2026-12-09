//! Programmer mode: entry, display, the operations, and the refusals.

extern crate std;
use kaicalc::radix::{Error, MAX_INPUT, Mode, Radix, Width, Word};

const WIDTHS: [Width; 4] = [Width::W8, Width::W16, Width::W32, Width::W64];

fn u(w: Width) -> Mode {
    Mode::new(w, false)
}
fn s(w: Width) -> Mode {
    Mode::new(w, true)
}
fn w(text: &str, radix: Radix, mode: Mode) -> Word {
    Word::parse(text, radix, mode).unwrap()
}
fn err(text: &str, radix: Radix, mode: Mode) -> Error {
    Word::parse(text, radix, mode).unwrap_err()
}
fn n(mode: Mode, v: i128) -> Word {
    Word::new(mode, v).unwrap()
}

#[test]
fn the_four_bases_in_and_out() {
    let m = u(Width::W32);
    let x = w("255", Radix::Dec, m);
    assert_eq!(x.format(Radix::Hex, false), "FF");
    assert_eq!(x.format(Radix::Oct, false), "377");
    assert_eq!(x.format(Radix::Bin, false), "11111111");
    assert_eq!(x.format(Radix::Dec, false), "255");
    assert_eq!(w("0xFF", Radix::Hex, m), x);
    assert_eq!(w("0Xff", Radix::Hex, m), x);
    assert_eq!(w("ff", Radix::Hex, m), x);
    assert_eq!(w("0o377", Radix::Oct, m), x);
    assert_eq!(w("377", Radix::Oct, m), x);
    assert_eq!(w("0b1111_1111", Radix::Bin, m), x);
    assert_eq!(w("1111 1111", Radix::Bin, m), x);
    assert_eq!(w("  255  ", Radix::Dec, m), x);
    assert_eq!(w("1,000", Radix::Dec, m).value(), 1000);
    assert_eq!(w("000000", Radix::Hex, m).format(Radix::Hex, false), "0");
    // A hex entry whose digits start 0b is hex, not a binary prefix.
    assert_eq!(w("0b1", Radix::Hex, m).value(), 0xb1);
}

#[test]
fn signed_entry_is_a_pattern_in_hex_and_a_number_in_decimal() {
    let m = s(Width::W8);
    assert_eq!(w("FF", Radix::Hex, m).value(), -1);
    assert_eq!(w("80", Radix::Hex, m).value(), -128);
    assert_eq!(w("-1", Radix::Dec, m).bits(), 0xff);
    assert_eq!(w("-128", Radix::Dec, m).value(), -128);
    assert_eq!(w("127", Radix::Dec, m).value(), 127);
    assert_eq!(n(m, -1).format(Radix::Hex, false), "FF");
    assert_eq!(n(m, -1).format(Radix::Dec, false), "-1");
    assert_eq!(n(m, -128).format(Radix::Bin, true), "1000 0000");
    let m = s(Width::W64);
    assert_eq!(
        w("-9223372036854775808", Radix::Dec, m).value(),
        i64::MIN.into()
    );
    assert_eq!(w("FFFFFFFFFFFFFFFF", Radix::Hex, m).value(), -1,);
    assert_eq!(w("-0", Radix::Dec, u(Width::W8)).value(), 0);
}

#[test]
fn digits_are_grouped_for_display() {
    let m = u(Width::W64);
    let x = w("1234567890123", Radix::Dec, m);
    assert_eq!(x.format(Radix::Dec, true), "1,234,567,890,123");
    assert_eq!(x.format(Radix::Hex, true), "11F 71FB 04CB");
    assert_eq!(w("1", Radix::Dec, m).format(Radix::Bin, true), "1");
    assert_eq!(w("5", Radix::Dec, m).format(Radix::Bin, true), "101");
    assert_eq!(w("255", Radix::Dec, m).format(Radix::Oct, true), "377");
    assert_eq!(w("511", Radix::Dec, m).format(Radix::Oct, true), "777");
    assert_eq!(w("512", Radix::Dec, m).format(Radix::Oct, true), "1 000");
    assert_eq!(
        n(s(Width::W32), -1234567).format(Radix::Dec, true),
        "-1,234,567"
    );
    assert_eq!(n(s(Width::W32), -123).format(Radix::Dec, true), "-123");
    assert_eq!(n(u(Width::W64), 0).format(Radix::Hex, true), "0");
    assert_eq!(
        Word::from_bits(u(Width::W64), u64::MAX)
            .unwrap()
            .format(Radix::Bin, true),
        "1111 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111 1111"
    );
    // What is shown is read back.
    for width in WIDTHS {
        for signed in [false, true] {
            let m = Mode::new(width, signed);
            for v in [
                m.min(),
                m.min() + 1,
                if signed { -1 } else { 2 },
                0,
                1,
                m.max() - 1,
                m.max(),
            ] {
                let word = n(m, v);
                for radix in [Radix::Bin, Radix::Oct, Radix::Dec, Radix::Hex] {
                    for group in [false, true] {
                        let t = word.format(radix, group);
                        assert_eq!(Word::parse(&t, radix, m), Ok(word), "{t} {radix:?} {m:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn entries_that_are_refused() {
    let m = u(Width::W16);
    for radix in [Radix::Bin, Radix::Oct, Radix::Hex] {
        assert_eq!(err("", radix, m), Error::NoDigits);
        assert_eq!(err("   ", radix, m), Error::NoDigits);
        assert_eq!(err("_", radix, m), Error::NoDigits);
    }
    assert_eq!(err("0x", Radix::Hex, m), Error::NoDigits);
    assert_eq!(err("0X", Radix::Hex, m), Error::NoDigits);
    assert_eq!(err("0b", Radix::Bin, m), Error::NoDigits);
    assert_eq!(err("0o", Radix::Oct, m), Error::NoDigits);
    assert_eq!(err("0x ", Radix::Hex, m), Error::NoDigits);
    assert_eq!(err("", Radix::Dec, m), Error::NoDigits);
    assert_eq!(err("-", Radix::Dec, s(Width::W8)), Error::NoDigits);
    // A digit wrong for the radix.
    assert_eq!(err("102", Radix::Bin, m), Error::BadDigit('2'));
    assert_eq!(err("0b102", Radix::Bin, m), Error::BadDigit('2'));
    assert_eq!(err("8", Radix::Oct, m), Error::BadDigit('8'));
    assert_eq!(err("0o9", Radix::Oct, m), Error::BadDigit('9'));
    assert_eq!(err("12A", Radix::Dec, m), Error::BadDigit('A'));
    assert_eq!(err("1G", Radix::Hex, m), Error::BadDigit('G'));
    assert_eq!(err("0x0x1", Radix::Hex, m), Error::BadDigit('x'));
    assert_eq!(err("0b1", Radix::Oct, m), Error::BadDigit('b'));
    assert_eq!(err("1.5", Radix::Dec, m), Error::BadDigit('.'));
    assert_eq!(err("1e3", Radix::Dec, m), Error::BadDigit('e'));
    assert_eq!(err("+1", Radix::Dec, m), Error::BadDigit('+'));
    assert_eq!(err("--1", Radix::Dec, s(Width::W8)), Error::BadDigit('-'));
    assert_eq!(err("-1", Radix::Hex, s(Width::W8)), Error::BadDigit('-'));
    assert_eq!(err("1,0", Radix::Hex, m), Error::BadDigit(','));
    assert_eq!(
        err("١٢", Radix::Dec, m),
        Error::BadDigit('١'),
        "no non-ASCII digits"
    );
    assert_eq!(err("ＦＦ", Radix::Hex, m), Error::BadDigit('Ｆ'));
    assert_eq!(err("1\n2", Radix::Dec, m), Error::BadDigit('\n'));
    assert_eq!(err("0\u{0}", Radix::Dec, m), Error::BadDigit('\u{0}'));
    // A bad digit is reported even past a number too big to hold.
    let huge = alloc_digits('9', 60);
    assert_eq!(
        err(&format!("{huge}x"), Radix::Dec, m),
        Error::BadDigit('x')
    );
}

fn alloc_digits(c: char, n: usize) -> String {
    core::iter::repeat_n(c, n).collect()
}

#[test]
fn a_value_past_the_width_is_an_error_not_wrapped() {
    assert_eq!(err("256", Radix::Dec, u(Width::W8)), Error::TooBig);
    assert_eq!(w("255", Radix::Dec, u(Width::W8)).value(), 255);
    assert_eq!(err("128", Radix::Dec, s(Width::W8)), Error::TooBig);
    assert_eq!(err("-129", Radix::Dec, s(Width::W8)), Error::TooBig);
    assert_eq!(err("-1", Radix::Dec, u(Width::W8)), Error::Negative);
    assert_eq!(err("-256", Radix::Dec, u(Width::W8)), Error::Negative);
    assert_eq!(err("100", Radix::Hex, u(Width::W8)), Error::TooBig);
    assert_eq!(err("100", Radix::Hex, s(Width::W8)), Error::TooBig);
    assert_eq!(err("1FF", Radix::Hex, s(Width::W8)), Error::TooBig);
    assert_eq!(err("1 0000 0000", Radix::Bin, s(Width::W8)), Error::TooBig);
    assert_eq!(err("400", Radix::Oct, u(Width::W8)), Error::TooBig);
    assert_eq!(err("65536", Radix::Dec, u(Width::W16)), Error::TooBig);
    assert_eq!(err("4294967296", Radix::Dec, u(Width::W32)), Error::TooBig);
    assert_eq!(
        err("18446744073709551616", Radix::Dec, u(Width::W64)),
        Error::TooBig
    );
    assert_eq!(
        err("10000000000000000", Radix::Hex, u(Width::W64)),
        Error::TooBig
    );
    assert_eq!(
        err("9223372036854775808", Radix::Dec, s(Width::W64)),
        Error::TooBig
    );
    assert_eq!(
        err("-9223372036854775809", Radix::Dec, s(Width::W64)),
        Error::TooBig
    );
    // Far past a u128 too, in every base.
    for radix in [Radix::Bin, Radix::Oct, Radix::Dec, Radix::Hex] {
        let big = alloc_digits('1', 200);
        assert_eq!(err(&big, radix, u(Width::W64)), Error::TooBig);
        assert_eq!(err(&big, radix, s(Width::W8)), Error::TooBig);
    }
    // Leading zeros are not a value.
    assert_eq!(
        w(
            &format!("{}1", alloc_digits('0', 200)),
            Radix::Dec,
            u(Width::W8)
        )
        .value(),
        1
    );
    // Every width's edges.
    for width in WIDTHS {
        for signed in [false, true] {
            let m = Mode::new(width, signed);
            assert_eq!(Word::new(m, m.max()).unwrap().value(), m.max());
            assert_eq!(Word::new(m, m.min()).unwrap().value(), m.min());
            assert_eq!(Word::new(m, m.max() + 1), Err(Error::TooBig));
            let below = Word::new(m, m.min() - 1);
            assert_eq!(
                below,
                Err(if signed {
                    Error::TooBig
                } else {
                    Error::Negative
                })
            );
            assert_eq!(Word::new(m, i128::MAX), Err(Error::TooBig));
            assert_eq!(Word::from_bits(m, u64::MAX).is_ok(), width == Width::W64);
        }
    }
}

#[test]
fn an_entry_over_the_input_cap_is_refused_unread() {
    let m = u(Width::W64);
    let long = alloc_digits('1', MAX_INPUT + 1);
    assert_eq!(err(&long, Radix::Bin, m), Error::TooLong);
    let long = alloc_digits('x', 1 << 20);
    assert_eq!(err(&long, Radix::Hex, m), Error::TooLong);
    assert_eq!(
        err(&alloc_digits(' ', MAX_INPUT + 1), Radix::Dec, m),
        Error::TooLong
    );
    // At the cap it is read: 64 bits with spaces and a prefix fit.
    let ok = format!("0b{}", alloc_digits('1', 64));
    assert_eq!(w(&ok, Radix::Bin, m).bits(), u64::MAX);
    assert!(Word::parse(&alloc_digits('0', MAX_INPUT), Radix::Dec, m).is_ok());
}

#[test]
fn the_bitwise_operations() {
    for width in WIDTHS {
        for signed in [false, true] {
            let m = Mode::new(width, signed);
            let a = w(
                "A5A5A5A5A5A5A5A5"[16 - width.bits() as usize / 4..].into(),
                Radix::Hex,
                m,
            );
            let b = w(
                "0F0F0F0F0F0F0F0F"[16 - width.bits() as usize / 4..].into(),
                Radix::Hex,
                m,
            );
            assert_eq!(a.and(&b).unwrap().bits(), a.bits() & b.bits());
            assert_eq!(a.or(&b).unwrap().bits(), a.bits() | b.bits());
            assert_eq!(a.xor(&b).unwrap().bits(), a.bits() ^ b.bits());
            assert_eq!(
                a.not().bits(),
                !a.bits() & Word::from_bits(m, 0).unwrap().not().bits()
            );
            assert_eq!(a.not().not(), a);
            assert_eq!(a.xor(&a).unwrap().bits(), 0);
        }
    }
    let m = u(Width::W8);
    assert_eq!(w("F0", Radix::Hex, m).not().bits(), 0x0f);
    assert_eq!(Word::zero(m).not().bits(), 0xff);
    assert_eq!(Word::zero(s(Width::W8)).not().value(), -1);
    assert_eq!(
        Word::zero(m).and(&Word::zero(s(Width::W8))),
        Err(Error::Mismatch)
    );
    assert_eq!(
        Word::zero(u(Width::W8)).or(&Word::zero(u(Width::W16))),
        Err(Error::Mismatch)
    );
}

#[test]
fn shifts() {
    let m = u(Width::W8);
    let x = w("81", Radix::Hex, m);
    assert_eq!(x.shl(0).unwrap(), x);
    assert_eq!(x.shl(1).unwrap().bits(), 0x02);
    assert_eq!(x.shl(7).unwrap().bits(), 0x80);
    assert_eq!(x.shr(1).unwrap().bits(), 0x40);
    assert_eq!(x.shr(7).unwrap().bits(), 0x01);
    let sx = w("81", Radix::Hex, s(Width::W8));
    assert_eq!(sx.value(), -127);
    assert_eq!(sx.shr(1).unwrap().value(), -64, "arithmetic");
    assert_eq!(sx.shr(7).unwrap().value(), -1);
    assert_eq!(sx.shr_logical(1).unwrap().bits(), 0x40);
    assert_eq!(sx.shl(1).unwrap().value(), 2, "the sign shifts out");
    assert_eq!(
        w("40", Radix::Hex, s(Width::W8)).shl(1).unwrap().value(),
        -128
    );
    // The width and past it, and below zero.
    for width in WIDTHS {
        for signed in [false, true] {
            let m = Mode::new(width, signed);
            let x = n(m, 1);
            let b = i64::from(width.bits());
            for f in [Word::shl, Word::shr, Word::shr_logical] {
                assert!(f(&x, b - 1).is_ok());
                assert_eq!(f(&x, b), Err(Error::ShiftTooFar));
                assert_eq!(f(&x, b + 1), Err(Error::ShiftTooFar));
                assert_eq!(
                    f(&x, 64),
                    if width == Width::W64 {
                        Err(Error::ShiftTooFar)
                    } else {
                        f(&x, 64)
                    }
                );
                assert_eq!(f(&x, i64::MAX), Err(Error::ShiftTooFar));
                assert_eq!(f(&x, -1), Err(Error::NegativeShift));
                assert_eq!(f(&x, i64::MIN), Err(Error::NegativeShift));
            }
        }
    }
    assert_eq!(Word::zero(u(Width::W64)).shl(64), Err(Error::ShiftTooFar));
    assert_eq!(Word::zero(u(Width::W64)).shl(63).unwrap().bits(), 0);
}

#[test]
fn rotates() {
    let m = u(Width::W8);
    let x = w("81", Radix::Hex, m);
    assert_eq!(x.rotl(1).unwrap().bits(), 0x03);
    assert_eq!(x.rotr(1).unwrap().bits(), 0xC0);
    assert_eq!(x.rotl(8).unwrap(), x, "a whole turn");
    assert_eq!(x.rotr(8).unwrap(), x);
    assert_eq!(x.rotl(9).unwrap(), x.rotl(1).unwrap());
    assert_eq!(x.rotr(9).unwrap(), x.rotr(1).unwrap());
    assert_eq!(x.rotl(i64::MAX).unwrap(), x.rotl(i64::MAX % 8).unwrap());
    assert_eq!(x.rotl(-1), Err(Error::NegativeShift));
    assert_eq!(x.rotr(-1), Err(Error::NegativeShift));
    assert_eq!(x.rotr(i64::MIN), Err(Error::NegativeShift));
    for width in WIDTHS {
        let m = Mode::new(width, false);
        let x =
            Word::from_bits(m, 0x1234_5678_9ABC_DEF1 & (u64::MAX >> (64 - width.bits()))).unwrap();
        for k in 0..=130 {
            assert_eq!(x.rotl(k).unwrap().rotr(k).unwrap(), x);
            assert_eq!(
                x.rotl(k).unwrap().bits().count_ones(),
                x.bits().count_ones()
            );
        }
    }
    let x = w("8000000000000001", Radix::Hex, u(Width::W64));
    assert_eq!(x.rotl(1).unwrap().bits(), 3);
    assert_eq!(x.rotl(64).unwrap(), x);
}

#[test]
fn arithmetic_is_checked_and_wraps_only_when_asked() {
    let m = u(Width::W8);
    let (a, b) = (n(m, 200), n(m, 100));
    assert_eq!(a.add(&b), Err(Error::Overflow));
    assert_eq!(a.wrapping_add(&b).unwrap().value(), 44);
    assert_eq!(b.sub(&a), Err(Error::Overflow));
    assert_eq!(b.wrapping_sub(&a).unwrap().value(), 156);
    assert_eq!(a.mul(&b), Err(Error::Overflow));
    assert_eq!(a.wrapping_mul(&b).unwrap().value(), (20_000 % 256) as i128);
    assert_eq!(a.sub(&b).unwrap().value(), 100);
    let m = s(Width::W8);
    assert_eq!(n(m, 100).add(&n(m, 28)), Err(Error::Overflow));
    assert_eq!(n(m, 100).add(&n(m, 27)).unwrap().value(), 127);
    assert_eq!(n(m, -100).sub(&n(m, 29)), Err(Error::Overflow));
    assert_eq!(n(m, 100).wrapping_add(&n(m, 28)).unwrap().value(), -128);
    assert_eq!(n(m, -128).mul(&n(m, -1)), Err(Error::Overflow));
    assert_eq!(n(m, -128).wrapping_mul(&n(m, -1)).unwrap().value(), -128);
    let m = s(Width::W64);
    assert_eq!(n(m, i64::MAX.into()).add(&n(m, 1)), Err(Error::Overflow));
    assert_eq!(
        n(m, i64::MIN.into()).mul(&n(m, i64::MIN.into())),
        Err(Error::Overflow)
    );
    let m = u(Width::W64);
    assert_eq!(
        n(m, u64::MAX.into()).mul(&n(m, u64::MAX.into())),
        Err(Error::Overflow)
    );
    assert_eq!(
        n(m, u64::MAX.into())
            .wrapping_add(&n(m, 2))
            .unwrap()
            .value(),
        1
    );
    // negate
    assert_eq!(n(s(Width::W8), 5).neg().unwrap().value(), -5);
    assert_eq!(n(s(Width::W8), -128).neg(), Err(Error::Overflow));
    assert_eq!(n(u(Width::W8), 5).neg(), Err(Error::Negative));
    assert_eq!(n(u(Width::W8), 0).neg().unwrap().value(), 0);
    assert_eq!(
        n(s(Width::W8), 1).add(&n(s(Width::W16), 1)),
        Err(Error::Mismatch)
    );
}

#[test]
fn divide_and_modulo() {
    let m = s(Width::W8);
    assert_eq!(n(m, 7).div(&n(m, 2)).unwrap().value(), 3);
    assert_eq!(n(m, -7).div(&n(m, 2)).unwrap().value(), -3, "toward zero");
    assert_eq!(n(m, 7).div(&n(m, -2)).unwrap().value(), -3);
    assert_eq!(
        n(m, -7).rem(&n(m, 3)).unwrap().value(),
        -1,
        "the dividend's sign"
    );
    assert_eq!(n(m, 7).rem(&n(m, -3)).unwrap().value(), 1);
    assert_eq!(n(m, 7).rem(&n(m, 7)).unwrap().value(), 0);
    assert_eq!(n(m, 3).rem(&n(m, 7)).unwrap().value(), 3);
    // By zero.
    for width in WIDTHS {
        for signed in [false, true] {
            let m = Mode::new(width, signed);
            assert_eq!(n(m, 5).div(&Word::zero(m)), Err(Error::DivideByZero));
            assert_eq!(n(m, 5).rem(&Word::zero(m)), Err(Error::DivideByZero));
            assert_eq!(Word::zero(m).div(&Word::zero(m)), Err(Error::DivideByZero));
            assert_eq!(Word::zero(m).rem(&Word::zero(m)), Err(Error::DivideByZero));
            assert_eq!(Word::zero(m).div(&n(m, 3)).unwrap().value(), 0);
        }
    }
    // The least value over -1: the quotient does not fit.
    for width in WIDTHS {
        let m = s(width);
        let min = n(m, m.min());
        let minus_one = n(m, -1);
        assert_eq!(min.div(&minus_one), Err(Error::Overflow), "{width:?}");
        assert_eq!(min.rem(&minus_one).unwrap().value(), 0);
        assert_eq!(min.div(&n(m, 1)).unwrap(), min);
        assert_eq!(n(m, m.max()).div(&minus_one).unwrap().value(), -m.max());
        let un = u(width);
        assert_eq!(n(un, un.max()).div(&n(un, 1)).unwrap().value(), un.max());
        assert_eq!(n(un, un.max()).rem(&n(un, 2)).unwrap().value(), 1);
    }
    assert_eq!(
        n(s(Width::W8), 1).div(&n(s(Width::W16), 1)),
        Err(Error::Mismatch)
    );
}

#[test]
fn converting_between_modes_never_wraps() {
    let x = n(u(Width::W16), 300);
    assert_eq!(x.convert(u(Width::W8)), Err(Error::TooBig));
    assert_eq!(x.convert(s(Width::W16)).unwrap().value(), 300);
    assert_eq!(x.convert(u(Width::W32)).unwrap().value(), 300);
    assert_eq!(
        n(s(Width::W8), -1).convert(u(Width::W8)),
        Err(Error::Negative)
    );
    assert_eq!(
        n(s(Width::W8), -1).convert(s(Width::W64)).unwrap().value(),
        -1
    );
    assert_eq!(
        n(u(Width::W8), 255).convert(s(Width::W8)),
        Err(Error::TooBig)
    );
    assert_eq!(
        n(u(Width::W64), u64::MAX.into()).convert(s(Width::W64)),
        Err(Error::TooBig)
    );
    assert_eq!(n(s(Width::W8), 5).set_bits(), [0, 2]);
    assert_eq!(n(s(Width::W8), -1).set_bits().len(), 8);
}
