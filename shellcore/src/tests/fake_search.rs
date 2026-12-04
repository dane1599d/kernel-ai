//! The test host's `search` service (S4): a `search 1` query over
//! [`FakeHost`]'s files, a file found when it holds every word of the query,
//! case aside, in its folder; each request is kept, and `search_files` in
//! [`FakeHost::read_errors`] makes the service not answer.

use super::*;
use searchcore::text::{Hit, Reply, Request};

impl FakeHost {
    pub(super) fn fake_search(&self, request: &str) -> Result<String, String> {
        self.search_asked.borrow_mut().push(String::from(request));
        if self.read_errors.borrow().contains(&"search_files") {
            return Err(String::from(crate::searchrows::NOT_RUNNING));
        }
        let Some(request) = Request::parse(request) else {
            return Ok(Reply::Err(String::from("not a search 1 request")).encode());
        };
        let words: Vec<String> = request
            .query
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        let hits: Vec<Hit> = self
            .files
            .borrow()
            .iter()
            .map(|(rel, text)| (format!("/home/user/{rel}"), text))
            .filter(|(path, _)| {
                request
                    .folder
                    .as_deref()
                    .is_none_or(|folder| semindex::scope::within(path, folder))
            })
            .filter(|(_, text)| {
                let text = text.to_lowercase();
                words.iter().all(|w| text.contains(w.as_str()))
            })
            .take(request.limit.unwrap_or(5))
            .enumerate()
            .map(|(n, (path, text))| Hit {
                score: 1000 - n as u32,
                modified_ns: 0,
                offset: 0,
                len: text.len() as u32,
                path,
            })
            .collect();
        Ok(Reply::Keyword(hits).encode())
    }
}
