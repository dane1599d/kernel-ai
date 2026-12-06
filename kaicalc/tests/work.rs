//! Work is bounded by the meter, not by the input: a short input cannot make
//! the engine run long, and a long one cannot make it run past the ceiling.

use kaicalc::{Calc, Error, Limits};

/// The dearest single step: a square root of 100 digits is about 212,000.
const ONE_STEP: u64 = 300_000;

fn spent(input: &str) -> (Result<String, Error>, u64) {
    let mut c = Calc::new();
    let r = c.eval(input).map(|v| c.show(&v));
    (r, c.last_work())
}

#[test]
fn ordinary_sums_cost_little() {
    for input in [
        "1+2*3",
        "0.1+0.2",
        "(1+2)*(3+4)",
        "100+10%",
        "2^10",
        "1/3",
        "sqrt(2)",
    ] {
        let (r, work) = spent(input);
        assert!(r.is_ok(), "{input}");
        assert!(work < 300_000, "{input}: {work}");
    }
    assert_eq!(spent("1+2*3").1, 3);
}

#[test]
fn work_grows_with_input_not_faster() {
    let unit = "1.5*1.5+";
    let mut last = 0;
    for n in [10, 100, 400] {
        let input = format!("{}1", unit.repeat(n));
        let (r, work) = spent(&input);
        assert!(r.is_ok());
        assert!(work <= 64 * input.len() as u64, "{n}: {work}");
        assert!(work > last);
        last = work;
    }
}

#[test]
fn many_powers_stop_at_the_ceiling() {
    let limits = Limits::default();
    // Each is a 100-digit value taken to the 99999th power: about 17
    // squarings and up to 17 multiplies, hundreds of thousands of steps.
    let input = "1.0000001^99999+".repeat(255) + "1";
    assert!(input.len() <= limits.max_input);
    let (r, work) = spent(&input);
    assert_eq!(r, Err(Error::TooMuchWork));
    assert!(work > limits.max_work);
    assert!(work <= limits.max_work + ONE_STEP, "{work}");
}

#[test]
fn many_roots_stop_at_the_ceiling() {
    let limits = Limits::default();
    let input = "sqrt(2)+".repeat(500) + "1";
    let (r, work) = spent(&input);
    assert_eq!(r, Err(Error::TooMuchWork));
    assert!(work <= limits.max_work + ONE_STEP, "{work}");
}

#[test]
fn many_divisions_stop_at_the_ceiling() {
    let limits = Limits {
        max_work: 100_000,
        ..Limits::default()
    };
    let wide = "1.234567890123456789012345678901234567890123456789012345678901234567890123456789";
    let input = format!("1/{wide}+").repeat(40) + "1";
    let mut c = Calc::with_limits(limits);
    assert_eq!(c.eval(&input), Err(Error::TooMuchWork));
    assert!(c.last_work() <= limits.max_work + ONE_STEP);
}

#[test]
fn the_ceiling_is_the_callers() {
    let tight = Limits {
        max_work: 100,
        ..Limits::default()
    };
    let mut c = Calc::with_limits(tight);
    assert_eq!(c.eval("sqrt(2)"), Err(Error::TooMuchWork));
    assert!(c.eval("1+2").is_ok());
    let roomy = Limits {
        max_work: 1_000_000_000,
        ..Limits::default()
    };
    let input = "sqrt(2)+".repeat(500) + "1";
    assert!(Calc::with_limits(roomy).eval(&input).is_ok());
}

#[test]
fn a_far_exponent_costs_nothing() {
    // The smaller term is below the larger's digits; no 10000-digit shift.
    let (r, work) = spent("1e10000+1e-10000+1");
    assert_eq!(r.as_deref(), Ok("1e+10000"));
    assert!(work < 100, "{work}");
    let (r, work) = spent("1e-10000*1e-10000");
    assert_eq!(r.as_deref(), Ok("0"));
    assert!(work < 100, "{work}");
}

#[test]
fn work_is_the_same_each_time() {
    let input = "sqrt(2)*3^20/7+1.5%";
    assert_eq!(spent(input), spent(input));
}
