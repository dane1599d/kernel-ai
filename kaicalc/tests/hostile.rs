//! Input meant to hurt: every case is a named error or a value, never a panic.

use kaicalc::{Calc, Error, Limits};

fn err(input: &str) -> Error {
    match Calc::new().eval(input) {
        Err(e) => e,
        Ok(v) => panic!("{input:?} gave {v}"),
    }
}

fn show(input: &str) -> String {
    let mut c = Calc::new();
    let v = c.eval(input).unwrap_or_else(|e| panic!("{input:?}: {e:?}"));
    c.show(&v)
}

#[test]
fn nesting_past_the_cap() {
    let limits = Limits::default();
    let deep = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    assert!(Calc::new().eval(&deep(limits.max_depth)).is_ok());
    assert_eq!(err(&deep(limits.max_depth + 1)), Error::TooDeep);
    // The input ceiling is hit first for very long runs.
    assert_eq!(err(&deep(3000)), Error::TooLong);
    // Unclosed: still the depth error.
    assert_eq!(err(&"(".repeat(200)), Error::TooDeep);
    assert_eq!(err(&"-".repeat(200)), Error::TooDeep);
    assert_eq!(err(&"+".repeat(200)), Error::TooDeep);
    assert_eq!(err(&format!("{}1", "√".repeat(200))), Error::TooDeep);
    assert_eq!(err(&format!("{}2", "sqrt(".repeat(200))), Error::TooDeep);
    assert_eq!(err(&format!("1{}", "^1".repeat(200))), Error::TooDeep);
    assert_eq!(err(&format!("{}1", "2^".repeat(200))), Error::TooDeep);
    assert_eq!(err(&format!("{}1", "2^-".repeat(200))), Error::TooDeep);
}

#[test]
fn input_past_the_ceiling() {
    assert_eq!(err(&"1+".repeat(2049)), Error::TooLong);
    assert!(Calc::new().eval(&format!("{}1", "1+".repeat(2047))).is_ok());
    assert_eq!(err(&"9".repeat(4097)), Error::TooLong);
}

#[test]
fn digits_past_the_ceiling() {
    assert_eq!(err(&"9".repeat(1001)), Error::TooManyDigits);
    assert_eq!(
        err(&format!("0.{}", "1".repeat(1000))),
        Error::TooManyDigits
    );
    assert_eq!(
        err(&format!("1+{}", "9".repeat(1001))),
        Error::TooManyDigits
    );
    // 1000 digits are read, and kept to 100.
    assert_eq!(show(&"9".repeat(1000)), "1e+1000");
    assert_eq!(show(&format!("0.{}", "0".repeat(998) + "1")), "1e-999");
}

#[test]
fn exponents_past_the_ceiling() {
    assert_eq!(err("2^100000"), Error::ExponentTooBig);
    assert_eq!(err("2^1000000"), Error::ExponentTooBig);
    assert_eq!(err("2^99999999999999999999"), Error::ExponentTooBig);
    assert_eq!(err("2^-99999999999999999999"), Error::ExponentTooBig);
    assert_eq!(err("9^9^9"), Error::ExponentTooBig);
    assert_eq!(err("2^1e30"), Error::ExponentTooBig);
    assert_eq!(err("1^1e1000"), Error::ExponentTooBig);
    assert_eq!(err("2^99999"), Error::Overflow);
    assert_eq!(err("10^10001"), Error::Overflow);
    assert_eq!(err("0.1^-99999"), Error::Overflow);
    assert_eq!(err("0.1^-10001"), Error::Overflow);
    assert_eq!(err("0.5^-33230"), Error::Overflow);
    assert_eq!(err("0^-1"), Error::DivideByZero);
    assert_eq!(err("1e99999999999"), Error::Overflow);
    assert_eq!(err("1e10001"), Error::Overflow);
    assert_eq!(err("1e10000*10"), Error::Overflow);
    assert_eq!(err("1e5000*1e5001"), Error::Overflow);
    assert_eq!(show("1e10000"), "1e+10000");
    assert_eq!(show("1e10000+1"), "1e+10000");
    assert_eq!(show("1e-99999999999"), "0");
    assert_eq!(show("1e-10000/10"), "0");
    assert_eq!(show("10^-9999"), "1e-9999");
    assert_eq!(show("10^-10000"), "1e-10000");
    assert_eq!(show("10^-10001"), "0");
    assert_eq!(show("10^-99999"), "0");
    assert_eq!(show("0.1^-10000"), "1e+10000");
    assert_eq!(show("0.1^10000"), "1e-10000");
    assert_eq!(show("0.1^10001"), "0");
    assert_eq!(show("0.1^99999"), "0");
    // The range is the answer's: a power may pass through values outside it.
    assert_eq!(show("0.5^-33220"), show("2^33220"));
    assert_eq!(show("0.5^33220"), "0");
    assert_eq!(show("0.5^33230"), "0");
    assert_eq!(show("(1e-5000)^-2"), "1e+10000");
    assert_eq!(show("(1e5000)^-2"), "1e-10000");
    assert_eq!(err("(1e5000)^2.0000001"), Error::NotWhole);
    assert_eq!(err("(1e-5001)^-2"), Error::Overflow);
    assert_eq!(show("(1e5001)^-2"), "0");
    assert_eq!(show("1.0000001^99999"), "1.0100500655741364503810290217396");
}

#[test]
fn undefined_arithmetic() {
    for input in [
        "1/0",
        "0/0",
        "1/(1-1)",
        "5%/0",
        "0^-1",
        "1/0.000",
        "2/(3-3)^2",
        "1/0%",
    ] {
        assert_eq!(err(input), Error::DivideByZero, "{input}");
    }
    for input in ["0^0", "sqrt(-1)", "√(0-4)", "sqrt(1-2)", "(0-1)^0*0^0"] {
        assert!(matches!(err(input), Error::Domain(_)), "{input}");
    }
    for input in ["2^0.5", "2^(1/3)", "2^1.5", "2^-0.5", "2^(0.1+0.2)"] {
        assert_eq!(err(input), Error::NotWhole, "{input}");
    }
    assert_eq!(show("2^1.0"), "2");
    assert_eq!(show("2^(4/2)"), "4");
}

#[test]
fn malformed_input_is_named() {
    let table = [
        ("", Error::Empty),
        ("   ", Error::Empty),
        ("\t\n", Error::Empty),
        ("1+", Error::UnexpectedEnd),
        ("1++", Error::UnexpectedEnd),
        ("(1", Error::UnexpectedEnd),
        ("(", Error::UnexpectedEnd),
        ("sqrt", Error::UnexpectedEnd),
        ("sqrt(", Error::UnexpectedEnd),
        ("√", Error::UnexpectedEnd),
        ("2^", Error::UnexpectedEnd),
        ("1/", Error::UnexpectedEnd),
        ("1)", Error::Syntax(1)),
        (")", Error::Syntax(0)),
        ("()", Error::Syntax(1)),
        ("1 2", Error::Syntax(2)),
        ("*3", Error::Syntax(0)),
        ("1+*2", Error::Syntax(2)),
        ("1..2", Error::Syntax(2)),
        ("1.2.3", Error::Syntax(3)),
        (".", Error::Syntax(0)),
        ("%", Error::Syntax(0)),
        ("1e", Error::Syntax(1)),
        ("1e+", Error::Syntax(1)),
        ("1e5e5", Error::Syntax(3)),
        ("sqrt 4", Error::Syntax(5)),
        ("ans2", Error::Syntax(3)),
        ("1,5", Error::Syntax(1)),
        ("π", Error::Syntax(0)),
        ("1 + π", Error::Syntax(4)),
        ("2(3)", Error::Syntax(1)),
        ("abc", Error::UnknownName),
        ("sin(1)", Error::UnknownName),
        ("1+x", Error::UnknownName),
        ("\u{0}", Error::Syntax(0)),
        ("1\u{0}", Error::Syntax(1)),
    ];
    for (input, want) in table {
        assert_eq!(err(input), want, "{input:?}");
    }
}

#[test]
fn a_failure_changes_nothing() {
    let mut c = Calc::new();
    c.eval("7").unwrap();
    c.run("m+").unwrap();
    for bad in ["1/0", "(", "2^0.5", "9".repeat(5000).as_str()] {
        assert!(c.eval(bad).is_err());
        assert_eq!(c.show(c.answer()), "7");
        assert_eq!(c.show(c.memory()), "7");
    }
    // Memory that would overflow stays as it was.
    c.eval("1e10000").unwrap();
    c.run("m+").unwrap();
    assert_eq!(c.run("m+"), Ok(c.memory().clone()));
    c.eval("9e10000").unwrap();
    let before = c.memory().clone();
    assert_eq!(c.run("m+"), Err(Error::Overflow));
    assert_eq!(c.memory(), &before);
}

/// Every prefix of a long, valid expression is a value or a named error.
#[test]
fn every_prefix_and_every_damage() {
    let good = "-(1.5+2.25)*3^2/4-√(16)+sqrt(2)%+10%+ans*mr-2^-3+1e3-.5/0.25";
    assert!(Calc::new().eval(good).is_ok());
    for end in 0..=good.len() {
        if good.is_char_boundary(end) {
            let _ = Calc::new().eval(&good[..end]);
        }
    }
    let swaps = b"0123456789.()+-*/^%e xX_\x00\x7f\xc3\xe2";
    let bytes = good.as_bytes();
    for at in 0..bytes.len() {
        for s in swaps {
            let mut damaged = bytes.to_vec();
            damaged[at] = *s;
            if let Ok(text) = core::str::from_utf8(&damaged) {
                let _ = Calc::new().eval(text);
            }
        }
    }
}

/// A walk over short strings of the grammar's own pieces.
#[test]
fn short_strings_of_tokens() {
    let tokens = [
        "1", "25", "0", "9", ".", "2.5", "(", ")", "+", "-", "*", "/", "^", "%", "√", "sqrt",
        "ans", "mr", "e", "e5", " ", "×", "÷", "−",
    ];
    let mut state = 0x2545_f491_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    // A tight meter, so the walk reaches the ceiling as well as values.
    let limits = Limits {
        max_work: 400,
        ..Limits::default()
    };
    let mut c = Calc::with_limits(limits);
    let (mut oks, mut tripped) = (0, 0);
    for _ in 0..20_000 {
        let n = 1 + next() % 14;
        let text: String = (0..n)
            .map(|_| tokens[(next() % tokens.len() as u64) as usize])
            .collect();
        match c.eval(&text) {
            Ok(_) => {
                oks += 1;
                assert!(c.last_work() <= limits.max_work, "{text}");
            }
            Err(Error::TooMuchWork) => {
                tripped += 1;
                assert!(c.last_work() > limits.max_work, "{text}");
            }
            Err(_) => {}
        }
    }
    assert!(oks > 100, "the walk should reach some values: {oks}");
    assert!(tripped > 10, "the walk should reach the ceiling: {tripped}");
}

#[test]
fn a_padded_line_is_too_long() {
    let mut c = Calc::new();
    let padded = format!("m+{}", " ".repeat(5000));
    assert_eq!(c.run(&padded), Err(Error::TooLong));
    assert_eq!(
        c.run(&format!("{}m+", " ".repeat(4000))),
        Ok(c.memory().clone())
    );
}
