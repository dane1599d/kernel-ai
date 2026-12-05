//! What a caller sends `search` and what it answers, as text: one request, one
//! reply, each a few lines in a fixed order. Both are read as hostile and refused
//! whole when anything is out of shape, and what reads writes back byte for byte.
//!
//! ```text
//! search 1                 the request: its version
//! query <words>            what is looked for: printable, one line
//! since <ns>               optional: only files changed at or after it
//! folder <path>            optional: only files under it, a clean path
//! limit <n>                optional: at most n results, 1 to 20
//!
//! ok <n>                   the reply: n results, best first
//! ok <n> keyword-only      the same, found by keyword alone (no embedder)
//! ok <n> [keyword-only] unchecked   the same, but some results were not
//!                          shown: not checked through the caller's Dir, or
//!                          past what one message holds
//! hit <score> <modified_ns> <offset> <len> <path>    n lines; score in 0..=1000;
//!                          the path relative to the caller's Dir
//! err <why>                or why nothing was looked for
//! ```
//!
//! The caller moves its own `Dir` with the request (CALL_H), with READ and
//! ENUMERATE, which it searches by, and DUPLICATE and TRANSFER, which `search`
//! needs to have `fs` say which folder it is (`kai-fs 1`'s `Within`): one
//! without them is answered `err`, and finds nothing.
//!
//! "last week" is the caller's to resolve, with `semindex::since` from the clock:
//! a request names times only as numbers.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use semindex::scope;
use semindex::search::MAX_HITS;

/// The first line of a request.
pub const MAGIC: &str = "search 1";
/// The longest query, in bytes.
pub const MAX_QUERY: usize = 512;
/// The longest why, in bytes.
pub const MAX_WHY: usize = 200;
/// The longest reply: one `kabi` message (`kabi::MAX_MESSAGE`, which the
/// service holds this to). Hits are dropped from the end until it fits.
pub const MAX_REPLY: usize = 8192;
/// The best score a hit has.
pub const MAX_SCORE: u32 = 1000;

/// A query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub query: String,
    pub since_ns: Option<u64>,
    pub folder: Option<String>,
    /// At most this many hits; `None` for [`MAX_HITS`].
    pub limit: Option<usize>,
}

impl Request {
    pub fn encode(&self) -> String {
        let mut out = format!("{MAGIC}\nquery {}", self.query);
        if let Some(since) = self.since_ns {
            out.push_str(&format!("\nsince {since}"));
        }
        if let Some(folder) = &self.folder {
            out.push_str(&format!("\nfolder {folder}"));
        }
        if let Some(limit) = self.limit {
            out.push_str(&format!("\nlimit {limit}"));
        }
        out
    }

    /// The request `text` is, if it is exactly what [`Request::encode`] writes for
    /// a request that may be asked.
    pub fn parse(text: &str) -> Option<Self> {
        let mut lines = text.split('\n');
        if lines.next() != Some(MAGIC) {
            return None;
        }
        let query = lines.next()?.strip_prefix("query ")?;
        if !words_ok(query, MAX_QUERY) {
            return None;
        }
        let mut request = Self {
            query: String::from(query),
            since_ns: None,
            folder: None,
            limit: None,
        };
        let mut rest = lines.peekable();
        if let Some(since) = rest.next_if(|l| l.starts_with("since ")) {
            request.since_ns = Some(number(&since["since ".len()..])?);
        }
        if let Some(folder) = rest.next_if(|l| l.starts_with("folder ")) {
            let folder = &folder["folder ".len()..];
            if !scope::clean(folder) || !scope::within(folder, scope::HOME) {
                return None;
            }
            request.folder = Some(String::from(folder));
        }
        if let Some(limit) = rest.next_if(|l| l.starts_with("limit ")) {
            let limit: usize = number(&limit["limit ".len()..])?;
            if !(1..=MAX_HITS).contains(&limit) {
                return None;
            }
            request.limit = Some(limit);
        }
        rest.next().is_none().then_some(request)
    }
}

/// One file found, as the reply says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    /// From 0 to [`MAX_SCORE`], higher is better.
    pub score: u32,
    pub modified_ns: u64,
    /// The best chunk's place in the file, in bytes: what the caller reads as the
    /// snippet, with its own `Dir`.
    pub offset: u64,
    pub len: u32,
    /// Relative to the caller's `Dir`: a caller holding only `notes/` sees no
    /// folder above it.
    pub path: String,
}

impl Hit {
    /// `semindex`'s hit, its score in thousandths, at `path`, the hit's path
    /// relative to the caller's `Dir`.
    pub fn of(hit: &semindex::Hit, path: &str) -> Self {
        let score = (hit.score.clamp(0.0, 1.0) * MAX_SCORE as f32 + 0.5) as u32;
        Self {
            score: score.min(MAX_SCORE),
            modified_ns: hit.modified_ns,
            offset: hit.offset,
            len: hit.len,
            path: String::from(path),
        }
    }

    fn line(&self) -> String {
        format!(
            "hit {} {} {} {} {}",
            self.score, self.modified_ns, self.offset, self.len, self.path
        )
    }

    fn parse(line: &str) -> Option<Self> {
        let mut fields = line.strip_prefix("hit ")?.splitn(5, ' ');
        let hit = Self {
            score: number(fields.next()?)?,
            modified_ns: number(fields.next()?)?,
            offset: number(fields.next()?)?,
            len: number(fields.next()?)?,
            path: String::from(fields.next()?),
        };
        // Relative to the caller's `Dir`: names under it, never above it. A
        // leading `/` makes an empty name, which `clean` refuses.
        let ok = hit.score <= MAX_SCORE
            && !hit.path.is_empty()
            && scope::clean(&format!("/{}", hit.path));
        ok.then_some(hit)
    }
}

/// What `search` answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    /// The hits, best first: at most [`MAX_HITS`].
    Hits(Vec<Hit>),
    /// The hits, found by keyword alone: the index has no embedder, or its
    /// model could not be mapped.
    Keyword(Vec<Hit>),
    /// The hits, but the search stopped checking results through the
    /// caller's `Dir` before it filled its limit: some results were not
    /// checked, so not shown.
    Unchecked { hits: Vec<Hit>, keyword: bool },
    /// Nothing was looked for, and why.
    Err(String),
}

impl Reply {
    /// The reply's text. A why is made one printable line of at most [`MAX_WHY`]
    /// bytes, whatever it held.
    pub fn encode(&self) -> String {
        match self {
            Self::Hits(hits) => lines(format!("ok {}", hits.len()), hits),
            Self::Keyword(hits) => lines(format!("ok {} keyword-only", hits.len()), hits),
            Self::Unchecked { hits, keyword } => {
                let how = if *keyword { " keyword-only" } else { "" };
                lines(format!("ok {}{how} unchecked", hits.len()), hits)
            }
            Self::Err(why) => format!("err {}", one_line(why)),
        }
    }

    /// The reply `text` is, if it is exactly what [`Reply::encode`] writes.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(why) = text.strip_prefix("err ") {
            return words_ok(why, MAX_WHY).then(|| Self::Err(String::from(why)));
        }
        let mut lines = text.split('\n');
        let first = lines.next()?.strip_prefix("ok ")?;
        let (first, unchecked) = match first.strip_suffix(" unchecked") {
            Some(first) => (first, true),
            None => (first, false),
        };
        let (count, keyword) = match first.strip_suffix(" keyword-only") {
            Some(count) => (count, true),
            None => (first, false),
        };
        let count: usize = number(count)?;
        let hits = lines.map(Hit::parse).collect::<Option<Vec<Hit>>>()?;
        if hits.len() != count || count > MAX_HITS {
            return None;
        }
        Some(match (keyword, unchecked) {
            (keyword, true) => Self::Unchecked { hits, keyword },
            (true, false) => Self::Keyword(hits),
            (false, false) => Self::Hits(hits),
        })
    }

    /// Its hits, however they were found; `None` for an `err`.
    pub fn hits(&self) -> Option<&[Hit]> {
        match self {
            Self::Hits(hits) | Self::Keyword(hits) | Self::Unchecked { hits, .. } => Some(hits),
            Self::Err(_) => None,
        }
    }
}

/// `first`, then each hit's line.
fn lines(first: String, hits: &[Hit]) -> String {
    hits.iter().fold(first, |mut out, hit| {
        out.push('\n');
        out.push_str(&hit.line());
        out
    })
}

/// Printable ASCII words of 1 to `max` bytes, not padded.
fn words_ok(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.bytes().all(|b| (0x20..=0x7e).contains(&b))
        && !text.starts_with(' ')
        && !text.ends_with(' ')
}

/// `text` as one printable line of at most [`MAX_WHY`] bytes: anything else is a
/// `?`, and an empty why says so.
fn one_line(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if (' '..='~').contains(&c) { c } else { '?' })
        .collect();
    out.truncate(MAX_WHY);
    match out.trim() {
        "" => String::from("no reason given"),
        why => String::from(why),
    }
}

/// A number as this module writes one: digits only, no sign, no leading zero.
fn number<T: core::str::FromStr>(text: &str) -> Option<T> {
    let plain = !text.is_empty()
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok()).flatten()
}
