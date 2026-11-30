//! The `llm_answer` fuzz target's body (P8 row 1; P5 plan section 6): the
//! `act` wire back from the llm service, which the shell reads as a call or an
//! error (`llmproto::act::decode_answer`, and `act::parse` for a bare call), and
//! an HTTP response from a model server (`llmproto::http::parse_response`, open
//! and closed). `fuzz_targets/llm_answer.rs` calls [`llm_answer`] with
//! libFuzzer's input, as the text it decodes to and as raw bytes. The body lives
//! here and not in llmproto's tests, which are a model path; the corpus seeds
//! are the files in `fuzz/seeds/llm_answer/`.
//!
//! What it holds: a call that reads writes back (`Call::text`) and reads as
//! the same call, up to a float's last digits (see `same_call`); an answer that
//! decodes encodes to one that decodes the same, likewise; a closed connection
//! always gets an answer; and a body is never over the limit.

#![allow(dead_code)]

use llmproto::act;
use llmproto::http::{self, MAX_RESPONSE, ParseError};

pub fn llm_answer(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Ok(call) = act::parse(&text) {
        let once = act::parse(&call.text()).expect("a call that was written reads");
        assert!(same_call(&once, &call), "{call:?} read back as {once:?}");
    }
    let answer = act::decode_answer(&text);
    // What decodes encodes to what decodes the same, up to a float's ulps.
    let back = act::decode_answer(&act::encode_answer(&answer));
    match (&answer, &back) {
        (Ok(a), Ok(b)) => assert!(same_call(a, b), "{a:?} read back as {b:?}"),
        _ => assert_eq!(back, answer),
    }
    for closed in [false, true] {
        match http::parse_response(data, closed) {
            Ok(response) => assert!(response.body.len() <= data.len().min(MAX_RESPONSE)),
            Err(ParseError::Incomplete) => assert!(!closed, "a closed connection waits"),
            Err(_) => {}
        }
    }
}

/// Two calls the same, but for floats: serde_json without `float_roundtrip`
/// reads a long decimal to within an ulp or two, so a float moves by that much
/// on each write and read (fuzz run 46331511151:
/// 19999999999999903883139815726120959.5e3 read as 1.9999999999999902e37, which
/// was written and read back as 1.9999999999999905e37), and the reading is not a fixed point. llmproto is
/// a model path, so the harness allows it: the name, integers, strings and
/// bools stay exact, and a float may differ by a few ulps.
fn same_call(a: &act::Call, b: &act::Call) -> bool {
    a.name == b.name && same_map(&a.arguments, &b.arguments)
}

fn same_map(
    a: &serde_json::Map<String, serde_json::Value>,
    b: &serde_json::Map<String, serde_json::Value>,
) -> bool {
    a.len() == b.len() && a.iter().all(|(k, x)| b.get(k).is_some_and(|y| same(x, y)))
}

fn same(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    use serde_json::Value::{Array, Number, Object};
    match (a, b) {
        (Array(a), Array(b)) => a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same(x, y)),
        (Object(a), Object(b)) => same_map(a, b),
        (Number(x), Number(y)) if x.is_f64() || y.is_f64() => {
            let (x, y) = (
                x.as_f64().unwrap_or(f64::NAN),
                y.as_f64().unwrap_or(f64::NAN),
            );
            // Below the smallest normal an ulp is a fixed 5e-324, so the
            // relative bound is under one ulp there: it has an absolute floor.
            let gap = (x - y).abs();
            gap <= 4.0 * f64::EPSILON * x.abs().max(y.abs()) || gap <= 4.0 * f64::from_bits(1)
        }
        _ => a == b,
    }
}
