//! What llm takes while an agent's job runs, at a step's end: not one request
//! a look but every one queued, up to [`MAX_DRAINED`]. Each agent's poll
//! (`agent-take`, every 250 ms) waits in the same FIFO queue as the person's
//! request, and a look that answered one and went back to the job left the
//! person's act behind the rest: a whole step each, a prompt block of up to a
//! second (S13-1's run 47738626169). Now the person's request waits only for
//! the step in flight.
//!
//! The rules of [`super::while_job`] are kept: a request that stops the job
//! ends the look and is left for the main loop, and nothing after it is taken
//! (taking the next would fail the one left unanswered).

/// The most requests one look answers before the job's next step, so a stream
/// of polls cannot hold the job off.
pub const MAX_DRAINED: usize = 8;

/// What one look found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Nothing queued within the wait.
    Nothing,
    /// A request answered at once; the job goes on.
    Answered,
    /// A request that stops the job, left for the main loop.
    Stops,
}

/// Looks with `look(wait_ms)`, first for `wait_ms`, then with the shortest
/// wait (`1`: a request already queued comes at once), until nothing is
/// queued, a request stops the job, or [`MAX_DRAINED`] have been answered.
/// Whether a request stops the job.
pub fn drain(wait_ms: u64, mut look: impl FnMut(u64) -> Look) -> bool {
    let mut wait = wait_ms;
    for _ in 0..MAX_DRAINED {
        match look(wait) {
            Look::Nothing => return false,
            Look::Stops => return true,
            Look::Answered => wait = 1,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::{KAI, WhileJob, while_job};
    use super::*;
    use alloc::collections::VecDeque;
    use alloc::format;
    use alloc::string::String;
    use alloc::vec::Vec;

    const GOALS: u64 = 2;
    const SEARCH: u64 = 3;
    /// The running job: `goals`' ticket 7.
    const TICKET: u64 = 7;

    /// One step's end: llm's look over `queue`, as `job_poll` makes it, with
    /// [`while_job`]'s rule; the requests answered, and whether the job stops.
    fn step_end(queue: &mut VecDeque<(u64, String)>) -> (Vec<String>, bool) {
        let mut answered = Vec::new();
        let stops = drain(1, |_| match queue.front() {
            None => Look::Nothing,
            Some((badge, text)) if while_job(*badge, text, TICKET, GOALS) == WhileJob::Stop => {
                Look::Stops
            }
            Some(_) => {
                answered.push(queue.pop_front().unwrap().1);
                Look::Answered
            }
        });
        (answered, stops)
    }

    /// S13-1's queue: both latency agents' takes came first, then the
    /// person's act. All three are seen at the step's end: the takes
    /// answered, and the act stops the job before its next step.
    #[test]
    fn two_queued_takes_and_an_act_are_answered_before_the_next_step() {
        let mut queue = VecDeque::from([
            (GOALS, String::from("agent-take 7")),
            (SEARCH, String::from("agent-take 9")),
            (KAI, String::from("act {\"line\":\"open notes\"}")),
        ]);
        let (answered, stops) = step_end(&mut queue);
        assert_eq!(answered, ["agent-take 7", "agent-take 9"]);
        assert!(stops, "the act stops the job at this step's end");
        assert_eq!(queue.len(), 1, "the act is left for the main loop");
        assert_eq!(queue[0].0, KAI);
    }

    /// The person's request first: it stops the job, and the takes behind it
    /// are not taken (they wait for the next look).
    #[test]
    fn a_request_that_stops_the_job_ends_the_look() {
        let mut queue = VecDeque::from([
            (KAI, String::from("act {\"line\":\"open notes\"}")),
            (GOALS, String::from("agent-take 7")),
        ]);
        let (answered, stops) = step_end(&mut queue);
        assert!(answered.is_empty() && stops);
        assert_eq!(queue.len(), 2);
        // The job's own `agent-stop` stops it too; another agent's take does not.
        let mut queue = VecDeque::from([
            (SEARCH, String::from("agent-take 9")),
            (GOALS, String::from("agent-stop 7")),
        ]);
        let (answered, stops) = step_end(&mut queue);
        assert_eq!(answered, ["agent-take 9"]);
        assert!(stops);
    }

    /// Polls alone are answered and the job goes on; a stream of them is cut
    /// at [`MAX_DRAINED`], so the job still gets its next step.
    #[test]
    fn polls_are_answered_and_the_job_goes_on_after_at_most_eight() {
        let mut queue: VecDeque<(u64, String)> = (0..MAX_DRAINED + 3)
            .map(|n| (SEARCH, format!("agent-take {n}")))
            .collect();
        let (answered, stops) = step_end(&mut queue);
        assert_eq!(answered.len(), MAX_DRAINED);
        assert!(!stops);
        assert_eq!(queue.len(), 3);
        let (answered, stops) = step_end(&mut VecDeque::from([(KAI, String::from("health"))]));
        assert_eq!(answered, ["health"]);
        assert!(!stops);
    }

    /// The first look waits as asked; each after it only for what is queued.
    #[test]
    fn only_the_first_look_waits() {
        let mut waits = Vec::new();
        let mut left = 2;
        drain(250, |wait| {
            waits.push(wait);
            if left == 0 {
                return Look::Nothing;
            }
            left -= 1;
            Look::Answered
        });
        assert_eq!(waits, [250, 1, 1]);
    }
}
