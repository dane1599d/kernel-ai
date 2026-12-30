//! What a request that stops an agent's job waits for (S13-1): the job looks
//! for one only at a step's end, so it waits out the step in flight. A
//! [`StepClock`] keeps that step's kind and length, and when the job last
//! looked and found none, so llm's `hold_log` line can tell a long step from
//! a request that came late.

/// What an agent's job was doing in a step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepKind {
    /// Finding the part of its prompt the cache holds.
    Cache,
    /// A block of its prompt (up to `infer::PREFILL_TOKENS` tokens) going
    /// through the model: one step per token after it, the first carrying
    /// the block's time.
    Prompt,
    /// A token of its answer.
    Token,
    /// A layer of a prompt block or answer token: llm's engine gives way
    /// between layers while an agent's job runs, so the next layer's start is
    /// a step's end too. A block's or token's own step then carries its last
    /// layer's time.
    Layer,
    /// A step of a job whose steps llm doesn't see one by one (`act`,
    /// `script`).
    Step,
}

impl StepKind {
    /// The kind in a log line's words.
    pub fn words(self) -> &'static str {
        match self {
            StepKind::Cache => "cache lookup",
            StepKind::Prompt => "prompt block",
            StepKind::Token => "answer token",
            StepKind::Layer => "model layer",
            StepKind::Step => "step",
        }
    }
}

/// The step that ended last, when a request was seen at its end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    pub kind: StepKind,
    /// How long the step took, in ns.
    pub step_ns: u64,
    /// How long before the step's end the job last looked and found no
    /// request, in ns: the request came within this.
    pub since_look_ns: u64,
}

/// The steps of one run of an agent's job, on llm's clock.
#[derive(Clone, Copy, Debug)]
pub struct StepClock {
    ended_ns: u64,
    looked_ns: u64,
    last: Seen,
}

/// A prompt step this soon after the one before is the rest of its block,
/// which ran at once.
const SAME_BLOCK_NS: u64 = 1_000_000;

impl StepClock {
    /// A run that began at `now_ns`, having looked then.
    pub fn new(now_ns: u64) -> Self {
        StepClock {
            ended_ns: now_ns,
            looked_ns: now_ns,
            last: Seen {
                kind: StepKind::Step,
                step_ns: 0,
                since_look_ns: 0,
            },
        }
    }

    /// A step of `kind` ended at `now_ns`. The rest of a prompt block keeps
    /// the block's time, as the step that ended last.
    pub fn ended(&mut self, now_ns: u64, kind: StepKind) {
        let step_ns = now_ns.saturating_sub(self.ended_ns);
        self.ended_ns = now_ns;
        let rest_of_block = kind == StepKind::Prompt
            && self.last.kind == StepKind::Prompt
            && step_ns < SAME_BLOCK_NS;
        if !rest_of_block {
            self.last.kind = kind;
            self.last.step_ns = step_ns;
        }
    }

    /// The job looked at `now_ns` and found no request.
    pub fn looked(&mut self, now_ns: u64) {
        self.looked_ns = now_ns;
    }

    /// A request was seen at `now_ns`, the end of the step that ended last.
    pub fn seen(&self, now_ns: u64) -> Seen {
        Seen {
            since_look_ns: now_ns.saturating_sub(self.looked_ns),
            ..self.last
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Seen, StepClock, StepKind};

    const MS: u64 = 1_000_000;

    #[test]
    fn a_request_seen_after_a_prompt_block_names_the_block_and_its_time() {
        let mut clock = StepClock::new(0);
        clock.ended(2 * MS, StepKind::Cache);
        clock.looked(2 * MS);
        // A 32-token block took 900 ms; its tokens' steps come at once.
        clock.ended(902 * MS, StepKind::Prompt);
        clock.ended(902 * MS + 10_000, StepKind::Prompt);
        clock.ended(902 * MS + 20_000, StepKind::Prompt);
        assert_eq!(
            clock.seen(902 * MS + 20_000),
            Seen {
                kind: StepKind::Prompt,
                step_ns: 900 * MS,
                since_look_ns: 900 * MS + 20_000,
            }
        );
    }

    #[test]
    fn the_next_block_and_a_token_are_steps_of_their_own() {
        let mut clock = StepClock::new(0);
        clock.ended(500 * MS, StepKind::Prompt);
        clock.ended(500 * MS, StepKind::Prompt);
        clock.looked(500 * MS);
        clock.ended(1_100 * MS, StepKind::Prompt);
        let seen = clock.seen(1_100 * MS);
        assert_eq!((seen.kind, seen.step_ns), (StepKind::Prompt, 600 * MS));
        assert_eq!(seen.since_look_ns, 600 * MS);
        clock.looked(1_100 * MS);
        clock.ended(1_206 * MS, StepKind::Token);
        clock.ended(1_312 * MS, StepKind::Token);
        // The job looked last at the block's end: two tokens ago.
        assert_eq!(
            clock.seen(1_312 * MS),
            Seen {
                kind: StepKind::Token,
                step_ns: 106 * MS,
                since_look_ns: 212 * MS,
            }
        );
    }

    #[test]
    fn a_request_seen_between_layers_waited_a_layer() {
        let mut clock = StepClock::new(0);
        clock.looked(0);
        // A block's layers of 15 ms each, looked between as the gate lets.
        for k in 1..=3 {
            clock.ended(k * 15 * MS, StepKind::Layer);
        }
        assert_eq!(
            clock.seen(45 * MS),
            Seen {
                kind: StepKind::Layer,
                step_ns: 15 * MS,
                since_look_ns: 45 * MS,
            }
        );
    }

    #[test]
    fn words_are_the_kinds_never_what_was_asked() {
        let words = [
            StepKind::Cache,
            StepKind::Prompt,
            StepKind::Token,
            StepKind::Layer,
            StepKind::Step,
        ]
        .map(StepKind::words);
        assert_eq!(
            words,
            [
                "cache lookup",
                "prompt block",
                "answer token",
                "model layer",
                "step"
            ]
        );
    }
}
