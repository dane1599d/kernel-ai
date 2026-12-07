//! Expression vectors, the precedence table, percent, memory, rounding.

use kaicalc::{Calc, Dec, Error, Limits};

fn show(input: &str) -> String {
    let mut c = Calc::new();
    let v = c.eval(input).unwrap_or_else(|e| panic!("{input}: {e:?}"));
    c.show(&v)
}

fn check(table: &[(&str, &str)]) {
    for (input, want) in table {
        assert_eq!(show(input), *want, "{input}");
    }
}

#[test]
fn decimal_is_exact() {
    check(&[
        ("0.1+0.2", "0.3"),
        ("0.3-0.1", "0.2"),
        ("0.1*3", "0.3"),
        ("1.1*1.1", "1.21"),
        ("0.7+0.1", "0.8"),
        ("4.35*100", "435"),
        ("1-0.9", "0.1"),
        ("123456789.123456789*1000000000", "123456789123456789"),
        ("99999999999999999999+1", "100000000000000000000"),
        ("0.000001", "0.000001"),
        ("5.", "5"),
        (".5", "0.5"),
        ("007", "7"),
        ("1.50", "1.5"),
        ("-0", "0"),
        ("0-0", "0"),
    ]);
}

#[test]
fn precedence_table() {
    check(&[
        ("2+3*4", "14"),
        ("(2+3)*4", "20"),
        ("2*3+4", "10"),
        ("10-4-3", "3"),
        ("100/10/5", "2"),
        ("2*3/4", "1.5"),
        ("2+3*4^2", "50"),
        ("-2^2", "-4"),
        ("(-2)^2", "4"),
        ("2^3^2", "512"),
        ("2^-2", "0.25"),
        ("2^(1+2)", "8"),
        ("-3+5", "2"),
        ("--3", "3"),
        ("+3", "3"),
        ("3--3", "6"),
        ("2*-3", "-6"),
        ("8/2*(2+2)", "16"),
        ("√16+1", "5"),
        ("√(9+16)", "5"),
        ("sqrt(16)*2", "8"),
        ("√√16", "2"),
        ("2×3÷4", "1.5"),
        ("5−2", "3"),
        ("  7 +  8 ", "15"),
        ("(((4)))", "4"),
    ]);
}

#[test]
fn percent_as_windows_does_it() {
    check(&[
        ("50%", "0.5"),
        ("50+10%", "55"),
        ("50-10%", "45"),
        ("200*10%", "20"),
        ("200/10%", "2000"),
        ("100+10+10%", "121"),
        ("100+10%+10%", "121"),
        ("100-50%", "50"),
        ("100+(10%)", "100.1"),
        ("100+5*10%", "100.5"),
        ("100+-10%", "90"),
        ("100+10%%", "100.1"),
        ("(100+10)%", "1.1"),
        ("10%*200", "20"),
        ("0+5%", "0"),
        ("200+10%*2", "200.2"),
    ]);
}

#[test]
fn division_and_roots() {
    check(&[
        ("10/4", "2.5"),
        ("1/3", "0.33333333333333333333333333333333"),
        ("2/3", "0.66666666666666666666666666666667"),
        ("1/3*3", "1"),
        ("1/7*7", "1"),
        ("1/8", "0.125"),
        ("sqrt(2)", "1.4142135623730950488016887242097"),
        ("sqrt(0.25)", "0.5"),
        ("sqrt(1000000)", "1000"),
        ("sqrt(0)", "0"),
        ("sqrt(2)*sqrt(2)", "2"),
        ("1e1/3", "3.3333333333333333333333333333333"),
    ]);
}

#[test]
fn powers() {
    check(&[
        ("2^10", "1024"),
        ("2^0", "1"),
        ("0^5", "0"),
        ("1.1^2", "1.21"),
        ("10^-3", "0.001"),
        ("(-2)^3", "-8"),
        ("(-2)^-3", "-0.125"),
        ("3^4^0", "3"),
        ("2^30", "1073741824"),
        ("1.5^2", "2.25"),
        ("2^100", "1267650600228229401496703205376"),
    ]);
}

#[test]
fn scientific_literals() {
    check(&[
        ("1e3", "1000"),
        ("1.5E3", "1500"),
        ("25e-2", "0.25"),
        ("1e+2", "100"),
        ("1e30", "1000000000000000000000000000000"),
        ("1e40", "1e+40"),
        ("1e-6", "0.000001"),
        ("1e-7", "1e-7"),
        ("1.5e40", "1.5e+40"),
        ("-2.5e-9", "-2.5e-9"),
        ("1e-99999", "0"),
    ]);
}

#[test]
fn rounding_at_the_precision_edge() {
    let mut c = Calc::new();
    let at = |c: &mut Calc, p: usize, input: &str| {
        c.set_precision(p);
        let v = c.eval(input).unwrap();
        c.show(&v)
    };
    assert_eq!(at(&mut c, 3, "2/3"), "0.667");
    assert_eq!(at(&mut c, 3, "1/3"), "0.333");
    assert_eq!(at(&mut c, 1, "2.5"), "3");
    assert_eq!(at(&mut c, 1, "-2.5"), "-3");
    assert_eq!(at(&mut c, 1, "2.4"), "2");
    assert_eq!(at(&mut c, 3, "0.9995"), "1");
    assert_eq!(at(&mut c, 3, "999.5"), "1e+3");
    assert_eq!(at(&mut c, 4, "999.5"), "999.5");
    assert_eq!(at(&mut c, 3, "123456"), "1.23e+5");
    assert_eq!(at(&mut c, 6, "123456"), "123456");
    assert_eq!(at(&mut c, 2, "0.000149"), "0.00015");
    // The ceiling: 100 digits, however many are asked for.
    c.set_precision(5000);
    assert_eq!(c.precision(), 100);
    c.set_precision(0);
    assert_eq!(c.precision(), 1);
    c.set_precision(100);
    let third = c.eval("1/3").unwrap();
    assert_eq!(c.show(&third), format!("0.{}", "3".repeat(100)));
    // The guard digits: at 100 shown, the work done past them cannot show.
    assert_eq!(at(&mut c, 100, "1/3*3"), "1");
    assert_eq!(at(&mut c, 100, "sqrt(2)*sqrt(2)"), "2");
    assert_eq!(at(&mut c, 100, "1/7*7"), "1");
    c.set_precision(100);
    // A working result is kept in 128 digits whatever is shown.
    let big = c.eval("1.0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001").unwrap();
    assert_eq!(c.show(&big), "1");
    // The shown digits are a view; the value is not cut.
    c.set_precision(2);
    let v = c.eval("1/3*3").unwrap();
    assert_eq!(c.show(&v), "1");
}

#[test]
fn memory_and_last_answer() {
    let mut c = Calc::new();
    assert_eq!(c.show(c.memory()), "0");
    c.eval("2+3").unwrap();
    assert_eq!(c.show(c.answer()), "5");
    let m = c.run("m+").unwrap();
    assert_eq!(c.show(&m), "5");
    c.eval("ans*2").unwrap();
    assert_eq!(c.show(c.answer()), "10");
    c.run("M+").unwrap();
    assert_eq!(c.show(c.memory()), "15");
    c.eval("4").unwrap();
    c.run("m-").unwrap();
    assert_eq!(c.show(c.memory()), "11");
    let v = c.run("mr + 1").unwrap();
    assert_eq!(c.show(&v), "12");
    let v = c.run("MR").unwrap();
    assert_eq!(c.show(&v), "11");
    assert_eq!(c.show(c.answer()), "11");
    let v = c.run("sqrt(MR-2)").unwrap();
    assert_eq!(c.show(&v), "3");
    let m = c.run("mc").unwrap();
    assert_eq!(c.show(&m), "0");
    assert_eq!(c.show(c.memory()), "0");
    // A failure leaves the answer alone.
    assert_eq!(c.run("1/0"), Err(Error::DivideByZero));
    assert_eq!(c.show(c.answer()), "3");
}

#[test]
fn first_answer_is_zero() {
    let mut c = Calc::new();
    assert_eq!(c.eval("ans+1").map(|v| v.to_string()), Ok("1".into()));
    assert_eq!(Calc::new().eval("mr").unwrap(), Dec::zero());
}

#[test]
fn display_and_equality() {
    assert_eq!(
        Calc::new().eval("0.10").unwrap(),
        Calc::new().eval("0.1").unwrap()
    );
    assert_eq!(
        Calc::new().eval("1/3").unwrap().to_string(),
        "0.33333333333333333333333333333333"
    );
    assert!(Calc::new().eval("-1").unwrap().is_negative());
    assert!(!Calc::new().eval("0*-1").unwrap().is_negative());
    assert_eq!(Error::DivideByZero.to_string(), "cannot divide by zero");
}

#[test]
fn small_limits_are_honoured() {
    let mut c = Calc::with_limits(Limits {
        max_input: 10,
        max_depth: 2,
        max_work: 1000,
    });
    assert_eq!(c.eval("1+2+3+4+5+6"), Err(Error::TooLong));
    assert_eq!(c.eval("(((1)))"), Err(Error::TooDeep));
    assert!(c.eval("(1)").is_ok());
}
