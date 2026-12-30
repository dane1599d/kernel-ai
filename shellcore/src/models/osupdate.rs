//! The person's update from an attached disk: they type `update`, one card
//! names the release, and an Allow installs it and restarts. Only their own
//! line reaches it, as with a restart (`crate::power`): no pack, script or app
//! names it, and no standing rule is on offer. `updated` checks the disk and
//! writes the slot; the Allow goes to it unspent, for the kernel to check.

use crate::actions::Pending;
use crate::{Reply, Shell, actlog::Change, power, script::Checked};
use agentabi::consent::Why;
use alloc::{format, string::String};
use modelchan::osupdate;
use termcore::menu::{Answer, read_answer};

/// The lines that update, after [`power::plain`]. `upgrade` is the packages'.
const LINES: &str =
    "update|update the system|update the computer|check for updates|install the update";

/// Whether `text` is the person asking to update the computer.
pub(crate) fn is_update_line(text: &str) -> bool {
    power::plain(text).is_some_and(|line| LINES.split('|').any(|l| l == line))
}

impl Shell {
    /// An update line: what `updated` says of the disk, or the one question.
    pub(crate) fn update_line(&mut self, request: &str) -> Reply {
        let answer = self.ask_updated(osupdate::CHECK);
        let Some((release, version)) = osupdate::ready(&answer) else {
            return match answer.strip_prefix("ok none ") {
                Some(words) => Reply::ok(words),
                None => Reply::err(answer.trim_start_matches("err ")),
            };
        };
        let id = self.next_id;
        self.next_id += 1;
        let call = osupdate::call_text(release);
        self.host.audit(&format!("request {id}: {call} asks"));
        let checked = Checked::shown_only(&call);
        let subject = Some(format!("Install release {version} and restart"));
        let stay = Some(String::from("your files stay"));
        let reply = self.ask_call_with(id, request, checked, Why::NoUndo, None, subject, stay);
        if let Some(pending) = &mut self.pending {
            pending.model = Some(super::Waiting::Update(release));
        }
        reply
    }

    /// The answer to the update's question. After an Allow the reply comes
    /// back only when the computer did not restart.
    pub(crate) fn answer_update(&mut self, pending: Pending, text: &str, release: u32) -> Reply {
        let (id, request, call) = (pending.id, &pending.request, &pending.checked.script);
        let allow = read_answer(text.trim()).filter(|(answer, _)| *answer == Answer::Allow);
        let Some(badge) = allow.and_then(|(_, granted)| granted.once) else {
            self.record(id, request, call, "declined");
            return Reply::ok(format!("script {id} not run"));
        };
        let answer = self.ask_updated(&osupdate::install(release, badge, id));
        if answer != format!("ok staged {release}") {
            let why = answer.trim_start_matches("err ");
            self.record(id, request, call, &format!("not finished: {why}"));
            // The panel or the window it was typed in is told these words too.
            self.landing.line = Some(String::from(why));
            return Reply::err(why);
        }
        let mut how = pending.how.clone();
        how.consent = String::from("yes");
        let change = Change {
            action: String::from("update_install"),
            owner: String::from("updated"),
            res: String::from("release"),
            before: String::new(),
            after: format!("{release}"),
            inverse: None,
        };
        self.log_change(id, request, call, how, change);
        self.save_log();
        self.host.audit(&format!("request {id}: restarting"));
        let _ = self.host.power_reboot();
        Reply::ok(osupdate::installed(release))
    }

    /// `updated` serves one request at a time: with no answer in time it copies.
    fn ask_updated(&self, request: &str) -> String {
        let answer = self.host.models(request);
        answer.unwrap_or_else(|why| match why.contains("TimedOut") {
            true => String::from("Still copying. Type update to check, then restart."),
            false => why,
        })
    }
}
