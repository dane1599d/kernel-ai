//! The test host's `pkg` and llm for the shell's agent requests: answers by
//! request, from [`FakeHost`]'s `agent_pkg` list, and each request asked.

use super::*;

/// An answer that stands for its process not answering at all.
pub(super) const SILENT: &str = "pkg did not answer";

impl FakeHost {
    /// `pkg`'s answer to `request`: `unknown`, or no such agent for a
    /// manifest, unless the list has one.
    pub(super) fn fake_agent_pkg(&self, request: &str) -> Result<Result<String, String>, String> {
        self.agent_asked.borrow_mut().push(format!("pkg {request}"));
        if self.pkg_down.get() {
            return Err(String::from(SILENT));
        }
        // `agent-manifest <name> sha256=<hex>` with no answer of its own is
        // answered as `agent-manifest <name>`, as pkg does for a package the
        // store does not hold.
        let plain = request
            .strip_prefix("agent-manifest ")
            .and_then(|rest| rest.split_once(" sha256="))
            .map(|(name, _)| format!("agent-manifest {name}"));
        let said = self
            .agent_answer(request)
            .or_else(|| plain.as_deref().and_then(|p| self.agent_answer(p)));
        let request = plain.as_deref().unwrap_or(request);
        match said {
            Some(Err(why)) if why == SILENT => Err(why),
            Some(said) => Ok(said),
            // pkg's own words for a name it has no agent of.
            None => Ok(Err(match request.strip_prefix("agent-manifest ") {
                Some(name) => format!("no agent called {name} is installed or offered"),
                None => String::from("unknown"),
            })),
        }
    }

    /// llm's answer to `request`: `ok` unless the list has one under
    /// `llm <request>`, an `Err` of which is llm's own words.
    pub(super) fn fake_agent_llm(&self, request: &str) -> Result<String, String> {
        self.agent_asked.borrow_mut().push(format!("llm {request}"));
        match self.agent_answer(&format!("llm {request}")) {
            Some(Err(why)) if why == SILENT => Err(why),
            Some(Ok(said) | Err(said)) => Ok(said),
            None => Ok(String::from("ok")),
        }
    }

    fn agent_answer(&self, request: &str) -> Option<Result<String, String>> {
        let mut once = self.agent_pkg_once.borrow_mut();
        if let Some(at) = once.iter().position(|(asked, _)| asked == request) {
            return Some(once.remove(at).1);
        }
        let answers = self.agent_pkg.borrow();
        let found = answers.iter().find(|(asked, _)| asked == request);
        found.map(|(_, said)| said.clone())
    }
}
