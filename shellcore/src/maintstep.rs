//! What the `maint` agent may ask the shell (ADR 0013 section 7, row X1): to read
//! the supervisor's records of the services, and to post a line for the panel.
//! It reads and proposes; it has no step that changes anything.
//!
//! The lines it posts have a queue of their own, small, so they never push out a
//! goal's. The shell gives them to `desktop` under `maint`'s name
//! ([`Shell::take_maint_posts`]).

use crate::goalqueue::one_line;
use crate::{Reply, Shell};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// What any other agent is told.
pub const MAINT_ONLY: &str = "only the maint agent reads the services";
/// The most of `maint`'s lines waiting for the panel.
const MAX_MAINT_POSTS: usize = 4;

/// `maint`'s lines for the panel, not yet given to `desktop`.
#[derive(Default)]
pub(crate) struct MaintBook {
    posts: Vec<String>,
}

impl Shell {
    /// `agent-step services` and `agent-step post <line>`, for `maint`'s badge
    /// only: `None` for any other step. `services` answers `ok services` and then
    /// the supervisor's own records, `name:pid:flags:times ...`, which `maint`
    /// reads; the shell does not look inside.
    pub(crate) fn maint_step(&mut self, caller: &agentid::Caller, text: &str) -> Option<Reply> {
        let post = text.strip_prefix("post ");
        let is_maint = caller.name().as_str() == "maint";
        // `post` is `goals`' door's for everyone else (`goalqueue` refuses it).
        if text != "services" && !(post.is_some() && is_maint) {
            return None;
        }
        if !is_maint {
            return Some(Reply::err(MAINT_ONLY));
        }
        Some(match post {
            Some(line) => self.maint_post(line),
            None => match self.host.service_health() {
                Err(why) => Reply::err(why),
                Ok(text) => match text.strip_prefix("ok") {
                    Some(rest) => Reply::ok(format!("services{rest}")),
                    None => Reply::err(one_line(&text)),
                },
            },
        })
    }

    /// One line, kept as one printable line; the oldest goes when
    /// [`MAX_MAINT_POSTS`] wait.
    fn maint_post(&mut self, line: &str) -> Reply {
        let line = one_line(line);
        if line.is_empty() {
            return Reply::err("usage: agent-step post <line>");
        }
        let posts = &mut self.maint_book.posts;
        if posts.len() >= MAX_MAINT_POSTS {
            posts.remove(0);
        }
        posts.push(line);
        Reply::ok("posted")
    }

    /// The lines `maint` posted since the last call, oldest first.
    pub fn take_maint_posts(&mut self) -> Vec<String> {
        core::mem::take(&mut self.maint_book.posts)
    }
}
