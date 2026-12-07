//! M2's "forgetting really forgets", tied to llm (`kernel/src/mem_forgets_tests.rs`):
//! after `memory_forget`, and after forget-all on the card's Allow, the next
//! request llm sends the mock model holds the forgotten memories' word
//! nowhere, in its State line or in history, and the kernel's log book holds
//! it in no line (while the memory is kept, the model's answer repeating it
//! is readable there). The mock's probe answers where
//! it saw the word (`mock_llm::recall`). With the mock llm runs no engine; the
//! engine's half (the person's KV slots wiped at `new`) is host-tested in
//! `llmproto/src/local/forget.rs`.

use super::agent::{DATA, KEEP_RUNNING_MIB};
use super::{TestCase, case};
use std::time::Duration;

pub(super) const CASES: &[TestCase] = &[TestCase {
    expect: &[
        "mem-forgets: with the memory kept, the log book held the word in no line",
        "mem-forgets: a kept memory's word reached the model in the State line and history",
        "mem-forgets: with the memory kept, the model's answer was readable in the log book",
        "mem-forgets: after memory_forget, the model's next request held the word nowhere",
        "mem-forgets: after memory_forget, the log book held the word in no line",
        "mem-forgets: the echo typed in the Terminal was answered",
        "mem-forgets: the card's Allow forgot both memories",
        "mem-forgets: after forget-all, the model's next request held the word nowhere",
        "mem-forgets: after forget-all, the log book held the word in no line",
        "mem-forgets: a forgotten memory's word reached the model in no later request, after memory_forget and after forget-all on the card",
    ],
    data: Some(DATA),
    memory_mib: Some(KEEP_RUNNING_MIB),
    min_timeout: Some(Duration::from_secs(300)),
    ..case("mem-forgets", "test=mem-forgets")
}];
