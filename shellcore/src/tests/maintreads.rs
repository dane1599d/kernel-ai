//! What `maint` may read of the machine through the shell (agents X1): the CPUs'
//! load and the local model's state, as one line each, and nothing in them names
//! a process. Both are `maint`'s alone, and the load is read no faster than the
//! shell can spare.

use super::agentstep::{step, with_agent};
use super::*;
use crate::maintstep::MIN_STATS_GAP_NS;
use alloc::boxed::Box;
use kabi::sched::{SchedStats, ThreadRecord};

const MAINT: u64 = 4;

/// A host with a scheduler that is `busy_permille` busy on `cpus` CPUs, a clock
/// the test moves, and the model's `health` reply as it is told.
struct MachineHost {
    clock: Cell<u64>,
    cpus: u64,
    busy_permille: Cell<u64>,
    health: RefCell<Result<String, String>>,
    windows: Cell<u32>,
}

impl MachineHost {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            clock: Cell::new(100_000_000_000),
            cpus: 2,
            busy_permille: Cell::new(0),
            health: RefCell::new(Err(String::from("llm is not answering"))),
            windows: Cell::new(0),
        })
    }
}

impl Host for MachineHost {
    fn now_ns(&self) -> u64 {
        self.clock.get()
    }
    fn interrupted(&self) -> bool {
        false
    }
    fn heap_bytes(&self) -> u64 {
        0
    }
    fn metrics(&self) -> Result<Metrics, kabi::Error> {
        Ok(Metrics::empty())
    }
    fn set_policy(&self, _: u64) -> Result<(), kabi::Error> {
        Ok(())
    }
    fn ask(&self, _: &str) -> Result<String, String> {
        Err(String::from("no"))
    }
    fn script(&self, _: &ScriptRequest) -> Result<Answer, AnswerError> {
        Err(AnswerError::Unavailable(String::from("no")))
    }
    fn audit(&self, _: &str) {}
    fn sched_stats(&self, window_ms: u64) -> Result<Box<SchedStats>, kabi::Error> {
        let mut s = Box::new(SchedStats::empty());
        s.cpus = self.cpus;
        s.now_ns = self.clock.get();
        if window_ms > 0 {
            self.windows.set(self.windows.get() + 1);
            s.window_ns = window_ms * 1_000_000;
            s.busy_ns = s.window_ns * self.cpus * self.busy_permille.get() / 1000;
            // A protected service's thread is in the rows, as it is for the shell.
            s.threads[0] = ThreadRecord {
                pid: 3,
                cpu_ns: s.busy_ns,
                ..ThreadRecord::default()
            };
            s.count = 1;
        }
        Ok(s)
    }
    fn model_health(&self) -> Result<String, String> {
        self.health.borrow().clone()
    }
}

fn shell_on(host: &Rc<MachineHost>) -> Shell {
    Shell::new(Rc::clone(host) as Rc<dyn Host>, DEFAULT_CONFIG)
}

#[test]
fn the_load_is_one_number_over_all_cpus_and_no_process_is_in_it() {
    let host = MachineHost::new();
    host.busy_permille.set(730);
    let mut shell = shell_on(&host);
    assert_eq!(step(&mut shell, MAINT, "stats"), "ok stats busy=730 cpus=2");
}

#[test]
fn the_load_is_read_no_faster_than_the_gap_and_the_window_is_watched_once_each() {
    let host = MachineHost::new();
    let mut shell = shell_on(&host);
    assert!(step(&mut shell, MAINT, "stats").starts_with("ok stats"));
    host.clock.set(host.clock.get() + MIN_STATS_GAP_NS - 1);
    let told = step(&mut shell, MAINT, "stats");
    assert!(
        told.starts_with("err ") && told.contains("a moment ago"),
        "{told}"
    );
    assert_eq!(host.windows.get(), 1, "a refused read watched nothing");
    host.clock.set(host.clock.get() + 1);
    assert!(step(&mut shell, MAINT, "stats").starts_with("ok stats"));
    assert_eq!(host.windows.get(), 2);
}

#[test]
fn the_models_state_is_the_word_in_healths_status_and_nothing_around_it() {
    let host = MachineHost::new();
    let mut shell = shell_on(&host);
    // llm does not answer: an error, not a state.
    assert!(step(&mut shell, MAINT, "health").starts_with("err "));
    *host.health.borrow_mut() = Ok("ok Qwen at /models/q.gguf; status state=failed tps10=0".into());
    assert_eq!(step(&mut shell, MAINT, "health"), "ok health state=failed");
    *host.health.borrow_mut() = Ok(format!("err {}", llmproto::chat::NO_MODEL));
    assert_eq!(step(&mut shell, MAINT, "health"), "ok health state=none");
    *host.health.borrow_mut() = Ok("ok something else entirely".into());
    assert!(step(&mut shell, MAINT, "health").starts_with("err "));
}

#[test]
fn only_maint_reads_either_and_neither_is_an_action() {
    let host = MachineHost::new();
    *host.health.borrow_mut() = Ok("ok x; status state=ready tps10=85".into());
    let mut shell = shell_on(&host);
    for call in ["stats", "health"] {
        let told = step(&mut shell, 2, call);
        assert!(told.contains("only the maint agent"), "{call}: {told}");
    }
    assert_eq!(host.windows.get(), 0, "a refused agent watched nothing");
    let (_, mut other_shell, other) = with_agent();
    for call in ["stats", "health"] {
        let told = step(&mut other_shell, other, call);
        assert!(told.contains("only the maint agent"), "{call}: {told}");
    }
}
