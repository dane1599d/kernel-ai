//! The `model_*` rows (ADR 0008 §11; P4 task 10), which `updated` carries out
//! through the shell's route to it ([`crate::Host::models`]):
//!
//! - `model_list` answers what `updated` lists, `kai-models 1`, in words;
//! - `model_use` names a stored model the signed role takes for the next
//!   restart, on trial. It runs when the line names the model, and is logged
//!   with `Inverse::Model`, so `undo` puts the model before back;
//! - `model_fetch` imports the attached disk's model (`disk`), or downloads a
//!   signed one (`net`, by its id or the recommended one), held to the signed
//!   role. It always asks once: gigabytes of new bytes. It is logged with
//!   `Inverse::Fetched`, so `undo` removes the blob, or stops the download.
//!   The download asks with its size and host, as `models download <id>` does.
//!
//! What `updated` answers is the OS's own state, so it is the reply as it is.
//!
//! A person types the same rows, before Rhai and with no model running, as a
//! package line is typed ([`parse_line`]): `models` lists, `models use <id>`
//! switches and is logged with its undo, and `models import` asks once, as the
//! AI's `model_fetch` does. On a fresh image no model runs yet, so this is how
//! the first one gets in.
//!
//! The Models window switches through the same row (#556): a person's key or
//! click on Use comes from `desktop` as `use <sha256>` ([`Shell::models_change`]),
//! held as a Settings change is, and is logged with the window's click as its
//! consent and the same undo. An import is not taken from the window: it asks,
//! and only a line on the trusted path can answer.

use crate::actions::{How, Pending};
use crate::actlog::{Change, Entry, Form, State};
use crate::script::Checked;
use crate::tiers::Tier;
use crate::undo::{Inverse, Refused};
use crate::{Reply, Shell};
use agentabi::consent::{Decision, Why};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use comp_models::{Models, Sha256, hex, size};
use modelchan::fetch::{self, Fit};
use modelchan::{listing, offered};

pub(crate) mod osupdate;

/// The one app whose switches the shell takes: the model manager's window, by
/// its plan line's name, the one the image grants `kai:models`.
pub const MODELS_APP: &str = modelchan::asker::WINDOW;
/// The consent a switch from the Models window is logged with: a person's key
/// or click in it.
const CLICK: &str = "user-click:models";

/// What waits on an asked model row's answer.
#[derive(Clone, Debug)]
pub(crate) enum Waiting {
    Use {
        to: Sha256,
        back: Option<Sha256>,
    },
    Fetch,
    /// A download of the signed target `id`, asked as `subject`.
    Download {
        id: String,
        subject: String,
    },
    /// The update disk's release, by its number (`osupdate`).
    Update(u32),
}

impl Shell {
    /// Answers a switch from app `app` (#556): `use <sha256>`, made by a
    /// person's key or click (`user`), run as Kai's `model_use` row with that
    /// consent and logged with its undo. The answer's text, or why not. The
    /// app and `user` are checked here again, whatever `desktop` and
    /// `comphost` did.
    pub fn models_change(
        &mut self,
        app: &str,
        request: &str,
        user: bool,
    ) -> Result<String, String> {
        if app != MODELS_APP {
            return Err(String::from("only the Models window switches the model"));
        }
        let Some(sha) = request
            .strip_prefix(kabi::model::SWITCH)
            .filter(|s| kabi::model::is_sha256_hex(s))
        else {
            return Err(String::from("not a model switch"));
        };
        if !user {
            return Err(String::from("a switch needs a key or a click"));
        }
        let id = self.next_id;
        self.next_id += 1;
        let decision = Decision {
            tier: Tier::Run,
            why: Why::Asked,
        };
        let reply = self.model_use(id, &format!("models: {request}"), sha, decision, CLICK);
        if let Some(why) = self.save_log_told(id) {
            return Err(format!(
                "{}; {}",
                reply.text,
                Shell::unlanded_note(id, &why)
            ));
        }
        match reply.ok {
            true => Ok(reply.text),
            false => Err(reply.text),
        }
    }
}

impl Shell {
    fn models_now(&self) -> Result<Models, String> {
        let text = self.host.models("models")?;
        if let Some(why) = text.strip_prefix("err ") {
            return Err(String::from(why));
        }
        listing::parse(&text).map_err(|why| format!("updated's list: {why}"))
    }

    /// A `model_*` row the AI called, after consent.
    pub(crate) fn model_call(
        &mut self,
        id: u64,
        request: &str,
        row: &str,
        values: &[(&'static str, String)],
        decision: Decision,
    ) -> Reply {
        let name = values
            .iter()
            .find(|(n, _)| *n == "name")
            .map(|(_, v)| v.as_str())
            .unwrap_or_default();
        match row {
            "model_list" => match self.models_now() {
                Ok(models) => Reply::ok(listed(&models)),
                Err(why) => Reply::err(why),
            },
            "model_use" => self.model_use(id, request, name, decision, "asked"),
            "model_fetch" if value(values, "source") == Some("net") => {
                let why = asked_why(decision.why);
                let name = match name {
                    "" => match self.offer_to_download() {
                        Ok(name) => name,
                        Err(why) => return Reply::err(why),
                    },
                    name => String::from(name),
                };
                self.model_download(id, request, &name, why)
            }
            // The attached disk holds one model, imported as it is: a name
            // there would be dropped, so it is refused rather than ignored.
            "model_fetch" if !name.is_empty() => Reply::err(format!(
                "the attached disk's model is imported as it is; to download {name}, fetch it from the net"
            )),
            "model_fetch" => {
                let call = canonical("model_fetch", "disk");
                let why = asked_why(decision.why);
                self.model_ask(id, request, &call, Waiting::Fetch, why, None)
            }
            other => Reply::err(format!("{other} is typed at the prompt for now")),
        }
    }

    /// The model a `model_fetch("net")` with no name downloads: the one the
    /// signed role recommends, if this machine may download it now, else the
    /// first it may. With none, why, as `models` lists it.
    fn offer_to_download(&self) -> Result<String, String> {
        let text = self.host.models("models offers")?;
        if let Some(why) = text.strip_prefix("err ") {
            return Err(format!("no model is downloaded: {why}"));
        }
        let offers = offered::parse(&text)?;
        let fits = |o: &&offered::Offered| o.fit == Fit::Fits;
        let pick = offers.iter().filter(fits).find(|o| o.recommended);
        match pick.or_else(|| offers.iter().find(fits)) {
            Some(offer) => Ok(offer.id.clone()),
            None => Err(String::from(
                "no signed model can be downloaded on this machine now; models lists each one and why",
            )),
        }
    }

    /// A download of the signed target `name` (P5 task 9): `updated` says
    /// whether it may start and how large it is and from where, and the
    /// shell asks once with that (P5 question 6). It brings gigabytes and has
    /// no undo, so it always asks.
    fn model_download(&mut self, id: u64, request: &str, name: &str, why: Why) -> Reply {
        let answer = match self.host.models(&format!("models ask {name}")) {
            Ok(answer) => answer,
            Err(why) => return Reply::err(why),
        };
        let Some(subject) = answer.strip_prefix("ok ") else {
            let why = answer.strip_prefix("err ").unwrap_or(&answer);
            return Reply::err(format!("{name} is not downloaded: {why}"));
        };
        let call = download_call(name);
        let waiting = Waiting::Download {
            id: String::from(name),
            subject: String::from(subject),
        };
        let subject = Some(String::from(subject));
        self.model_ask(id, request, &call, waiting, why, subject)
    }

    /// `model_use` of `name`; a switch that runs is logged with `consent`.
    fn model_use(
        &mut self,
        id: u64,
        request: &str,
        name: &str,
        decision: Decision,
        consent: &str,
    ) -> Reply {
        let models = match self.models_now() {
            Ok(models) => models,
            Err(why) => return Reply::err(why),
        };
        let Some(row) = models.find(name) else {
            return Reply::err(format!("no model {name}: model_list names them"));
        };
        let to = row.sha256;
        if models.use_model(&to).is_none() {
            let why = match models.next() == Some(to) {
                true => "the next restart uses it already",
                false => "it is not a stored model the signed role takes",
            };
            return Reply::err(format!("{}: {why}", row.name()));
        }
        let back = models.next();
        let call = canonical("model_use", name);
        match (decision.tier, decision.why) {
            // A model the AI picked for a vague line asks once.
            (Tier::Run, Why::TakenAs) => self.model_ask(
                id,
                request,
                &call,
                Waiting::Use { to, back },
                Why::TakenAs,
                None,
            ),
            (Tier::Run, _) => {
                let how = How {
                    form: Form::Call,
                    tier: Tier::Run,
                    consent: String::from(consent),
                };
                self.model_switch(id, request, &call, to, back, how)
            }
            (_, why) => self.model_ask(id, request, &call, Waiting::Use { to, back }, why, None),
        }
    }

    /// Asks once for a model row; `subject` puts what it does before the call
    /// ("Download 2.3 GiB from huggingface.co with model_fetch(...)?"), also
    /// when the question is too long for the menu and is asked as y/n.
    fn model_ask(
        &mut self,
        id: u64,
        request: &str,
        call: &str,
        waiting: Waiting,
        why: Why,
        subject: Option<String>,
    ) -> Reply {
        self.host.audit(&format!("request {id}: {call} asks"));
        let checked = Checked::shown_only(call);
        // A fetch has an undo, so `Why::NoUndo`'s words would be wrong; it asks
        // for the gigabytes it brings. Consent's own reasons still win.
        let own = matches!(waiting, Waiting::Fetch | Waiting::Download { .. })
            .then(|| String::from(FETCH_REASON));
        let mut reply = self.ask_call_with(id, request, checked, why, None, subject.clone(), own);
        if let Some(subject) = subject
            && reply.confirm.is_some()
            && reply.text.starts_with("Run ")
        {
            reply.text = format!("{subject}. {}", reply.text);
        }
        if let Some(pending) = &mut self.pending {
            pending.model = Some(waiting);
        }
        reply
    }

    /// The answer to a model row's menu: an Allow whose ONCE checks makes it.
    pub(crate) fn answer_model(&mut self, pending: Pending, text: &str) -> Reply {
        let id = pending.id;
        let Some(waiting) = pending.model.clone() else {
            return Reply::err("nothing to confirm");
        };
        if let Waiting::Update(release) = waiting {
            return self.answer_update(pending, text, release);
        }
        if let Err(reply) = self.allowed(&pending, text) {
            return reply;
        }
        let how = How {
            consent: String::from("yes"),
            ..pending.how.clone()
        };
        let call = pending.checked.script.clone();
        let reply = match waiting {
            Waiting::Update(_) => return Reply::err("nothing to confirm"),
            Waiting::Use { to, back } => {
                self.model_switch(id, &pending.request, &call, to, back, how)
            }
            Waiting::Fetch => self.model_fetch(id, &pending.request, &call, how),
            Waiting::Download { id: name, subject } => {
                self.model_download_run(id, &pending.request, &call, how, &name, &subject)
            }
        };
        self.remember(&pending, &reply.text);
        reply
    }

    /// `model_use` made, and logged with the model before as its undo.
    fn model_switch(
        &mut self,
        id: u64,
        request: &str,
        call: &str,
        to: Sha256,
        back: Option<Sha256>,
        how: How,
    ) -> Reply {
        let answer = match self.host.models(&format!("models use {}", hex(&to))) {
            Ok(answer) => answer,
            Err(why) => return Reply::err(why),
        };
        if !answer.starts_with("ok ") {
            return Reply::err(answer.trim_start_matches("err ").to_string());
        }
        let name = |sha: Option<Sha256>| sha.map_or_else(|| String::from("none"), |s| hex(&s));
        let change = Change {
            action: String::from("model_use"),
            owner: String::from("updated"),
            res: String::from("model"),
            before: name(back),
            after: name(Some(to)),
            inverse: Some(Inverse::Model { back, from: to }),
        };
        self.log_change(id, request, call, how, change);
        Reply::ok(String::from(
            "Done: the next restart uses it, on trial; the model before comes back if it does not load. undo",
        ))
    }

    fn model_fetch(&mut self, id: u64, request: &str, call: &str, how: How) -> Reply {
        let answer = match self.host.models("models import") {
            Ok(answer) => answer,
            Err(why) => return Reply::err(why),
        };
        let mut words = answer.split(' ');
        let (Some("ok"), Some("importing"), Some(target), Some(length)) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            return Reply::err(answer.trim_start_matches("err ").to_string());
        };
        let length = length.parse().map_or_else(|_| String::from(length), size);
        let change = Change {
            action: String::from("model_fetch"),
            owner: String::from("updated"),
            res: String::from("model-store"),
            before: String::new(),
            after: String::from(target),
            inverse: self.fetched(target),
        };
        self.log_change(id, request, call, how, change);
        Reply::ok(format!(
            "Importing {target} ({length}) from the attached disk, checked against the signed role; model_list shows when it is stored"
        ))
    }

    /// The asked download, started in `updated` after an Allow, and logged
    /// with its undo, which stops it or removes the blob it stored.
    fn model_download_run(
        &mut self,
        id: u64,
        request: &str,
        call: &str,
        how: How,
        name: &str,
        subject: &str,
    ) -> Reply {
        let answer = match self.host.models(&format!("models download {name}")) {
            Ok(answer) => answer,
            Err(why) => return Reply::err(why),
        };
        if !answer.starts_with("ok downloading ") {
            return Reply::err(answer.trim_start_matches("err ").to_string());
        }
        let change = Change {
            action: String::from("model_fetch"),
            owner: String::from("updated"),
            res: String::from("model-store"),
            before: String::new(),
            after: String::from(name),
            inverse: self.fetched(name).or_else(|| embedder_sha(&answer)),
        };
        self.log_change(id, request, call, how, change);
        let what = subject.strip_prefix("Download ").unwrap_or(subject);
        let shows = match embedder_sha(&answer) {
            Some(_) => "search's status says when it can use it",
            None => "model_list shows when it is stored",
        };
        Reply::ok(format!(
            "Downloading {name}, {what}; each 2 MiB part is checked against the signed models role before it is kept, and a cut download goes on where it stopped. {shows}"
        ))
    }

    fn log_change(&mut self, id: u64, request: &str, call: &str, how: How, change: Change) {
        self.log.push(Entry {
            agent: agentid::Name::kai(),
            id,
            t_ns: self.host.now_ns(),
            form: how.form,
            of: None,
            tier: Some(how.tier),
            pack: None,
            consent: how.consent,
            state: State::Done,
            request: String::from(request),
            script: String::from(call),
            outcome: String::from("ran"),
            changes: alloc::vec![change],
        });
    }

    /// `undo` of `model_use`: the model before for the next restart, while the
    /// next restart's model is still `from`, or (`anyway`) whatever it is.
    /// The undo of fetching signed model `id`: the blob the role names for it.
    /// None when the role does not name it, which `updated` never imports or
    /// downloads, or when `updated` cannot be asked: the fetch is logged with
    /// no undo, as before.
    fn fetched(&self, id: &str) -> Option<Inverse> {
        let models = self.models_now().ok()?;
        let signed = models.signed.iter().find(|s| s.id == id)?;
        Some(Inverse::Fetched { sha: signed.sha256 })
    }

    /// Undoes a `model_fetch`: `updated` removes blob `sha`, or stops its
    /// download and drops the part downloaded. It refuses, in its own words,
    /// while the blob runs or is on trial.
    pub(crate) fn model_unfetch(&mut self, sha: Sha256) -> Result<String, String> {
        let answer = self.host.models(&format!("models remove {}", hex(&sha)))?;
        match answer.strip_prefix("err ") {
            Some(why) => Err(String::from(why)),
            None => Ok(String::from(UNFETCHED)),
        }
    }

    pub(crate) fn model_back(
        &mut self,
        back: Option<Sha256>,
        from: Sha256,
        anyway: bool,
    ) -> Result<String, Refused> {
        let back = back.ok_or_else(|| {
            Refused::Failed(String::from(
                "no model was in use before, so there is none to go back to",
            ))
        })?;
        let models = self.models_now().map_err(Refused::Failed)?;
        let next = models.next();
        if next != Some(from) && !anyway {
            let now = next.map_or_else(|| String::from("none"), |s| String::from(&hex(&s)[..12]));
            return Err(Refused::Moved(now));
        }
        let answer = self
            .host
            .models(&format!("models use {}", hex(&back)))
            .map_err(Refused::Failed)?;
        match answer.starts_with("ok ") {
            true => Ok(String::from("the model before, from the next restart")),
            false => Err(Refused::Failed(answer)),
        }
    }
}

/// A typed `models` line: what it asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Line {
    List,
    Import,
    Use(String),
    Download(String),
}

/// Reads `text` as a `models` line. `None` when its first word is not
/// `models`, so the line goes on to Rhai or the AI; `Some(Err)` when it starts
/// like one but is not right.
pub(crate) fn parse_line(text: &str) -> Option<Result<Line, String>> {
    let words: Vec<&str> = text.split_whitespace().collect();
    Some(match words.as_slice() {
        ["models"] => Ok(Line::List),
        ["models", "import"] => Ok(Line::Import),
        ["models", "use", name] => Ok(Line::Use(String::from(*name))),
        ["models", "download", name] => Ok(Line::Download(String::from(*name))),
        ["models", ..] => Err(String::from(
            "models, models import, models download <id> or models use <id> (models lists \
             the ids); to ask Kai about models, start with ask",
        )),
        _ => return None,
    })
}

impl Shell {
    /// A typed `models` line, held as a typed `install` is: the person's own
    /// line names what it does, through the rows the AI calls. The list
    /// answers, with the signed models this machine may download; a switch
    /// runs, logged as typed, with its undo; an import or a download asks
    /// once, for the gigabytes it brings.
    pub(crate) fn models_line(&mut self, request: &str, parsed: Result<Line, String>) -> Reply {
        let line = match parsed {
            Ok(line) => line,
            Err(why) => return Reply::err(why),
        };
        let id = self.next_id;
        self.next_id += 1;
        let typed = |why| Decision {
            tier: Tier::Run,
            why,
        };
        match line {
            Line::List => {
                let mut reply = self.model_call(id, request, "model_list", &[], typed(Why::Read));
                if reply.ok
                    && let Some(offers) = self.offers_text()
                {
                    reply.text = format!("{}\n{offers}", reply.text);
                }
                reply
            }
            Line::Import => self.model_call(id, request, "model_fetch", &[], typed(Why::Asked)),
            Line::Use(name) => self.model_use(id, request, &name, typed(Why::Asked), "typed"),
            Line::Download(name) => self.model_download(id, request, &name, Why::Asked),
        }
    }

    /// The signed models not stored yet, each with whether this machine may
    /// download it now (`updated`'s `models offers`); `None` when there are
    /// none. Why `updated` could not say is said, not dropped.
    fn offers_text(&self) -> Option<String> {
        let parsed =
            self.host
                .models("models offers")
                .and_then(|text| match text.strip_prefix("err ") {
                    Some(why) => Err(String::from(why)),
                    None => offered::parse(&text),
                });
        let offers = match parsed {
            Ok(offers) => offers,
            Err(why) => return Some(format!("Downloads: none listed ({why})")),
        };
        let lines: Vec<String> = offers
            .iter()
            .filter(|o| o.fit != Fit::Stored)
            .map(|o| {
                let fit = match o.fit {
                    Fit::Fits if o.recommended => String::from("fits, recommended"),
                    Fit::Memory { need_mib, have_mib } => {
                        fetch::Refused::Memory { need_mib, have_mib }.why()
                    }
                    Fit::Disk { need, free } => fetch::Refused::Disk { need, free }.why(),
                    Fit::Fits | Fit::Stored => String::from("fits"),
                };
                format!("  {}: {fit}", o.id)
            })
            .collect();
        if lines.is_empty() {
            return None;
        }
        Some(format!(
            "To download one: models download <id>\n{}",
            lines.join("\n")
        ))
    }
}

/// The canonical call a typed `models download <id>` asks with and logs:
/// `model_fetch("net", "qwen3-1.7b")`.
fn download_call(name: &str) -> String {
    use termcore::once::{CallArg, call_text};
    call_text("model_fetch", &[CallArg::Text("net"), CallArg::Text(name)])
        .unwrap_or_else(|| String::from("model_fetch"))
}

/// Why a `model_fetch` asks: a line that plainly asked for it asks for the
/// gigabytes it brings ([`FETCH_REASON`]) and opens on Allow. Anything else
/// keeps consent's reason: one Kai picked for a vague line (`TakenAs`), was
/// steered into, or added, says so and opens on Deny; a model's own pick never
/// opens on Allow.
fn asked_why(why: Why) -> Why {
    match why {
        Why::NoUndo => Why::Asked,
        why => why,
    }
}

/// What undoing a `model_fetch` says. The store drops the blob from every older
/// undo snapshot too, so no undo brings it back; its space is free a moment
/// after, once the store's clean-up has run.
const UNFETCHED: &str =
    "the fetched model removed for good (no undo brings it back); its space frees in a moment";

/// A `model_fetch`'s own reason to ask, on its card and its y/n question.
const FETCH_REASON: &str = "it brings gigabytes; undo removes it";

/// The value of the argument `arg` a row was called with, if given.
fn value<'a>(values: &'a [(&'static str, String)], arg: &str) -> Option<&'a str> {
    values
        .iter()
        .find(|(n, _)| *n == arg)
        .map(|(_, v)| v.as_str())
}

/// The canonical call for a model row: `model_use("qwen3-1.7b")`.
fn canonical(action: &str, arg: &str) -> String {
    termcore::once::call_text(action, &[termcore::once::CallArg::Text(arg)])
        .unwrap_or_else(|| String::from(action))
}

/// The list in words, one model a line, as the model manager shows it.
fn listed(models: &Models) -> String {
    let rows = models.rows();
    if rows.is_empty() {
        return String::from("no models: none is stored and the signed role names none");
    }
    let lines: Vec<String> = rows
        .iter()
        .map(|r| {
            let state = match r.state {
                comp_models::State::Running if models.store.on_trial => "in use, on trial",
                comp_models::State::Running => "in use",
                comp_models::State::Next => "from the next restart",
                comp_models::State::Stored => "stored",
                comp_models::State::Available => "signed, not stored",
            };
            let id = r.signed.map_or(String::new(), |s| format!(" ({})", s.id));
            format!(
                "{}{id}: {state}, {}, {}",
                r.name(),
                size(r.length),
                r.licence()
            )
        })
        .collect();
    lines.join("\n")
}

/// The embedder's SHA-256 in `updated`'s download answer, `ok downloading <id>
/// <length> <host> <sha>`: an embedder is no chat model, so the role's models
/// do not name it, and its undo is the answer's.
fn embedder_sha(answer: &str) -> Option<Inverse> {
    let sha = answer.split(' ').nth(5)?;
    listing::sha256(sha)
        .ok()
        .map(|sha| Inverse::Fetched { sha })
}
