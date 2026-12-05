//! The model channel in `updated` (ADR 0008 §6 and §11; P4 task 10): the list,
//! the import from the import disk, `model_use` and the trial a used model is
//! on. What it decides is `modelchan`'s; this holds the handles: the `Update`
//! handle for the import disk (`kabi::update::IMPORT`), the model store's `Dir`
//! (`dir=models`), `/system/updates` for `kai-modeltrial 1`, the image's
//! `pkgrepo/` for the signed `models` role, and a route to `llm` for its health.
//!
//! Only signed models (K, 2026-10-30): an import is kept only if it is a target
//! of the role by length and SHA-256 (`fs` checks the hash again before it
//! keeps the blob), and `model_use` takes only a stored blob the role signs
//! under a licence the project takes.
//!
//! An import holds `fs`'s one open action until the blob is whole, so other
//! writers wait meanwhile; models are imported rarely, and a 2.5 GB one takes
//! about 357,000 pushes of 7 KiB.

use crate::folders::{self, Folders};
use crate::{download, embedder, offers};
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
use comp_models::{Models, Refusal, Sha256, Signed, Store, Stored, hex};
use fsproto::{Cursor, Kind, MAX_DATA, Reply, Request};
use kabi::Error;
use kabi::handle::Handle;
use kabi::update::{IMPORT, MAX_IO, SECTOR};
use kaipkg::image::Files;
use kaituf::meta::TargetFile;
use modelchan::fetch::Hosts;
use modelchan::import::{self, Importing};
use modelchan::listing;
use modelchan::remove::{self, Holds, Remove};
use modelchan::trial::{self, AtBoot, Health, ON_TRIAL, Probation, State, Switch, Trial, Write};
use user::{println, sys};

/// The trial record, in `/system/updates`.
const TRIAL: &str = "model-trial";
/// How long a boot waits for `llm` to load a candidate: ADR 0008 §9's limit
/// for a trial slot to come up.
const PROBATION_MS: u64 = 300_000;
/// How long the probation leaves between the end of one look at `llm` and
/// the next, so requests are answered between its waits. It waits
/// `trial::HEALTH_WAIT_MS` for an answer, as a switch and a remove do; the
/// list, which only shows what runs, waits `HEALTH_CALL_MS`, within the model
/// manager's 5 s read.
const HEALTH_EVERY_MS: u64 = 5_000;
const HEALTH_CALL_MS: u64 = 3_000;
/// How long the probation's last answer stands for `llm`'s: a request that
/// waited behind its look takes that answer rather than wait again, so it
/// waits one `trial::HEALTH_WAIT_MS` at most, within the shell's 10 s call.
const FRESH_MS: u64 = 1_000;
/// Names listed at a time from the store.
const LIST_PAGE: u32 = 64;

/// The image's repository, read with BOOT_READ (`bootfiles=pkgrepo`), as `pkg`
/// reads it.
pub(crate) struct BootRepo;

impl Files for BootRepo {
    fn file(&mut self, path: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
        let path = format!("pkgrepo/{path}");
        let len = match sys::boot_read(&path, &mut []) {
            Ok(len) => len,
            Err(Error::NotFound) => return Ok(None),
            Err(e) => return Err(format!("BOOT_READ {path}: {e:?}")),
        };
        if len as u64 > max {
            return Err(format!("{path} is {len} bytes, over {max}"));
        }
        let mut bytes = vec![0u8; len];
        match sys::boot_read(&path, &mut bytes) {
            Ok(got) if got == len => Ok(Some(bytes)),
            Ok(_) => Err(format!("{path} changed while it was read")),
            Err(e) => Err(format!("BOOT_READ {path}: {e:?}")),
        }
    }
}

/// The signed `models` role, as the import and the list hold models to it.
fn role() -> Result<Vec<Signed>, String> {
    role_and_lists().map(|(signed, _)| signed)
}

/// The chunk lists the role signs, each by its model's SHA-256.
pub(crate) type Lists = Vec<(Sha256, TargetFile)>;

/// The role's models, and the chunk lists it signs beside them, each by its
/// model's SHA-256 (the download fetches a list and holds it to its target).
fn role_and_lists() -> Result<(Vec<Signed>, Lists), String> {
    let checked = kaipkg::models::check(&mut BootRepo)?;
    for (path, why) in &checked.refused {
        println!("updated: the models role's {path} is refused: {why}");
    }
    let signed = checked.models.into_iter().map(|m| Signed {
        id: m.id,
        name: m.name,
        length: m.length,
        sha256: m.sha256,
        licence: m.licence,
        source: m.source,
    });
    Ok((signed.collect(), checked.chunks))
}

/// The store's name for a blob: `<64 hex>.gguf`.
fn blob(sha256: &Sha256) -> String {
    format!("{}.gguf", hex(sha256))
}

/// An import under way: the disk read so far, and the blob it fills.
struct Running {
    importing: Importing,
    sha256: Sha256,
    /// The disk bytes read: whole sectors.
    at: u64,
}

pub struct Channel {
    update: Handle,
    pub(crate) store: Handle,
    updates: Handle,
    llm: Option<Handle>,
    import: Option<Running>,
    /// The last import's end: the target it stored, or why it was refused.
    last: Option<Result<String, String>>,
    /// The trial this start judges, or checks (`trial::Probation`).
    probation: Option<Probation>,
    /// When the probation's last look at `llm` ended, and what `llm` said.
    asked_ms: u64,
    last_health: Option<(u64, Option<String>)>,
    /// The hosts models are downloaded from (`offers::hosts`), and where the
    /// role's chunk lists are (`download::lists`).
    hosts: &'static [Hosts],
    lists: String,
    download: Option<download::Running>,
    /// The last download's end: the target it stored, or why it stopped.
    downloaded: Option<Result<String, String>>,
}

fn now_ms() -> u64 {
    sys::time_ns() / 1_000_000
}

impl Channel {
    /// The channel, when the plan line grants the model store and `kai-data`
    /// serves it.
    pub fn open(
        update: Handle,
        folders: &Folders,
        llm: Option<Handle>,
        hosts: &'static [Hosts],
        lists: String,
    ) -> Option<Channel> {
        Some(Channel {
            update,
            store: folders.models?,
            updates: folders.updates?,
            llm,
            import: None,
            last: None,
            probation: None,
            asked_ms: 0,
            last_health: None,
            hosts,
            lists,
            download: None,
            downloaded: None,
        })
    }

    fn record(&self) -> Result<Option<Trial>, String> {
        let Some(bytes) = folders::read(self.updates, TRIAL)? else {
            return Ok(None);
        };
        if bytes.is_empty() {
            return Ok(None);
        }
        let text = core::str::from_utf8(&bytes).map_err(|_| format!("{TRIAL} is not text"))?;
        Trial::parse(text).map(Some)
    }

    fn keep(&self, trial: Option<&Trial>) -> Result<(), String> {
        let text = trial.map_or_else(String::new, Trial::encode);
        folders::write(self.updates, TRIAL, text.as_bytes())
    }

    /// Points `kai-modelhint 1` at `model`, or at none.
    fn hint(&self, model: Option<&Sha256>) -> Result<(), String> {
        let name = model.map(blob);
        match folders::ask(self.store, &Request::ModelHint { name })? {
            (Reply::Done, _) => Ok(()),
            other => Err(format!("the model hint: {other:?}")),
        }
    }

    /// The first thing a start does with the last trial, before it waits on
    /// anything (K's condition 3), as `trial::at_boot` and `trial::start` say:
    /// its first start in a boot marks a pending trial attempted, with the
    /// hint on the way back, and rolls one already attempted, which a hang
    /// cut short, back at once. A start again (`again`: the supervisor's
    /// `restart=N`, N > 0) judges by what `llm` says this boot runs.
    pub fn at_boot(&mut self, again: bool) -> Result<(), String> {
        let found = trial::at_boot(self.record()?.as_ref(), again);
        let start = trial::start(&found, now_ms());
        let made = self.make(&start.writes);
        self.probation = match &made {
            Ok(()) => start.probation,
            Err(_) => start.retry,
        };
        let said = match &found {
            AtBoot::Nothing => None,
            AtBoot::Try(t) => Some((t, String::from("is on trial"))),
            AtBoot::Resume(t) => {
                Some((t, String::from("is still on trial: updated started again")))
            }
            AtBoot::Check(t) => Some((
                t,
                String::from(
                    "is pending and updated started again: llm says whether this boot runs it",
                ),
            )),
            AtBoot::RollBack(t) => match &t.state {
                State::RolledBack(why) => Some((t, format!("rolled back: {why}"))),
                _ => None,
            },
        };
        if let (Some((t, said)), Ok(())) = (said, &made) {
            self.said(t, &said);
        }
        made
    }

    /// Makes `writes` in order, stopping at the first that fails.
    fn make(&self, writes: &[Write]) -> Result<(), String> {
        for write in writes {
            match write {
                Write::Hint(model) => self.hint(model.as_ref())?,
                Write::Record(trial) => self.keep(Some(trial))?,
            }
        }
        Ok(())
    }

    fn said(&self, trial: &Trial, said: &str) {
        println!("updated: model {} {said}", &hex(&trial.candidate)[..12]);
    }

    /// Work between requests: the probation's next look at `llm`, the
    /// running import's next read, and the running download's next chunk.
    pub fn tick(&mut self) {
        if let Err(why) = self.judge() {
            println!("updated: model trial: {why}");
        }
        if self.import.is_some() {
            let step = self.step();
            if let Err(why) = step {
                self.end_import(Err(why));
            }
        }
        if let Some(run) = &mut self.download {
            match run.step(self.store) {
                Ok(None) => {}
                Ok(Some(done)) => {
                    println!("{}", done.line);
                    self.download = None;
                    self.end_download(Ok(done.id));
                }
                Err(why) => {
                    run.abandon(self.store);
                    self.download = None;
                    self.end_download(Err(why));
                }
            }
        }
    }

    fn end_download(&mut self, end: Result<String, String>) {
        if let Err(why) = &end {
            println!("updated: model download stopped: {why}");
        }
        self.last = None;
        self.downloaded = Some(end);
    }

    /// Whether there is work between requests, so the serve loop does not
    /// sleep long.
    pub fn busy(&self) -> bool {
        self.import.is_some() || self.download.is_some() || self.probation.is_some()
    }

    /// Why a change to the store must wait: an import or a download holds
    /// it, or will hold `fs`'s one action for its copy.
    fn store_busy(&self) -> Option<String> {
        if self.import.is_some() {
            return Some(String::from("an import is running; ask again once it ends"));
        }
        let run = self.download.as_ref()?;
        Some(format!(
            "{} is downloading; ask again once it ends",
            run.id()
        ))
    }

    /// `models download <id>`: the signed target `id` from its pinned
    /// source (`download.rs`), once nothing else changes the store.
    fn start_download(&mut self, id: &str) -> Result<String, String> {
        if let Some(why) = self.store_busy() {
            return Err(why);
        }
        // As for an import: a trial's verdict writes its record, which the
        // copy's open action would block.
        if self.probation.is_some() {
            return Err(String::from(ON_TRIAL));
        }
        let embedder::Pick {
            signed,
            lists,
            embedder,
        } = embedder::pick(role_and_lists()?, id)?;
        let store = self.stored(&signed, embedder)?;
        let facts = offers::Facts::read(self.store, &signed)?;
        let machine = facts.machine(&store, self.hosts);
        let run = download::start(
            self.store,
            &signed,
            &lists,
            &machine,
            id,
            &self.lists,
            embedder,
        )?;
        let target = signed
            .iter()
            .find(|t| t.id == run.id())
            .ok_or("the role changed")?;
        let host = modelchan::fetch::Source::parse(&target.source)
            .map(|s| s.host)
            .unwrap_or_default();
        let reply = format!("ok downloading {} {} {host}", target.id, target.length);
        println!("updated: downloading {} from {host}", target.id);
        self.download = Some(run);
        Ok(reply)
    }

    /// Whether a model download is under way.
    pub fn downloading(&self) -> bool {
        self.download.is_some()
    }

    /// Whether a trial's probation, or a check of one, is not yet decided.
    pub fn on_trial(&self) -> bool {
        self.probation.is_some()
    }

    /// Whether a switch waits for the probation (`Probation::holds_switches`).
    fn holds_switches(&self) -> bool {
        self.probation
            .as_ref()
            .is_some_and(Probation::holds_switches)
    }

    /// Leaves `case-<step>.done` in `/system/updates` for the kernel's half of
    /// the `models` case, which ends the boot only once it is there.
    pub fn mark_done(&self, step: &str) -> Result<(), String> {
        folders::write(self.updates, &format!("case-{step}.done"), b"")
    }

    /// The probation's next look at `llm` (`trial::look`), once
    /// [`HEALTH_EVERY_MS`] has passed since the last one ended. Its verdict is
    /// written only over the trial's record as it stands (bug hunt 1, #25);
    /// when a write fails the probation stays, and its next look writes again.
    fn judge(&mut self) -> Result<(), String> {
        let Some(probation) = self.probation.clone() else {
            return Ok(());
        };
        if now_ms().saturating_sub(self.asked_ms) < HEALTH_EVERY_MS {
            return Ok(());
        }
        let reply = self.health(trial::HEALTH_WAIT_MS);
        // From the end of the wait, so the next one waits HEALTH_EVERY_MS
        // after it (the review of #1349: no waits back to back).
        let now = now_ms();
        self.asked_ms = now;
        self.last_health = Some((now, reply.clone()));
        let health = match reply.as_deref() {
            None => Health::NotYet,
            Some(text) => trial::health_of(text, state_word(text)),
        };
        let record = self.record()?;
        let look = trial::look(&probation, record.as_ref(), health, now, PROBATION_MS);
        self.make(&look.writes)?;
        if let Some(said) = &look.said {
            self.said(&probation.trial, said);
        }
        self.probation = look.after;
        Ok(())
    }

    /// `llm`'s `health` reply, or none when it does not answer within
    /// `within_ms`.
    fn health(&self, within_ms: u64) -> Option<String> {
        let llm = self.llm?;
        let mut reply = vec![0u8; kabi::MAX_MESSAGE];
        let len = sys::call_route(llm, b"health", &mut reply, within_ms).ok()?;
        String::from_utf8(reply[..len.min(reply.len())].to_vec()).ok()
    }

    /// [`Self::health`], or the probation's answer when its look ended within
    /// [`FRESH_MS`]: a request that waited behind that look does not wait
    /// again.
    fn health_now(&self, within_ms: u64) -> Option<String> {
        match &self.last_health {
            Some((at, reply)) if now_ms().saturating_sub(*at) < FRESH_MS => reply.clone(),
            _ => self.health(within_ms),
        }
    }

    /// One request from the shell: `models`, `models import`, `models
    /// progress`, `models use <64 hex>`, `models offers`, `models ask <id>`,
    /// `models download <id>` or `models remove <64 hex>` (a `model_fetch`'s
    /// undo); from the model manager's window, `models` alone
    /// (`serve` checks who asked). Nothing in it is used as a path: an id is
    /// only looked up in the signed role.
    pub fn answer(&mut self, text: &str) -> String {
        let done = match text.split(' ').collect::<Vec<_>>().as_slice() {
            ["models"] => self.list(),
            ["models", "import"] => self.start_import(),
            ["models", "progress"] => Ok(self.progress()),
            ["models", "use", sha] => listing::sha256(sha).and_then(|sha| self.use_model(&sha)),
            ["models", "offers"] => self.offers(None),
            ["models", "ask", id] => self.offers(Some(id)),
            ["models", "download", id] => self.start_download(id),
            ["models", "remove", sha] => {
                listing::sha256(sha).and_then(|sha| self.remove_model(&sha))
            }
            _ => Err(String::from("unknown request")),
        };
        done.unwrap_or_else(|why| format!("err {why}"))
    }

    /// `models remove <64 hex>`, the undo of a `model_fetch`
    /// (`modelchan::remove`): a download of that model stops and its part is
    /// dropped, or its blob leaves the store, outside any action. Never while
    /// it runs, is the trial's candidate or is being imported; and not while
    /// `llm` cannot say which model it runs, since the kernel fills a running
    /// model straight from its blob's blocks.
    fn remove_model(&mut self, sha256: &Sha256) -> Result<String, String> {
        let (candidate, previous) = remove::trial_holds(self.record()?.as_ref());
        let holds = Holds {
            running: self.running_now()?,
            candidate,
            previous,
            importing: self.import.as_ref().map(|run| run.sha256),
            downloading: self.download.as_ref().map(download::Running::sha256),
            busy: self.store_busy().is_some(),
        };
        match remove::decide(sha256, &holds)? {
            Remove::Download => {
                if let Some(mut run) = self.download.take() {
                    run.cancel(self.store);
                }
                self.end_download(Err(String::from("stopped by undo")));
                Ok(String::from("ok stopped"))
            }
            Remove::Blob => {
                let name = blob(sha256);
                match folders::ask(self.store, &Request::SealedRemove { name: name.clone() })? {
                    (Reply::Done, _) => {
                        println!("updated: {name} removed from the store");
                        Ok(String::from("ok removed"))
                    }
                    (Reply::Failed(fsproto::Error::NotFound), _) => {
                        Err(String::from("that model is not in the store"))
                    }
                    // `fs` refuses the blob `kai-modelhint 1` names, which only
                    // it reads: the model the kernel maps at boot, held even
                    // with no trial record or no model loaded (an imported
                    // image, a cancelled switch, a boot that could not map it).
                    (Reply::Failed(fsproto::Error::Permission), _) => Err(String::from(
                        "it is the model this machine boots; switch to another model first",
                    )),
                    other => Err(format!("the store: {other:?}")),
                }
            }
        }
    }

    /// The stored model `llm` reports loaded, if any; an error when `llm` is
    /// there and does not say (`listing::running`).
    fn running_now(&self) -> Result<Option<Sha256>, String> {
        let blobs = self.blobs()?;
        self.running(&blobs, trial::HEALTH_WAIT_MS)
    }

    /// The model among the store's `blobs` that `llm` runs, asked within
    /// `within_ms`: none with no `llm`, and an error when it cannot say.
    fn running(
        &self,
        blobs: &[(Sha256, u64, u64)],
        within_ms: u64,
    ) -> Result<Option<Sha256>, String> {
        if self.llm.is_none() {
            return Ok(None);
        }
        let reply = self.health_now(within_ms);
        let state = reply.as_deref().and_then(state_word);
        listing::running(reply.as_deref(), state, blobs)
    }

    /// `models offers`, or with `id`, `models ask <id>` (`offers.rs`).
    fn offers(&self, id: Option<&str>) -> Result<String, String> {
        let (signed, lists) = (role()?, Vec::new());
        let pick = match id {
            // The embedders are asked for by name, and never offered.
            Some(id) => embedder::pick((signed, lists), id)?,
            None => embedder::Pick {
                signed,
                lists,
                embedder: false,
            },
        };
        let store = self.stored(&pick.signed, pick.embedder)?;
        let facts = offers::Facts::read(self.store, &pick.signed)?;
        let machine = facts.machine(&store, self.hosts);
        match id {
            None => Ok(offers::offers(&pick.signed, &machine)),
            Some(id) => offers::ask(&pick.signed, &machine, id, pick.embedder),
        }
    }

    /// What the store holds of `signed`: its sealed blobs, or, for the
    /// embedders, the files in `embedder/`.
    fn stored(&self, signed: &[Signed], embedder: bool) -> Result<Store, String> {
        if embedder {
            return embedder::store(self.store, signed);
        }
        let blobs = self.blobs()?;
        Ok(Store {
            blobs: blobs
                .iter()
                .map(|&(sha256, length, _)| Stored { sha256, length })
                .collect(),
            ..Store::default()
        })
    }

    /// The store's sealed blobs: each one's SHA-256, length and FNV-1a64.
    fn blobs(&self) -> Result<Vec<(Sha256, u64, u64)>, String> {
        let mut out = Vec::new();
        let mut after: Option<Cursor> = None;
        loop {
            let request = Request::List {
                after: after.clone(),
                max: LIST_PAGE,
            };
            let (rows, more) = match folders::ask(self.store, &request)? {
                (Reply::Listed { names, more }, _) => (names, more),
                other => return Err(format!("listing the store: {other:?}")),
            };
            for row in &rows {
                let Some(sha) = fsserve::models::blob_sha(&row.name) else {
                    continue;
                };
                if row.kind != Kind::File {
                    continue;
                }
                let info = Request::ModelInfo {
                    name: row.name.clone(),
                };
                if let (Reply::Model { len, fnv }, _) = folders::ask(self.store, &info)? {
                    out.push((sha, len, fnv));
                }
            }
            match more {
                Some(cursor) => after = Some(cursor),
                None => return Ok(out),
            }
        }
    }

    /// What the model manager shows: the role, the store, the running and
    /// next models and the last trial, as `comp_models` holds them. A
    /// running model `llm` does not say is shown as none, and then only a
    /// pending candidate as the next (`trial::next`).
    fn models(&self) -> Result<Models, String> {
        let signed = role()?;
        let blobs = self.blobs()?;
        let running = self.running(&blobs, HEALTH_CALL_MS).ok();
        let record = self.record()?;
        let rolled_back = record.as_ref().and_then(|t| match &t.state {
            State::RolledBack(why) => Some((t.candidate, why.clone())),
            _ => None,
        });
        Ok(Models {
            signed,
            store: Store {
                blobs: blobs
                    .iter()
                    .map(|&(sha256, length, _)| Stored { sha256, length })
                    .collect(),
                running: running.flatten(),
                next: trial::next(record.as_ref(), running),
                on_trial: self.holds_switches(),
                rolled_back,
            },
            ..Models::default()
        })
    }

    /// The list as one message holds it (`listing::encode_within`).
    fn list(&self) -> Result<String, String> {
        self.models()
            .map(|m| listing::encode_within(&m, kabi::MAX_MESSAGE))
    }

    /// `model_use`: the stored, signed model `sha256` from the next restart,
    /// on trial; or back to the model before it while that trial waits.
    fn use_model(&mut self, sha256: &Sha256) -> Result<String, String> {
        // The record and the hint are written outside an action, which the
        // import holds until its blob is whole (K's review of #447).
        if let Some(why) = self.store_busy() {
            println!("updated: models use refused: {why}");
            return Err(why);
        }
        // The probation's verdict would be written over a new record, and
        // its rollback would move the hint (bug hunt 1, #25). A check of a
        // pending trial writes only over that record, so it lets a switch by.
        if self.holds_switches() {
            println!("updated: models use refused: a model is on trial");
            return Err(String::from(ON_TRIAL));
        }
        let refused = || {
            format!(
                "{} is not a stored model the signed role takes",
                &hex(sha256)[..12]
            )
        };
        let blobs = self.blobs()?;
        if !blobs.iter().any(|b| b.0 == *sha256) {
            return Err(refused());
        }
        // Only signed models (K): a switch that tries one needs a stored blob
        // the role signs under a licence the project takes; one that changes
        // nothing, or cancels a trial, does not.
        let signed = role()?
            .iter()
            .any(|s| s.sha256 == *sha256 && s.licence_ok());
        let record = self.record()?;
        // With no trial record, the way back is the model this boot runs,
        // which `llm` must say: never taken as none (bug hunt 1, #26). With
        // one, the record names it, and `llm` is not asked (`trial::switch`).
        let running = match &record {
            None => self.running(&blobs, trial::HEALTH_WAIT_MS)?,
            Some(_) => None,
        };
        let fnv = match folders::ask(self.store, &Request::ModelInfo { name: blob(sha256) })? {
            (Reply::Model { fnv, .. }, _) => fnv,
            other => return Err(format!("the store's {}: {other:?}", blob(sha256))),
        };
        let switch = trial::switch(running, record.as_ref(), *sha256, fnv);
        let answer = match &switch {
            Switch::Nothing => String::from("ok already"),
            Switch::Try(_) if !signed => return Err(refused()),
            Switch::Try(_) => format!("ok next {}", hex(sha256)),
            Switch::Cancel(_) => String::from("ok cancelled"),
            Switch::OnTrial => return Err(String::from(ON_TRIAL)),
        };
        self.make(&switch.writes())?;
        Ok(answer)
    }

    fn start_import(&mut self) -> Result<String, String> {
        if let Some(why) = self.store_busy() {
            return Err(why);
        }
        // A trial's verdict writes its record, which an import's open action
        // would block, so an import waits for the trial to end.
        if self.probation.is_some() {
            println!("updated: models import refused: a model is on trial");
            return Err(String::from(ON_TRIAL));
        }
        let info = sys::slot_info(self.update, IMPORT).map_err(|_| "no import disk")?;
        let signed = role()?;
        let refused = |why: Refusal| why.why();
        let importing = import::start(&signed, info.sectors * SECTOR).map_err(refused)?;
        let sha256 = signed
            .iter()
            .find(|s| s.id == importing.id())
            .map(|s| s.sha256)
            .ok_or("the role changed")?;
        let begin = |request: Request| match folders::ask(self.store, &request)? {
            (Reply::Done, _) => Ok(()),
            other => Err(format!("{other:?}")),
        };
        begin(Request::Begin { action: 0 })?;
        let sealed = Request::SealedBegin {
            name: blob(&sha256),
            len: importing.length(),
        };
        if let Err(why) = begin(sealed) {
            let _ = folders::ask(self.store, &Request::Abort);
            return Err(format!("the store: {why}"));
        }
        let reply = format!("ok importing {} {}", importing.id(), importing.length());
        self.last = None;
        self.import = Some(Running {
            importing,
            sha256,
            at: 0,
        });
        Ok(reply)
    }

    /// The running import's next disk read, pushed to the store; at the end,
    /// the blob finished and committed, or the action aborted.
    fn step(&mut self) -> Result<(), String> {
        let Some(run) = &mut self.import else {
            return Ok(());
        };
        let disk = run.importing.disk();
        if run.at < disk {
            let len = MAX_IO.min(disk - run.at);
            let mut buf = vec![0u8; len as usize];
            sys::slot_read(self.update, IMPORT, run.at / SECTOR, &mut buf)
                .map_err(|e| format!("SLOT_READ: {e:?}"))?;
            run.at += len;
            let blob = run.importing.push(&buf).map_err(|why| why.why())?;
            for piece in blob.chunks(MAX_DATA) {
                let push = Request::SealedPush {
                    data: piece.to_vec(),
                };
                match folders::ask(self.store, &push)? {
                    (Reply::Done, _) => {}
                    other => return Err(format!("the store: {other:?}")),
                }
            }
            return Ok(());
        }
        let run = self.import.take().ok_or("no import")?;
        let signed = role()?;
        let imported = run.importing.finish(&signed).map_err(|why| why.why())?;
        if imported.sha256 != run.sha256 {
            return Err(String::from("the role changed"));
        }
        match folders::ask(self.store, &Request::SealedFinish)? {
            (Reply::Done, _) => {}
            other => return Err(format!("the store refused the blob: {other:?}")),
        }
        match folders::ask(self.store, &Request::Commit)? {
            (Reply::Committed { .. }, _) => {}
            other => return Err(format!("the store: {other:?}")),
        }
        println!(
            "updated: imported {} ({}), {} bytes",
            imported.id,
            &hex(&imported.sha256)[..12],
            imported.length
        );
        self.end_import(Ok(imported.id));
        Ok(())
    }

    fn end_import(&mut self, end: Result<String, String>) {
        if self.import.take().is_some() || end.is_err() {
            // A refused import leaves nothing: its action is aborted.
            let _ = folders::ask(self.store, &Request::Abort);
        }
        if let Err(why) = &end {
            println!("updated: import refused: {why}");
        }
        self.downloaded = None;
        self.last = Some(end);
    }

    /// `ok <read> <of>` while an import runs; then how the last one ended.
    fn progress(&self) -> String {
        if let Some(run) = &self.download {
            return run.progress();
        }
        match &self.downloaded {
            Some(Ok(id)) if self.last.is_none() => return format!("ok downloaded {id}"),
            Some(Err(why)) if self.last.is_none() => return format!("ok refused {why}"),
            _ => {}
        }
        match (&self.import, &self.last) {
            (Some(run), _) => format!("ok {} {}", run.at, run.importing.disk()),
            (None, Some(Ok(id))) => format!("ok imported {id}"),
            (None, Some(Err(why))) => format!("ok refused {why}"),
            (None, None) => String::from("ok none"),
        }
    }
}

/// The state word `llm`'s `health` reply gives, as `modelchan` reads it
/// (`trial::health_of`, `listing::running`).
fn state_word(text: &str) -> Option<&'static str> {
    llmproto::health::state_of(text).map(llmproto::health::State::word)
}
