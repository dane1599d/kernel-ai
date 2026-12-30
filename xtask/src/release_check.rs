//! `cargo xtask release check [REV]` (P6 G62): a branch against the release
//! checklist lines a machine can check (the P4 plan, section 3.5), each printed
//! as met, missing or the founder's, with the run or file that decides it.
//!
//! - `release/seq` at REV is above the last `v*` tag's, as release.yml's `seq`
//!   job requires on a tag (the last tag by creation date, as there). No tag
//!   in the clone, a failed `git tag`, or a tag's unreadable seq is missing,
//!   never met: a release check never says met falsely.
//! - `NOTICES.txt` is byte-identical in the image and the release, and the
//!   image builds the same three times: a green Release run (release.yml, its
//!   dry run off a tag) at REV, whose `assemble` `cmp`s both.
//! - Fluency at least 47/50, after one repair, on REV's model input: a
//!   fluency-model.yml run of the rhai gate, without `--memories`, at a commit
//!   whose files under the batcher's `MODEL_PATHS` (scripts/batch/config.sh)
//!   are REV's, and whose [`GATE_PATHS`] (the model pin both gates download,
//!   and the gates' own tasks and bars) are too. Renames count as both names.
//! - actbench green on REV's model input: an actbench-model.yml run at such a
//!   commit with an `actbench act seed N` job for each of 42, 1 and 2, each
//!   green, whose log shows ARMS `act`, EXTRA exactly `--gate` (no `--only-m8`
//!   or `--no-m8`), LIMIT empty, and `xtask: actbench act seed N: passes`.
//! - The boot cases at REV under KVM and TCG: a ci.yml run at REV in which every
//!   `Boot test (kvm, ...)` and `Boot test (tcg, ...)` shard passed, at least
//!   one of each (a pull request's own run boots KVM only; a batch, a push to
//!   main no batch had passed, ci.yml run by hand or a `full-ci-all` label boots
//!   both), each on REV's own tree.
//! - The exit tests ci.yml only boots for 10 s, at their written length (the
//!   60 s timer and the 10-minute storm): a green Soak run (soak.yml) at REV.
//! - The release signed by the founder's root: always the founder's, as is the
//!   tag itself.
//!
//! Each line names its run's event. A `pull_request` run tested REV merged
//! into its base, not REV's tree alone, so a run from any other event is
//! taken first, and a green `pull_request` run alone is missing: its merge
//! ref may sit on a stale main. For the Release, CI and Soak lines it built the
//! merge ref, not REV; for the fluency and actbench lines it judged the merge
//! ref's model input, which is REV's only if the base's `MODEL_PATHS` and
//! [`GATE_PATHS`] files are. A run gh lists with no event is skipped.
//! The CI line alone takes a `pull_request` run whose every shard shows that
//! the merge it checked out has REV's tree ([`on_own_tree`]): ci.yml does not
//! boot a commit of main again when its merge batch did.
//!
//! It reads git and, through `gh`, the repository's Actions runs; it starts,
//! dispatches and signs nothing. Exit 1 when a line a machine checks is missing.

use std::process::{Command, Stdio};

use crate::workspace_root;

const USAGE: &str = "usage: cargo xtask release check [REV]";
/// The checklist's fluency bar, out of the gate's 50 tasks, after one repair.
const FLUENCY_BAR: u32 = 47;
/// How many runs of a workflow at one commit, or green ones, are read.
const RUNS: u32 = 200;

/// Paths outside `MODEL_PATHS` that a fluency or actbench run at another
/// commit must also share with REV: the model pin both workflows download,
/// and the two gates' tasks and bars. A path ending in `/` is a directory.
pub const GATE_PATHS: [&str; 3] = [
    "xtask/models.json",
    "xtask/src/fluency/",
    "xtask/src/actbench/",
];

/// One Actions run: its id, the commit it ran at (a pull request's head, for
/// a `pull_request` run), its event, and its conclusion.
#[derive(Clone, Debug)]
pub struct Run {
    pub id: u64,
    pub sha: String,
    pub event: String,
    pub conclusion: String,
}

impl Run {
    /// How a line names the run: its id and event, and for a `pull_request`
    /// run what it tested.
    pub(crate) fn named(&self) -> String {
        match self.event.as_str() {
            "pull_request" => format!("{} (pull_request: REV merged into its base)", self.id),
            event => format!("{} ({event})", self.id),
        }
    }
}

/// Runs from any event but `pull_request` first, each group newest first.
pub(crate) fn own_tree_first(mut runs: Vec<Run>) -> Vec<Run> {
    runs.sort_by_key(|r| r.event == "pull_request");
    runs
}

/// What the check reads, so the host tests can give it fixture branches.
pub trait Facts {
    /// REV's full sha.
    fn sha(&self, rev: &str) -> Result<String, String>;
    /// `release/seq` at a commit or tag, if it has one.
    fn seq(&self, rev: &str) -> Option<String>;
    /// The last `v*` tag, by creation date; None when the clone has none.
    fn last_tag(&self) -> Result<Option<String>, String>;
    /// Whether two commits have the same model input; None if one is unknown.
    fn same_model_input(&self, a: &str, b: &str) -> Option<bool>;
    /// A workflow's completed runs, newest first: those at one commit, or its
    /// green ones (a list of every run fills with skipped label events).
    fn runs(&self, workflow: &str, which: Which) -> Result<Vec<Run>, String>;
    /// A run's jobs.
    fn jobs(&self, id: u64) -> Result<Vec<Job>, String>;
    /// One job's log.
    fn job_log(&self, job: u64) -> Result<String, String>;
    /// A run's log.
    fn log(&self, id: u64) -> Result<String, String>;
    /// A commit's tree as GitHub has it: a pull request's merge commit is in
    /// no clone.
    fn tree(&self, commit: &str) -> Result<String, String>;
}

/// Which runs [`Facts::runs`] lists.
#[derive(Clone, Copy, Debug)]
pub enum Which<'a> {
    At(&'a str),
    Green,
}

/// One job of a run: its id, name and conclusion.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub conclusion: String,
}

/// The seeds the checklist's actbench run covers: the gate's own (the
/// workflow's default, and a label's run).
pub const ACT_SEEDS: [u32; 3] = [42, 1, 2];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Met,
    Missing,
    Founders,
}

/// One checklist line: what, its state, and the evidence or what is left.
#[derive(Debug)]
pub struct Line {
    pub what: &'static str,
    pub state: State,
    pub detail: String,
}

impl Line {
    fn new(what: &'static str, state: State, detail: String) -> Line {
        Line {
            what,
            state,
            detail,
        }
    }
}

pub fn main(args: &[String]) -> Result<(), String> {
    let rev = match args {
        [check] if check == "check" => "HEAD",
        [check, rev] if check == "check" => rev.as_str(),
        _ => return Err(USAGE.into()),
    };
    let lines = check(&Live, rev)?;
    for line in &lines {
        let state = match line.state {
            State::Met => "met",
            State::Missing => "MISSING",
            State::Founders => "founder's",
        };
        println!(
            "xtask: release check: {state}: {}: {}",
            line.what, line.detail
        );
    }
    let missing = lines.iter().filter(|l| l.state == State::Missing).count();
    match missing {
        0 => Ok(()),
        n => Err(format!("{n} checklist lines are missing at {rev}")),
    }
}

/// Every line, in the checklist's order.
pub fn check(facts: &dyn Facts, rev: &str) -> Result<Vec<Line>, String> {
    let sha = facts.sha(rev)?;
    let short = &sha[..sha.len().min(12)];
    Ok(vec![
        seq_line(facts, &sha),
        notices_line(facts, &sha, short)?,
        fluency_line(facts, &sha)?,
        actbench_line(facts, &sha)?,
        boot_line(facts, &sha, short)?,
        soak_line(facts, &sha, short)?,
        Line::new(
            "the release signed by the founder's root",
            State::Founders,
            "two signing rounds in the release PR, then the tag (root-ceremony.md)".into(),
        ),
    ])
}

fn seq_line(facts: &dyn Facts, sha: &str) -> Line {
    const WHAT: &str = "release/seq above the last release's";
    let Some(seq) = facts.seq(sha) else {
        return Line::new(WHAT, State::Missing, "no release/seq".into());
    };
    let n = match seq_number(&seq) {
        Ok(n) => n,
        Err(why) => {
            return Line::new(
                WHAT,
                State::Missing,
                format!("release/seq holds `{}`, {why}", seq.trim_end_matches('\n')),
            );
        }
    };
    // Never met by default: no tag, a failed `git tag`, or a tag whose seq
    // cannot be read leaves nothing to be above.
    let tag = match facts.last_tag() {
        Ok(Some(tag)) => tag,
        Ok(None) => {
            return Line::new(
                WHAT,
                State::Missing,
                format!("{n}, but this clone has no v* tag to be above: fetch the tags"),
            );
        }
        Err(why) => {
            return Line::new(
                WHAT,
                State::Missing,
                format!("{n}, but git tag failed: {why}"),
            );
        }
    };
    let last = match facts.seq(&tag).as_deref().map(seq_number) {
        Some(Ok(last)) => last,
        Some(Err(SEQ_TOO_LARGE)) => {
            return Line::new(
                WHAT,
                State::Missing,
                format!("{n}, but {tag}'s release/seq is {SEQ_TOO_LARGE}"),
            );
        }
        _ => {
            return Line::new(
                WHAT,
                State::Missing,
                format!("{n}, but {tag}'s release/seq cannot be read"),
            );
        }
    };
    match n > last {
        true => Line::new(WHAT, State::Met, format!("{n}, above {tag}'s {last}")),
        false => Line::new(
            WHAT,
            State::Missing,
            format!("{n}, not above {tag}'s {last}: bump it in the release PR"),
        ),
    }
}

/// Why [`seq_number`] refuses digits: the seq is a `u32` (ADR 0008 §2's
/// `release_seq`), and release.yml's shell compare would take more.
pub const SEQ_TOO_LARGE: &str = "too large for a u32 seq";

/// A `release/seq` file's number as release.yml's `seq` job reads it: `$(cat
/// release/seq)` drops the trailing newlines, then digits only (no sign, no
/// spaces), up to `u32::MAX`.
pub fn seq_number(text: &str) -> Result<u32, &'static str> {
    let s = text.trim_end_matches('\n');
    match !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        true => s.parse().map_err(|_| SEQ_TOO_LARGE),
        false => Err("not a number"),
    }
}

/// What a Release, Soak or CI line says when its only full run is a
/// `pull_request` one, which built a merge ref, not REV.
fn merge_ref_only(what: &str, run: &Run, short: &str) -> String {
    format!(
        "only a pull_request run (merge ref): {what} run {} at {short}: re-run on push or workflow_dispatch",
        run.id
    )
}

/// What a fluency or actbench line says when its only passing run is a
/// `pull_request` one, which judged the merge ref's model input, not REV's.
/// Both workflows run on workflow_dispatch, never on push.
fn merge_ref_model_only(what: &str, run: &Run) -> String {
    let at = &run.sha[..run.sha.len().min(12)];
    format!(
        "only a pull_request run (the merge ref's model input): {what} run {} at {at}: re-run with workflow_dispatch",
        run.id
    )
}

fn notices_line(facts: &dyn Facts, sha: &str, short: &str) -> Result<Line, String> {
    const WHAT: &str = "NOTICES.txt the same in the image and the release";
    let release = ("release.yml", "Release");
    green_line(facts, WHAT, release, sha, short, "assemble cmps it")
}

fn soak_line(facts: &dyn Facts, sha: &str, short: &str) -> Result<Line, String> {
    const WHAT: &str = "the 60 s timer and the 10-minute storm";
    let soak = ("soak.yml", "Soak");
    green_line(facts, WHAT, soak, sha, short, "under KVM and TCG")
}

/// A line met by a green run of `workflow` (its file and name) at REV, which
/// shows it `how`.
fn green_line(
    facts: &dyn Facts,
    what: &'static str,
    (file, name): (&str, &str),
    sha: &str,
    short: &str,
    how: &str,
) -> Result<Line, String> {
    let at: Vec<Run> = own_tree_first(
        facts
            .runs(file, Which::At(sha))?
            .into_iter()
            .filter(|r| r.sha == sha)
            .collect(),
    );
    Ok(match at.iter().find(|r| r.conclusion == "success") {
        Some(run) if run.event == "pull_request" => {
            Line::new(what, State::Missing, merge_ref_only(name, run, short))
        }
        Some(run) => Line::new(
            what,
            State::Met,
            format!("{name} run {} at {short} passed ({how})", run.named()),
        ),
        None => Line::new(what, State::Missing, none_green(name, short, &at)),
    })
}

/// A workflow's green runs at commits with REV's model input, newest first.
fn on_model_input(facts: &dyn Facts, workflow: &str, sha: &str) -> Result<Vec<Run>, String> {
    Ok(own_tree_first(
        facts
            .runs(workflow, Which::Green)?
            .into_iter()
            .filter(|r| facts.same_model_input(&r.sha, sha) == Some(true))
            .collect(),
    ))
}

fn fluency_line(facts: &dyn Facts, sha: &str) -> Result<Line, String> {
    const WHAT: &str = "fluency at least 47/50 on the model input";
    let runs = on_model_input(facts, "fluency-model.yml", sha)?;
    let mut seen = Vec::new();
    let mut merge_ref = None;
    for run in runs.iter().filter(|r| r.conclusion == "success") {
        let log = facts.log(run.id)?;
        let Some((first, repaired)) = rhai_score(&log) else {
            continue;
        };
        let at = &run.sha[..run.sha.len().min(12)];
        if repaired >= FLUENCY_BAR && run.event == "pull_request" {
            merge_ref.get_or_insert(run);
            continue;
        }
        if repaired >= FLUENCY_BAR {
            return Ok(Line::new(
                WHAT,
                State::Met,
                format!(
                    "run {} at {at}: {repaired}/50 after one repair ({first}/50 first try)",
                    run.named()
                ),
            ));
        }
        seen.push(format!("run {} at {at}: {repaired}/50", run.named()));
    }
    if let Some(run) = merge_ref {
        return Ok(Line::new(
            WHAT,
            State::Missing,
            merge_ref_model_only("fluency", run),
        ));
    }
    let detail = match seen.is_empty() {
        true => format!(
            "no green rhai fluency run at this model input ({} green runs there, none the rhai gate)",
            runs.len()
        ),
        false => format!("under {FLUENCY_BAR}/50: {}", seen.join(", ")),
    };
    Ok(Line::new(WHAT, State::Missing, detail))
}

/// The rhai gate's score from a fluency-model.yml log, first try and after one
/// repair; None for another language, `--memories`, or no score line. An
/// older workflow (release/v0.1's) prints no `GATE` or `MEM_FLAG` line and
/// had neither choice: its runs are the rhai gate without memories.
pub fn rhai_score(log: &str) -> Option<(u32, u32)> {
    let env = |name: &str| {
        log.lines()
            .find_map(|l| l.split_once(&format!("  {name}:")).map(|(_, v)| v.trim()))
    };
    let unset = |name: &str| env(name).is_none_or(str::is_empty);
    if env("GATE").is_some_and(|g| g != "fluency") || !unset("C_FLAG") || !unset("MEM_FLAG") {
        return None;
    }
    let rest = log.lines().find_map(|l| {
        l.split_once("xtask: fluency: ")
            .map(|(_, r)| r)
            .filter(|r| r.contains(" first try "))
    })?;
    let count = |s: &str| s.split_once("/50").and_then(|(n, _)| n.trim().parse().ok());
    let first = count(rest)?;
    let repaired = count(rest.split_once("), ")?.1)?;
    Some((first, repaired))
}

fn actbench_line(facts: &dyn Facts, sha: &str) -> Result<Line, String> {
    const WHAT: &str = "actbench green on the model input";
    let runs = on_model_input(facts, "actbench-model.yml", sha)?;
    let mut why = Vec::new();
    let mut merge_ref = None;
    for run in &runs {
        let at = &run.sha[..run.sha.len().min(12)];
        match gated_seeds(facts, run.id)? {
            Ok(_) if run.event == "pull_request" => {
                merge_ref.get_or_insert(run);
            }
            Ok(n) => {
                return Ok(Line::new(
                    WHAT,
                    State::Met,
                    format!(
                        "run {} at {at}: the gated act arm passed on seeds {n}",
                        run.named()
                    ),
                ));
            }
            Err(e) => why.push(format!("run {} at {at}: {e}", run.named())),
        }
    }
    if let Some(run) = merge_ref {
        return Ok(Line::new(
            WHAT,
            State::Missing,
            merge_ref_model_only("actbench", run),
        ));
    }
    let detail = match why.is_empty() {
        true => "no green actbench run at this model input".to_string(),
        false => format!("no full gated act run: {}", why.join("; ")),
    };
    Ok(Line::new(WHAT, State::Missing, detail))
}

/// Whether a green run is the checklist's: an `actbench act seed N` job for
/// each of [`ACT_SEEDS`], each green, run with `--gate` and nothing else
/// (`--only-m8` or `--no-m8` narrow it), no `--limit`, and logging that its
/// seed passes. Ok(the seeds) or Err(what is short).
fn gated_seeds(facts: &dyn Facts, run: u64) -> Result<Result<String, String>, String> {
    let jobs = facts.jobs(run)?;
    let mut passed = Vec::new();
    for job in jobs
        .iter()
        .filter(|j| j.name.starts_with("actbench act seed "))
    {
        if job.conclusion != "success" {
            return Ok(Err(format!("{} is {}", job.name, job.conclusion)));
        }
        match act_job(&facts.job_log(job.id)?) {
            Ok(seed) => passed.push(seed),
            Err(e) => return Ok(Err(format!("{}: {e}", job.name))),
        }
    }
    let missing: Vec<String> = ACT_SEEDS
        .iter()
        .filter(|s| !passed.contains(s))
        .map(u32::to_string)
        .collect();
    if !missing.is_empty() {
        return Ok(Err(format!(
            "no gated act job for seed {}",
            missing.join(", ")
        )));
    }
    Ok(Ok(ACT_SEEDS.map(|s| s.to_string()).join(", ")))
}

/// One `actbench act` job's log: its seed when it ran the act arm alone,
/// with EXTRA exactly `--gate`, LIMIT empty, and a `passes` line for that seed.
pub fn act_job(log: &str) -> Result<u32, String> {
    let env = |name: &str| {
        log.lines()
            .find_map(|l| l.split_once(&format!("  {name}:")).map(|(_, v)| v.trim()))
    };
    if env("ARMS") != Some("act") {
        return Err(format!(
            "arms {:?}, not act",
            env("ARMS").unwrap_or("unset")
        ));
    }
    if env("EXTRA") != Some("--gate") {
        return Err(format!(
            "options {:?}, not --gate alone",
            env("EXTRA").unwrap_or("unset")
        ));
    }
    if env("LIMIT") != Some("") {
        return Err(format!("limit {:?}", env("LIMIT").unwrap_or("unset")));
    }
    let seed: u32 = env("SEEDS")
        .and_then(|s| s.parse().ok())
        .ok_or("no single seed")?;
    let passes = format!("xtask: actbench act seed {seed}: passes");
    match log.lines().any(|l| l.trim_end().ends_with(&passes)) {
        true => Ok(seed),
        false => Err(format!("no `{passes}` line")),
    }
}

/// The commit a job's log says actions/checkout left checked out.
pub fn checked_out(log: &str) -> Option<&str> {
    let mut lines = log
        .lines()
        .skip_while(|l| !l.trim_end().ends_with("git log -1 --format=%H"));
    let commit = lines.nth(1)?.split_whitespace().last()?;
    (commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit())).then_some(commit)
}

/// Whether every shard of a `pull_request` run checked out a merge with REV's
/// own tree, as a merge batch's do: its base had nothing REV lacks. A log or a
/// commit that cannot be read is no.
fn on_own_tree(facts: &dyn Facts, jobs: &[Job], sha: &str) -> bool {
    let Ok(own) = facts.tree(sha) else {
        return false;
    };
    let mut shards = jobs.iter().filter(|j| j.name.starts_with("Boot test ("));
    shards.all(|j| {
        let log = facts.job_log(j.id).unwrap_or_default();
        checked_out(&log).is_some_and(|c| facts.tree(c).as_ref() == Ok(&own))
    })
}

fn boot_line(facts: &dyn Facts, sha: &str, short: &str) -> Result<Line, String> {
    const WHAT: &str = "the boot cases under KVM and TCG";
    let at: Vec<Run> = own_tree_first(
        facts
            .runs("ci.yml", Which::At(sha))?
            .into_iter()
            .filter(|r| r.sha == sha)
            .collect(),
    );
    let mut partial = Vec::new();
    let mut merge_ref = None;
    for run in &at {
        let jobs = facts.jobs(run.id)?;
        let shards = |accel: &str| {
            let of: Vec<_> = jobs
                .iter()
                .filter(|j| j.name.starts_with(&format!("Boot test ({accel}, ")))
                .collect();
            (
                of.len(),
                of.iter().filter(|j| j.conclusion == "success").count(),
            )
        };
        let (kvm, tcg) = (shards("kvm"), shards("tcg"));
        let full = kvm.0 > 0 && kvm.0 == kvm.1 && tcg.0 > 0 && tcg.0 == tcg.1;
        if full && run.event == "pull_request" && !on_own_tree(facts, &jobs, sha) {
            merge_ref.get_or_insert(run);
        } else if full {
            return Ok(Line::new(
                WHAT,
                State::Met,
                format!(
                    "CI run {} at {short}: {} KVM and {} TCG shards passed on REV's tree",
                    run.named(),
                    kvm.0,
                    tcg.0
                ),
            ));
        }
        partial.push(format!(
            "run {}: KVM {}/{}, TCG {}/{}",
            run.named(),
            kvm.1,
            kvm.0,
            tcg.1,
            tcg.0
        ));
    }
    if let Some(run) = merge_ref {
        return Ok(Line::new(
            WHAT,
            State::Missing,
            merge_ref_only("CI", run, short),
        ));
    }
    let detail = match partial.is_empty() {
        true => format!("no CI run at {short}"),
        false => format!("no run with every shard of both: {}", partial.join(", ")),
    };
    Ok(Line::new(WHAT, State::Missing, detail))
}

fn none_green(name: &str, short: &str, at: &[Run]) -> String {
    match at.is_empty() {
        true => format!("no {name} run at {short}"),
        false => format!(
            "no green {name} run at {short}: {}",
            at.iter()
                .map(|r| format!("{} {}", r.named(), r.conclusion))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The real repository: git in the workspace, and `gh` for the runs.
pub struct Live;

fn output(cmd: &mut Command) -> Result<String, String> {
    let what = format!("{cmd:?}");
    let out = cmd
        .current_dir(workspace_root())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("{what}: {e}"))?;
    match out.status.success() {
        true => Ok(String::from_utf8_lossy(&out.stdout).into_owned()),
        false => Err(format!(
            "{what}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
    }
}

fn git(args: &[&str]) -> Result<String, String> {
    output(Command::new("git").args(args))
}

/// The batcher's model-input pattern, read from scripts/batch/config.sh so the
/// two never differ.
fn model_paths() -> Result<String, String> {
    let config = workspace_root().join("scripts/batch/config.sh");
    let text =
        std::fs::read_to_string(&config).map_err(|e| format!("{}: {e}", config.display()))?;
    model_paths_in(&text).ok_or_else(|| format!("{}: no MODEL_PATHS line", config.display()))
}

/// `MODEL_PATHS=${KAI_MODEL_PATHS:-'<pattern>'}`'s pattern.
pub fn model_paths_in(config: &str) -> Option<String> {
    let line = config.lines().find(|l| l.starts_with("MODEL_PATHS="))?;
    let (_, rest) = line.split_once(":-'")?;
    Some(rest.strip_suffix("'}")?.to_string())
}

/// `gh run list --json`'s completed runs. A run with no event is skipped: an
/// empty one would rank with the push runs, and what it built is unknown.
pub fn runs_from(value: &serde_json::Value) -> Vec<Run> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["status"] == "completed")
        .filter_map(|r| {
            Some(Run {
                id: r["databaseId"].as_u64()?,
                sha: r["headSha"].as_str()?.to_string(),
                event: r["event"].as_str().filter(|e| !e.is_empty())?.to_string(),
                conclusion: r["conclusion"].as_str().unwrap_or("").to_string(),
            })
        })
        .collect()
}

/// Whether a changed file is one of [`GATE_PATHS`].
pub fn is_gate_path(name: &str) -> bool {
    GATE_PATHS.iter().any(|p| match p.ends_with('/') {
        true => name.starts_with(p),
        false => name == *p,
    })
}

/// `grep -Eq MODEL_PATHS` over the changed names, by its exit code: 0 is a
/// model path changed, 1 is none did, and anything else (2, a bad pattern or
/// a read error; or a signal) is unknown, so the run never counts.
pub fn same_by_grep(code: Option<i32>) -> Option<bool> {
    match code {
        Some(0) => Some(false),
        Some(1) => Some(true),
        _ => None,
    }
}

impl Facts for Live {
    fn sha(&self, rev: &str) -> Result<String, String> {
        Ok(
            git(&["rev-parse", "--verify", &format!("{rev}^{{commit}}")])?
                .trim()
                .to_string(),
        )
    }

    fn seq(&self, rev: &str) -> Option<String> {
        git(&["show", &format!("{rev}:release/seq")]).ok()
    }

    fn last_tag(&self) -> Result<Option<String>, String> {
        let tags = git(&["tag", "--list", "v*", "--sort=-creatordate"])?;
        Ok(tags.lines().next().map(str::to_string))
    }

    fn same_model_input(&self, a: &str, b: &str) -> Option<bool> {
        if a == b {
            return Some(true);
        }
        // Without rename detection a file moved out of a model path is listed
        // under its old name too.
        // quotePath off: a name with a non-ASCII byte is listed as itself, not
        // quoted and escaped, so `is_gate_path` and grep see the real path.
        let names = git(&[
            "-c",
            "core.quotePath=false",
            "diff",
            "--no-renames",
            "--name-only",
            a,
            b,
        ])
        .ok()?;
        if names.lines().any(is_gate_path) {
            return Some(false);
        }
        let pattern = model_paths().ok()?;
        let mut grep = Command::new("grep")
            .args(["-Eq", &pattern])
            .stdin(Stdio::piped())
            .spawn()
            .ok()?;
        use std::io::Write as _;
        grep.stdin.take()?.write_all(names.as_bytes()).ok()?;
        same_by_grep(grep.wait().ok()?.code())
    }

    fn runs(&self, workflow: &str, which: Which) -> Result<Vec<Run>, String> {
        let limit = RUNS.to_string();
        let mut args = vec!["run", "list", "--workflow", workflow, "--limit", &limit];
        match which {
            Which::At(sha) => args.extend(["--commit", sha]),
            Which::Green => args.extend(["--status", "success"]),
        }
        args.extend(["--json", "databaseId,headSha,event,conclusion,status"]);
        let json = output(Command::new("gh").args(args))?;
        let value: serde_json::Value =
            serde_json::from_str(&json).map_err(|e| format!("gh run list {workflow}: {e}"))?;
        Ok(runs_from(&value))
    }

    fn jobs(&self, id: u64) -> Result<Vec<Job>, String> {
        let json =
            output(Command::new("gh").args(["run", "view", &id.to_string(), "--json", "jobs"]))?;
        let value: serde_json::Value =
            serde_json::from_str(&json).map_err(|e| format!("gh run view {id}: {e}"))?;
        Ok(value["jobs"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|j| {
                Some(Job {
                    id: j["databaseId"].as_u64()?,
                    name: j["name"].as_str()?.to_string(),
                    conclusion: j["conclusion"].as_str().unwrap_or("").to_string(),
                })
            })
            .collect())
    }

    fn job_log(&self, job: u64) -> Result<String, String> {
        output(Command::new("gh").args(["run", "view", "--job", &job.to_string(), "--log"]))
    }

    fn log(&self, id: u64) -> Result<String, String> {
        output(Command::new("gh").args(["run", "view", &id.to_string(), "--log"]))
    }

    fn tree(&self, commit: &str) -> Result<String, String> {
        let path = format!("repos/{{owner}}/{{repo}}/git/commits/{commit}");
        let tree = output(Command::new("gh").args(["api", &path, "--jq", ".tree.sha"]))?;
        Ok(tree.trim().to_string())
    }
}

#[cfg(test)]
mod tests;
