//! `search_files(query, since?, folder?)` (S4; ADR 0013 §4): files about
//! something, found by the `search` service's index.
//!
//! - **The request.** `since` is one of `agentabi::SINCE`, resolved from the
//!   wall clock by `semindex::since`, never the model's arithmetic, since a
//!   file's indexed time is wall time; with no date, `since` is refused; `folder` is a
//!   path under `/home/user`. At most [`LIMIT`] results.
//! - **The caller's own folder.** The shell's host sends its home folder's
//!   `Dir` with the query, so search ranks and returns only what the shell may
//!   read (S3c), each path relative to that folder; it is shown under
//!   `/home/user`, as the `fs_` rows show paths.
//! - **The answer.** Each result's path and a few words around what matched,
//!   read through the shell's own files. It is the files' words, so the script
//!   gets it as Content labelled `search` (`agentabi::SEARCH_FILES`): a found
//!   file worded as an instruction steers nothing to run, and makes no memory.

use crate::host::{FsRead, Host};
use alloc::format;
use alloc::string::String;
use searchcore::text::{Hit, Reply, Request};

/// Most results one search shows.
pub const LIMIT: usize = 5;
/// Most bytes of a file's words shown with a result.
pub const SNIPPET: usize = 160;
/// What a search answers when the service is not there.
pub const NOT_RUNNING: &str = "search is not running";

/// What a `since` is answered when the computer has no date.
pub const NO_DATE: &str = "since needs today's date, and this computer has none: search without it";

/// The `search 1` request for `query`, `since` (one of `agentabi::SINCE`, or
/// empty) and `folder` (under `/home/user`, or empty), at wall-clock time
/// `wall_ns` (nanoseconds since 1970), `None` where there is no date.
pub fn request(
    query: &str,
    since: &str,
    folder: &str,
    wall_ns: Option<u64>,
) -> Result<String, String> {
    if !query.is_ascii() {
        return Err(String::from(
            "search takes plain letters only (ASCII): write the query without accents or symbols",
        ));
    }
    let since_ns = match since.trim() {
        "" => None,
        words if agentabi::SINCE.contains(&words) => {
            let now = wall_ns.ok_or_else(|| String::from(NO_DATE))?;
            semindex::since::resolve(words, now)
        }
        words => {
            return Err(format!(
                "since is {}, not {words:?}",
                agentabi::SINCE.join(", ")
            ));
        }
    };
    let folder = match folder.trim() {
        "" => None,
        path => {
            let rest = crate::script::bind::home_path(path)
                .ok_or_else(|| format!("{path} is not under /home/user"))?;
            Some(match rest.trim_end_matches('/') {
                "" => String::from(semindex::scope::HOME),
                rest => format!("{}/{rest}", semindex::scope::HOME),
            })
        }
    };
    let request = Request {
        query: String::from(query.trim()),
        since_ns,
        folder,
        limit: Some(LIMIT),
    }
    .encode();
    match Request::parse(&request) {
        Some(_) => Ok(request),
        None => Err(String::from("that is not a query search takes")),
    }
}

/// `reply`, the service's answer, as what the script gets: each file's path
/// and the words around what matched, read through `host`'s own files.
pub fn shown(host: &dyn Host, query: &str, reply: &str) -> Result<String, String> {
    let (hits, keyword, unchecked) = match Reply::parse(reply) {
        Some(Reply::Hits(hits)) => (hits, false, false),
        Some(Reply::Keyword(hits)) => (hits, true, false),
        Some(Reply::Unchecked { hits, keyword }) => (hits, keyword, true),
        Some(Reply::Err(why)) => return Err(why),
        None => return Err(String::from("search's answer was out of shape")),
    };
    let mut out = String::new();
    if hits.is_empty() {
        out = format!("no file is about {query:?}");
        if unchecked {
            out.push_str(" (search stopped before checking every result)");
        }
        return Ok(out);
    }
    if keyword {
        out.push_str("(search by meaning was not available: found by keyword)\n");
    }
    if unchecked {
        out.push_str("(search stopped before checking every result: more may match)\n");
    }
    for hit in &hits {
        out.push_str(semindex::scope::HOME);
        out.push('/');
        out.push_str(&hit.path);
        if let Some(words) = snippet(host, hit) {
            out.push_str(": ");
            out.push_str(&words);
        }
        out.push('\n');
    }
    Ok(out)
}

/// The words of `hit`'s chunk, from the file through the shell's own `Dir`
/// (the path is relative to it), on one line and at most [`SNIPPET`] bytes;
/// `None` when it cannot be read.
fn snippet(host: &dyn Host, hit: &Hit) -> Option<String> {
    let rel = hit.path.as_str();
    if rel.is_empty() || rel.starts_with('/') || rel.split('/').any(|part| part == "..") {
        return None;
    }
    let text = host.fs_read(FsRead::Read(rel)).ok()?;
    let start = usize::try_from(hit.offset).ok()?;
    let end = start.saturating_add(hit.len as usize).min(text.len());
    let chunk = text.get(start..end).or_else(|| text.get(start..))?;
    let mut line = String::new();
    for word in chunk.split_whitespace() {
        if line.len() + word.len() + 1 > SNIPPET {
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word.chars().filter(|c| !c.is_control()));
    }
    (!line.is_empty()).then_some(line)
}

/// `search_files` as a script calls it: the request, the service's answer
/// through `host`, and what the script gets.
pub fn search(host: &dyn Host, query: &str, since: &str, folder: &str) -> Result<String, String> {
    let wall_ns = host.unix_seconds().map(|s| s.saturating_mul(1_000_000_000));
    let request = request(query, since, folder, wall_ns)?;
    let reply = host.search_files(&request)?;
    shown(host, query, &reply)
}
