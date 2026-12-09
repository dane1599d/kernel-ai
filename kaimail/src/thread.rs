//! Conversation threading for Mail: Jamie Zawinski's algorithm, as Netscape
//! and Thunderbird use it.
//!
//! 1. Each message gets a container keyed by its `Message-ID`, and the IDs in
//!    its `References` (or, when that has none, `In-Reply-To`) are linked
//!    parent to child, each missing one standing in as an empty container.
//!    A link that would make a loop is not made, and a message's own
//!    references set its parent; when it has none, or its last reference
//!    can't be linked, it keeps the one another message's references gave
//!    it.
//! 2. Empty containers are pruned: one with no children goes, and one with
//!    children gives them to its parent (at the top, only a single child).
//! 3. Threads at the top with the same base subject (`Re:`, `Fwd:`, `Fw:`,
//!    `Aw:`, `Sv:`, `Wg:` and `[list]` tags stripped, repeated and with
//!    counts like `Re[2]:`) are put together, as long as no thread gets two
//!    originals of its subject: messages with that base subject and no
//!    reply or forward mark. The others join the earliest original (by
//!    date, then `Message-ID`, then the other headers), not the first one
//!    the input gives.
//! 4. Siblings are sorted by date, then by their place in the input, so the
//!    order is stable.
//!
//! Every step is bounded: references per message ([`ThreadLimits`]), the
//! empty containers made for missing parents, and how far up a loop check
//! walks (which is also how deep a thread can grow by a link). Containers
//! sit in one array as linked lists with `u32` links, so moving a message
//! costs one step, and nothing here recurses.

use crate::Error;
use crate::header::{self, Headers};
use crate::text::decode_words;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;

const NONE: u32 = u32::MAX;

/// The ceilings of [`thread`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThreadLimits {
    /// Messages in one call.
    pub max_messages: usize,
    /// IDs read from one message's `References`: the last ones, its
    /// nearest ancestors.
    pub max_references: usize,
    /// Empty containers made for IDs no message has. Past it, such an ID
    /// is passed over.
    pub max_placeholders: usize,
    /// How far up a loop check walks before a link is refused: the deepest
    /// a link can attach a message.
    pub max_depth: usize,
}

impl Default for ThreadLimits {
    fn default() -> Self {
        ThreadLimits {
            max_messages: 1 << 20,
            max_references: 64,
            max_placeholders: 1 << 18,
            max_depth: 256,
        }
    }
}

/// One message, as its headers give it: the raw `Message-ID`,
/// `In-Reply-To`, `References` and `Subject` values (empty if absent), and
/// a date in seconds the caller read (from `Date`, or the server's
/// `INTERNALDATE`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mail<'a> {
    pub message_id: &'a str,
    pub in_reply_to: &'a str,
    pub references: &'a str,
    pub subject: &'a str,
    pub date: i64,
}

impl<'a> Mail<'a> {
    pub fn from_headers(h: &'a Headers, date: i64) -> Self {
        let get = |name| h.get(name).unwrap_or("");
        Mail {
            message_id: get("Message-ID"),
            in_reply_to: get("In-Reply-To"),
            references: get("References"),
            subject: get("Subject"),
            date,
        }
    }
}

/// What threading passed over, and why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Messages with a `Message-ID` another had first: each threads as if
    /// it had none.
    pub duplicate_ids: usize,
    /// Messages with no `Message-ID`, or a malformed one.
    pub missing_ids: usize,
    /// References dropped past [`ThreadLimits::max_references`].
    pub references_cut: usize,
    /// IDs passed over past [`ThreadLimits::max_placeholders`].
    pub placeholders_refused: usize,
    /// Links not made because they would close a loop (a message that is
    /// its own ancestor, or refers to itself).
    pub loops: usize,
    /// Links not made because the loop check reached
    /// [`ThreadLimits::max_depth`].
    pub too_deep: usize,
}

#[derive(Clone, Copy, Debug)]
struct Container {
    /// The message's place in the input, or `NONE` for an empty container.
    message: u32,
    parent: u32,
    first: u32,
    last: u32,
    prev: u32,
    next: u32,
}

impl Container {
    const EMPTY: Container = Container {
        message: NONE,
        parent: NONE,
        first: NONE,
        last: NONE,
        prev: NONE,
        next: NONE,
    };
}

/// The threads, as a forest over the input's messages.
#[derive(Clone, Debug)]
pub struct Threads {
    nodes: Vec<Container>,
    roots: Vec<u32>,
    report: Report,
}

/// A node of a thread: a message, or an empty container that holds a
/// thread's messages together.
#[derive(Clone, Copy, Debug)]
pub struct Node<'t> {
    threads: &'t Threads,
    at: u32,
}

impl<'t> Node<'t> {
    /// The message's place in the input, or `None` for an empty container.
    pub fn message(&self) -> Option<usize> {
        let m = self.threads.nodes[self.at as usize].message;
        (m != NONE).then_some(m as usize)
    }

    /// Its children, in order.
    pub fn children(&self) -> impl Iterator<Item = Node<'t>> + 't {
        let threads = self.threads;
        let mut at = threads.nodes[self.at as usize].first;
        core::iter::from_fn(move || {
            if at == NONE {
                return None;
            }
            let node = Node { threads, at };
            at = threads.nodes[at as usize].next;
            Some(node)
        })
    }
}

impl Threads {
    /// The threads, in order.
    pub fn roots(&self) -> impl Iterator<Item = Node<'_>> + '_ {
        self.roots.iter().map(|&at| Node { threads: self, at })
    }

    /// Every node, each thread in turn, parents before children, with its
    /// depth (0 at the top).
    pub fn walk(&self) -> impl Iterator<Item = (usize, Node<'_>)> + '_ {
        let mut root = 0;
        let mut at = NONE;
        let mut depth = 0;
        core::iter::from_fn(move || {
            if at == NONE {
                at = *self.roots.get(root)?;
                root += 1;
                depth = 0;
                return Some((0, Node { threads: self, at }));
            }
            let n = &self.nodes[at as usize];
            if n.first != NONE {
                at = n.first;
                depth += 1;
            } else {
                // Up until a node has a next sibling, or the thread ends.
                loop {
                    if depth == 0 {
                        at = NONE;
                        break;
                    }
                    let n = &self.nodes[at as usize];
                    if n.next != NONE {
                        at = n.next;
                        break;
                    }
                    at = n.parent;
                    depth -= 1;
                }
                if at == NONE {
                    at = *self.roots.get(root)?;
                    root += 1;
                    depth = 0;
                }
            }
            Some((depth, Node { threads: self, at }))
        })
    }

    pub fn report(&self) -> Report {
        self.report
    }
}

/// The base subject of `raw` (encoded words decoded, white space collapsed),
/// and whether anything was stripped as a reply or forward mark.
pub fn base_subject(raw: &str) -> (String, bool) {
    const MARKS: [&str; 6] = ["re", "fwd", "fw", "aw", "sv", "wg"];
    let decoded = decode_words(raw);
    let mut s = decoded.as_str();
    let mut reply = false;
    loop {
        s = s.trim_start();
        // A list tag: `[list]`, short and closed.
        if let Some(rest) = s.strip_prefix('[')
            && let Some(end) = rest.find(']')
            && end <= 64
        {
            s = &rest[end + 1..];
            continue;
        }
        let word = s.bytes().take_while(u8::is_ascii_alphabetic).count();
        if !MARKS.iter().any(|m| s[..word].eq_ignore_ascii_case(m)) {
            break;
        }
        // `Re:`, `Re[2]:`, `Re(2):`, `Re :`.
        let mut rest = &s[word..];
        for (open, close) in [('[', ']'), ('(', ')')] {
            if let Some(inner) = rest.strip_prefix(open)
                && let Some(end) = inner.find(close)
                && inner[..end].bytes().all(|b| b.is_ascii_digit())
            {
                rest = &inner[end + 1..];
            }
        }
        match rest.trim_start_matches(' ').strip_prefix(':') {
            Some(after) => {
                s = after;
                reply = true;
            }
            None => break,
        }
    }
    let mut s = s.trim_end();
    // As bytes: the last five may start inside a character, and when they
    // are `(fwd)` the cut before them is between two.
    while s.len() >= 5 && s.as_bytes()[s.len() - 5..].eq_ignore_ascii_case(b"(fwd)") {
        s = s[..s.len() - 5].trim_end();
        reply = true;
    }
    let mut out = String::with_capacity(s.len());
    for word in s.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    (out, reply)
}

struct Builder {
    nodes: Vec<Container>,
    report: Report,
    max_depth: usize,
}

impl Builder {
    fn add(&mut self, message: u32) -> u32 {
        let at = self.nodes.len() as u32;
        self.nodes.push(Container {
            message,
            ..Container::EMPTY
        });
        at
    }

    fn unlink(&mut self, c: u32) {
        let Container {
            parent, prev, next, ..
        } = self.nodes[c as usize];
        if parent == NONE {
            return;
        }
        match prev {
            NONE => self.nodes[parent as usize].first = next,
            p => self.nodes[p as usize].next = next,
        }
        match next {
            NONE => self.nodes[parent as usize].last = prev,
            n => self.nodes[n as usize].prev = prev,
        }
        let n = &mut self.nodes[c as usize];
        (n.parent, n.prev, n.next) = (NONE, NONE, NONE);
    }

    /// Makes `c` (which has no parent) the last child of `p`.
    fn link(&mut self, p: u32, c: u32) {
        let last = self.nodes[p as usize].last;
        let n = &mut self.nodes[c as usize];
        (n.parent, n.prev, n.next) = (p, last, NONE);
        match last {
            NONE => self.nodes[p as usize].first = c,
            l => self.nodes[l as usize].next = c,
        }
        self.nodes[p as usize].last = c;
    }

    /// Whether `c` may be a child of `p`: not if `c` is `p` or one of its
    /// ancestors, or `p` is deeper than the walk may go (each refusal is
    /// counted). `c`'s own parent, if it has one, changes nothing here.
    fn may_link(&mut self, p: u32, c: u32) -> bool {
        let mut x = p;
        let mut steps = 0;
        while x != NONE {
            if x == c {
                self.report.loops += 1;
                return false;
            }
            if steps == self.max_depth {
                self.report.too_deep += 1;
                return false;
            }
            x = self.nodes[x as usize].parent;
            steps += 1;
        }
        true
    }

    /// Makes `c` (which has no parent) a child of `p`, if it may be.
    fn try_link(&mut self, p: u32, c: u32) {
        if self.may_link(p, c) {
            self.link(p, c);
        }
    }

    /// Moves every child of `from` to `to`, in order, before `before`
    /// (`NONE`: at the end).
    fn adopt(&mut self, from: u32, to: u32, before: u32) {
        while let Some(c) = Some(self.nodes[from as usize].first).filter(|&c| c != NONE) {
            self.unlink(c);
            if before == NONE {
                self.link(to, c);
                continue;
            }
            let prev = self.nodes[before as usize].prev;
            let n = &mut self.nodes[c as usize];
            (n.parent, n.prev, n.next) = (to, prev, before);
            self.nodes[before as usize].prev = c;
            match prev {
                NONE => self.nodes[to as usize].first = c,
                p => self.nodes[p as usize].next = c,
            }
        }
    }

    /// Every container below the tops in `roots`, children before parents.
    fn post_order(&self, roots: &[u32]) -> Vec<u32> {
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<(u32, bool)> = roots.iter().rev().map(|&r| (r, false)).collect();
        while let Some((x, done)) = stack.pop() {
            if done {
                out.push(x);
                continue;
            }
            stack.push((x, true));
            let mut c = self.nodes[x as usize].last;
            while c != NONE {
                stack.push((c, false));
                c = self.nodes[c as usize].prev;
            }
        }
        out
    }

    /// Every container below `t`, parents before children: one walk, with
    /// no stack.
    fn below(&self, t: u32) -> impl Iterator<Item = u32> + '_ {
        let mut at = self.nodes[t as usize].first;
        core::iter::from_fn(move || {
            if at == NONE {
                return None;
            }
            let here = at;
            if self.nodes[at as usize].first != NONE {
                at = self.nodes[at as usize].first;
            } else {
                // Up until a node has a next sibling, or the walk is back
                // at `t`.
                loop {
                    let n = &self.nodes[at as usize];
                    if n.next != NONE {
                        at = n.next;
                        break;
                    }
                    at = n.parent;
                    if at == t {
                        at = NONE;
                        break;
                    }
                }
            }
            Some(here)
        })
    }

    fn tops(&self) -> Vec<u32> {
        (0..self.nodes.len() as u32)
            .filter(|&i| {
                let n = &self.nodes[i as usize];
                n.parent == NONE && (n.message != NONE || n.first != NONE)
            })
            .collect()
    }
}

/// Threads `mails`. Refused only when there are more than
/// [`ThreadLimits::max_messages`]; anything else malformed is passed over
/// and counted in [`Threads::report`].
pub fn thread(mails: &[Mail<'_>], lim: &ThreadLimits) -> Result<Threads, Error> {
    if mails.len() > lim.max_messages.min(NONE as usize - 1) {
        return Err(Error::TooLarge("messages to thread"));
    }
    let mut b = Builder {
        nodes: Vec::with_capacity(mails.len()),
        report: Report::default(),
        max_depth: lim.max_depth,
    };
    let mut ids: BTreeMap<&str, u32> = BTreeMap::new();
    let mut placeholders = 0;
    for (i, m) in mails.iter().enumerate() {
        let c = match header::message_id(m.message_id) {
            Some(id) => match ids.get(id) {
                Some(&c) if b.nodes[c as usize].message == NONE => c,
                Some(_) => {
                    b.report.duplicate_ids += 1;
                    b.add(NONE)
                }
                None => {
                    let c = b.add(NONE);
                    ids.insert(id, c);
                    c
                }
            },
            None => {
                b.report.missing_ids += 1;
                b.add(NONE)
            }
        };
        b.nodes[c as usize].message = i as u32;
        let (mut refs, cut) = header::msg_ids(m.references, lim.max_references);
        b.report.references_cut += cut;
        // In-Reply-To stands in for a References with no ID (JWZ, RFC
        // 5256): added to the end of one, it could put one thread under
        // another. IDs past the cut were there all the same.
        if refs.is_empty()
            && cut == 0
            && let Some(irt) = header::message_id(m.in_reply_to)
        {
            refs.push(irt);
        }
        let mut prev = NONE;
        for r in refs {
            // A message's own ID in its references breaks the chain there:
            // it can't be an ancestor of what follows, or of itself.
            if ids.get(r) == Some(&c) {
                b.report.loops += 1;
                prev = NONE;
                continue;
            }
            let rc = match ids.get(r) {
                Some(&x) => x,
                None if placeholders >= lim.max_placeholders => {
                    b.report.placeholders_refused += 1;
                    prev = NONE;
                    continue;
                }
                None => {
                    placeholders += 1;
                    let x = b.add(NONE);
                    ids.insert(r, x);
                    x
                }
            };
            // Links already made stand: only a container with no parent
            // gets one from a reference chain.
            if prev != NONE && rc != c && b.nodes[rc as usize].parent == NONE {
                b.try_link(prev, rc);
            }
            prev = rc;
        }
        // The message's last reference says where it goes. With none, or
        // one that can't be linked, it keeps the parent another's
        // references gave it.
        if prev != NONE && b.may_link(prev, c) {
            b.unlink(c);
            b.link(prev, c);
        }
    }
    drop(ids);
    prune(&mut b);
    group(&mut b, mails);
    let roots = sort(&mut b, mails);
    Ok(Threads {
        nodes: b.nodes,
        roots,
        report: b.report,
    })
}

/// JWZ's step 4: empty containers go, and give their children to their
/// parents; at the top, only a single child is promoted.
fn prune(b: &mut Builder) {
    let tops = b.tops();
    for x in b.post_order(&tops) {
        let n = b.nodes[x as usize];
        if n.message != NONE {
            continue;
        }
        if n.first == NONE {
            b.unlink(x);
        } else if n.parent != NONE {
            b.adopt(x, n.parent, x);
            b.unlink(x);
        } else if n.first == n.last {
            b.unlink(n.first);
        }
    }
}

/// A top's subject: its message's, or for an empty container its
/// lowest-ranked child's (by [`rank`]), so the order children were linked
/// in, which follows the input, doesn't choose it.
fn top_subject(b: &Builder, mails: &[Mail<'_>], top: u32) -> Option<(String, bool)> {
    let n = &b.nodes[top as usize];
    let m = if n.message != NONE {
        n.message
    } else {
        let mut first: Option<Rank<'_>> = None;
        let mut c = n.first;
        while c != NONE {
            let m = b.nodes[c as usize].message;
            if m != NONE {
                let r = rank(mails, m);
                first = Some(first.map_or(r, |f| f.min(r)));
            }
            c = b.nodes[c as usize].next;
        }
        first?.5
    };
    let (base, reply) = base_subject(mails.get(m as usize)?.subject);
    (!base.is_empty()).then(|| (base.to_lowercase(), reply))
}

/// Where a message stands among others: by date, then by `Message-ID`,
/// then by its `Subject`, `References` and `In-Reply-To` as given, and
/// only then by place in the input, so the input's order doesn't choose
/// between them. A missing or malformed `Message-ID` ranks as "", ahead of
/// every ID at the same date. Only two messages the same in every one of
/// these can still tie, and the input order decides: threading can't tell
/// them apart, and that is accepted. A comparison reads the headers where
/// they are, and allocates nothing.
type Rank<'a> = (i64, &'a str, &'a str, &'a str, &'a str, u32);

fn rank<'a>(mails: &[Mail<'a>], m: u32) -> Rank<'a> {
    let mail = &mails[m as usize];
    (
        mail.date,
        header::message_id(mail.message_id).unwrap_or(""),
        mail.subject,
        mail.references,
        mail.in_reply_to,
        m,
    )
}

/// The first original a top's thread holds, by [`rank`]: its message, if
/// `reply` (its subject's mark) is false, and any message below it, at any
/// depth, with no mark, `key` for its base subject, and no parent named in
/// its own headers: another's references put it there, and it began this
/// conversation. Replies below a top hold none, and neither does a message
/// of another subject. Each top's tree is walked once.
fn first_original<'a>(
    b: &Builder,
    mails: &[Mail<'a>],
    t: u32,
    key: &str,
    reply: bool,
) -> Option<Rank<'a>> {
    let n = &b.nodes[t as usize];
    let mut first = (n.message != NONE && !reply).then(|| rank(mails, n.message));
    for x in b.below(t) {
        let m = b.nodes[x as usize].message;
        if let Some(mail) = mails.get(m as usize)
            && header::msg_ids(mail.references, 0).1 == 0
            && header::message_id(mail.in_reply_to).is_none()
            && let (base, false) = base_subject(mail.subject)
            && base.to_lowercase() == key
        {
            let r = rank(mails, m);
            first = Some(first.map_or(r, |f| f.min(r)));
        }
    }
    first
}

/// JWZ's step 5: tops with the same base subject are put together, as long
/// as no thread gets two originals of its subject (see [`first_original`]).
/// Unrelated mail shares subjects ("Invoice", "Weekly digest"), and only a
/// reply says two threads are one conversation, so where JWZ and RFC 5256
/// put two originals under a new empty container, here they stay apart.
fn group(b: &mut Builder, mails: &[Mail<'_>]) {
    let tops = b.tops();
    let empty = |b: &Builder, t: u32| b.nodes[t as usize].message == NONE;
    // Each top's base subject, and the first original it holds.
    let subjects: Vec<Option<(String, Option<Rank<'_>>)>> = tops
        .iter()
        .map(|&t| {
            let (key, reply) = top_subject(b, mails, t)?;
            let original = first_original(b, mails, t, &key, reply);
            Some((key, original))
        })
        .collect();
    // Per base subject, the top the others join, and the first original its
    // thread holds: the top with the first original of all, or with none
    // the first top. (JWZ also lets an empty container replace a full one
    // here; the merge below already puts a full one under an empty one,
    // whichever is in the table, so that rule changes nothing.)
    let mut table: BTreeMap<&str, (u32, Option<Rank<'_>>)> = BTreeMap::new();
    for (&t, s) in tops.iter().zip(&subjects) {
        let Some((key, original)) = s else { continue };
        match table.get(key.as_str()) {
            Some(&(_, held)) if original.is_none_or(|o| held.is_some_and(|h| h < o)) => {}
            _ => {
                table.insert(key, (t, *original));
            }
        }
    }
    // Full tops first: an empty top that takes in a full one takes its place
    // in the table, and a reply with no references seen after that would
    // go beside the original, not under it, in some input orders only.
    let (full, empties): (Vec<_>, Vec<_>) = tops
        .iter()
        .zip(&subjects)
        .partition(|&(&t, _)| !empty(b, t));
    for (&t, s) in full.into_iter().chain(empties) {
        let Some((key, original)) = s else { continue };
        let Some(&(that, held)) = table.get(key.as_str()) else {
            continue;
        };
        // A top merged into another already (as the one there before a
        // new empty container took both) is a top no longer.
        let n = &b.nodes[t as usize];
        if that == t || n.parent != NONE || (n.message == NONE && n.first == NONE) {
            continue;
        }
        // A second original keeps its thread to itself.
        if original.is_some() && held.is_some() {
            continue;
        }
        match (empty(b, t), empty(b, that)) {
            (true, true) => b.adopt(t, that, NONE),
            (false, true) => {
                b.link(that, t);
                table.insert(key, (that, held.or(*original)));
            }
            (true, false) => {
                b.link(t, that);
                table.insert(key, (t, held));
            }
            // The original in the table takes a reply.
            (false, false) if held.is_some() => b.link(that, t),
            // Two replies share a new empty container.
            (false, false) => {
                let d = b.add(NONE);
                b.link(d, that);
                b.link(d, t);
                table.insert(key, (d, *original));
            }
        }
    }
}

/// JWZ's step 6: siblings by date, then by place in the input; an empty
/// container sorts as its first child. The tops, sorted the same.
fn sort(b: &mut Builder, mails: &[Mail<'_>]) -> Vec<u32> {
    let mut tops = b.tops();
    let mut key = alloc::vec![(i64::MAX, u32::MAX); b.nodes.len()];
    let mut children = Vec::new();
    for x in b.post_order(&tops) {
        children.clear();
        let mut c = b.nodes[x as usize].first;
        while c != NONE {
            children.push(c);
            c = b.nodes[c as usize].next;
        }
        children.sort_unstable_by_key(|&c| key[c as usize]);
        let (mut prev, mut first) = (NONE, NONE);
        for &c in &children {
            let n = &mut b.nodes[c as usize];
            (n.prev, n.next) = (prev, NONE);
            match prev {
                NONE => first = c,
                p => b.nodes[p as usize].next = c,
            }
            prev = c;
        }
        let n = &mut b.nodes[x as usize];
        (n.first, n.last) = (first, prev);
        key[x as usize] = match n.message {
            NONE => children
                .first()
                .map_or((i64::MAX, u32::MAX), |&c| key[c as usize]),
            m => (mails[m as usize].date, m),
        };
    }
    tops.sort_unstable_by_key(|&t| key[t as usize]);
    tops
}
