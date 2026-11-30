//! The `llm_answer` fuzz target's body (P8 row 1; P5 plan section 6): the
//! `act` wire back from the llm service, which the shell reads as a call or an
//! error (`llmproto::act::decode_answer`, and `act::parse` for a bare call), and
//! an HTTP response from a model server (`llmproto::http::parse_response`, open
//! and closed). `fuzz_targets/llm_answer.rs` calls [`llm_answer`] with
//! libFuzzer's input, as the text it decodes to and as raw bytes. The body lives
//! here and not in llmproto's tests, which are a model path; the corpus seeds
//! are the files in `fuzz/seeds/llm_answer/`.
//!
//! What it holds: a call that reads writes back (`Call::text`) and reads the same,
//! an answer that decodes encodes to one that decodes the same, a closed
//! connection always gets an answer, and a body is never over the limit.

#![allow(dead_code)]

use llmproto::act;
use llmproto::http::{self, MAX_RESPONSE, ParseError};

pub fn llm_answer(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Ok(call) = act::parse(&text) {
        assert_eq!(act::parse(&call.text()), Ok(call));
    }
    let answer = act::decode_answer(&text);
    // What decodes encodes to what decodes the same.
    assert_eq!(act::decode_answer(&act::encode_answer(&answer)), answer);
    for closed in [false, true] {
        match http::parse_response(data, closed) {
            Ok(response) => assert!(response.body.len() <= data.len().min(MAX_RESPONSE)),
            Err(ParseError::Incomplete) => assert!(!closed, "a closed connection waits"),
            Err(_) => {}
        }
    }
}
