//! What llm does at the end of each step of an agent's job (ADR 0013 section 2;
//! row F3): cut the run at the time the job has left, else ask whether the
//! person's request came, at most every `every_ns`. A step is a quantum (a
//! prefill block or a token, or while llm's engine yields, a layer of either),
//! so with quanta at least `every_ns` long, every quantum's end asks, and the
//! person waits for the quantum in flight alone.

/// What to do at a step's end.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// The job's time is up: the run stops here, and the job ends.
    Cut,
    /// Ask whether a request came: one that did stops the run.
    Poll,
    /// Go on to the next step.
    Go,
}

/// A run's checks at its steps' ends, in nanoseconds of one clock.
#[derive(Clone, Debug)]
pub struct Gate {
    until_ns: u64,
    every_ns: u64,
    polled_ns: Option<u64>,
}

impl Gate {
    /// A run that may go on until `until_ns`, asking at most every `every_ns`.
    pub fn new(until_ns: u64, every_ns: u64) -> Self {
        Self {
            until_ns,
            every_ns,
            polled_ns: None,
        }
    }

    /// The check at a step that ended at `at_ns`. The first step's end asks.
    pub fn check(&mut self, at_ns: u64) -> Check {
        if at_ns >= self.until_ns {
            return Check::Cut;
        }
        match self.polled_ns {
            Some(polled) if at_ns.saturating_sub(polled) < self.every_ns => Check::Go,
            _ => {
                self.polled_ns = Some(at_ns);
                Check::Poll
            }
        }
    }

    /// Calls `stop` at a step that ended at `at_ns` when the gate asks there
    /// (at most every `every_ns`; every step with 0), and says what it said;
    /// false between asks and once cut. llm's `script_until`: the person's
    /// app round asks every 50 ms, an agent's script job at every step.
    pub fn ask(&mut self, at_ns: u64, stop: impl FnOnce() -> bool) -> bool {
        self.check(at_ns) == Check::Poll && stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    const EVERY: u64 = 50 * MS;

    /// The run is cut at the first step's end at or past its time left, and
    /// not before.
    #[test]
    fn a_run_is_cut_at_the_first_step_past_its_time() {
        let mut gate = Gate::new(1_000 * MS, EVERY);
        let mut at = 0;
        let mut cut = None;
        while cut.is_none() {
            at += 75 * MS;
            if gate.check(at) == Check::Cut {
                cut = Some(at);
            }
        }
        assert_eq!(cut, Some(1_050 * MS));
        assert_eq!(Gate::new(0, EVERY).check(0), Check::Cut);
    }

    /// The person's request, coming at any time, is seen at the first step's
    /// end that asks: on quanta of a token on the 4B model (75 to 100 ms) or a
    /// prefill block (about 350 ms), that is the end of the quantum in flight.
    /// Shorter steps wait at most the poll's interval and one step.
    #[test]
    fn the_person_waits_for_the_quantum_in_flight_alone() {
        for step in [10 * MS, 50 * MS, 75 * MS, 100 * MS, 350 * MS] {
            for came in (0..2_000 * MS).step_by(7 * MS as usize) {
                let mut gate = Gate::new(u64::MAX, EVERY);
                let mut at = 0;
                let seen = loop {
                    at += step;
                    if gate.check(at) == Check::Poll && at >= came {
                        break at;
                    }
                };
                let waited = seen - came;
                let most = if step >= EVERY { step } else { EVERY + step };
                assert!(waited <= most, "step {step} came {came} waited {waited}");
            }
        }
    }

    /// `stop` is called at most once an interval, however many steps come,
    /// and at every step with an interval of 0.
    #[test]
    fn ask_calls_stop_at_most_once_an_interval() {
        for (every, step, most) in [(50 * MS, MS, 21), (50 * MS, 10 * MS, 21), (0, MS, 1_000)] {
            let mut gate = Gate::new(u64::MAX, every);
            let mut called = 0;
            for k in 1..=1_000 / (step / MS) {
                assert!(!gate.ask(k * step, || {
                    called += 1;
                    false
                }));
            }
            assert!(called <= most, "every {every} step {step}: {called}");
            if every == 0 {
                assert_eq!(called, 1_000);
            }
        }
        let mut gate = Gate::new(u64::MAX, 50 * MS);
        assert!(gate.ask(MS, || true));
        assert!(!gate.ask(2 * MS, || true), "not asked within the interval");
    }

    /// A prompt block's tokens come as steps together at its end. With
    /// blocks (or, while llm's engine gives way between them, layers) of at
    /// least the interval, each one's end asks, and the steps after it in the
    /// same instant do not.
    #[test]
    fn each_prompt_block_end_asks_once() {
        let every = 20 * MS;
        for block_ns in [every, 25 * MS, 135 * MS, 400 * MS] {
            let mut gate = Gate::new(u64::MAX, every);
            let mut at = 0;
            for _ in 0..50 {
                at += block_ns;
                let polls = (0..8)
                    .filter(|&token| gate.check(at + token * 1_000) == Check::Poll)
                    .count();
                assert_eq!(polls, 1, "block {block_ns}");
            }
        }
    }
}
