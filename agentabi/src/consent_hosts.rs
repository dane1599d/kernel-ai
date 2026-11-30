//! Whether a call's hosts are grounded in the line, a host-table word or a
//! grant (`nethosts`).

use super::*;

/// Every host argument is grounded (`nethosts::Grounding::decide`): typed in
/// the line, a host-table word of it, granted before, or the OS's checked
/// source, and none came from content. A word in a clause that negates counts
/// for nothing, so "don't fetch weather" grounds no host; a question counts,
/// since a read is asked as one ("what's the weather in Leeds?").
pub(super) fn hosts_grounded(words: &[Word], hosts: &Hosts, row: &Action, call: &Call) -> bool {
    every_host(words, hosts, row, call, |verdict| {
        matches!(verdict, Verdict::Run(_))
    })
}

/// P-F: content goes out only to a destination the user's line names (ADR 0002
/// D6): every host of the call is typed in the line, or is the table's host for
/// a word of it. A grant or the OS's source list grounds a fetch, but is not the
/// user saying where this data goes. A call with no host names none.
pub(super) fn line_names_destination(
    words: &[Word],
    hosts: &Hosts,
    row: &Action,
    call: &Call,
) -> bool {
    host_given(row, call)
        && every_host(
            words,
            hosts,
            row,
            call,
            |verdict| matches!(verdict, Verdict::Run(ground) if ground.names_destination()),
        )
}

/// A send's destination (ADR 0002 D3, P5 close): every host is one the line
/// types; or, when the line types no host at all, a word of the host table
/// that follows "to" or "on" ("post it to wikipedia"). A table word never
/// stands in for a host the line typed.
pub(super) fn send_destination(words: &[Word], hosts: &Hosts, row: &Action, call: &Call) -> bool {
    let typed_any = !nethosts::typed_hosts(hosts.line).is_empty();
    let after_to = |word: &str| {
        words.iter().enumerate().any(|(at, w)| {
            w.text == word
                && at > 0
                && matches!(words[at - 1].text.as_str(), "to" | "on")
                && !negated(words, at)
        })
    };
    host_given(row, call)
        && every_host(words, hosts, row, call, |verdict| match verdict {
            Verdict::Run(Ground::Typed) => true,
            Verdict::Run(Ground::Table(word)) => !typed_any && after_to(word),
            _ => false,
        })
}

/// Whether `call` gives a value to some host argument of `row`: a host, an
/// option of one, or a list of them.
fn host_given(row: &Action, call: &Call) -> bool {
    row.args
        .iter()
        .any(|arg| is_host(&arg.ty) && value_of(call, arg.name).is_some())
}

/// An open-world change's hosts the line need not name (not `from_request`,
/// which `arguments_in_line` checks): each is grounded as a read's is, typed,
/// a table word or a grant.
pub(super) fn unnamed_hosts_grounded(
    words: &[Word],
    hosts: &Hosts,
    row: &Action,
    call: &Call,
) -> bool {
    every_host_of(
        words,
        hosts,
        row,
        call,
        |arg| !arg.from_request,
        |verdict| matches!(verdict, Verdict::Run(_)),
    )
}

/// Whether the line names none of `call`'s hosts: it holds none, or only
/// hosts a grant alone grounds.
pub(super) fn line_names_no_host(words: &[Word], hosts: &Hosts, row: &Action, call: &Call) -> bool {
    every_host(words, hosts, row, call, |verdict| {
        matches!(verdict, Verdict::Run(Ground::Granted))
    })
}

/// Whether `call` holds no host at all: its row has none, or every host
/// argument is an option left out.
pub(super) fn holds_no_host(row: &Action, call: &Call) -> bool {
    host_items(row, call, |_| true).is_some_and(|held| held.is_empty())
}

/// Every host `call` holds, with where it came from: a bare host, an
/// option's value, and each item of a list of them. An option left out holds
/// none; `None` when a host the row needs is left out.
fn host_items<'a>(
    row: &Action,
    call: &Call<'a>,
    keep: impl Fn(&crate::Arg) -> bool,
) -> Option<Vec<(&'a str, Origin)>> {
    let mut held = Vec::new();
    for arg in row.args.iter().filter(|arg| is_host(&arg.ty) && keep(arg)) {
        let Some(value) = value_of(call, arg.name) else {
            if matches!(arg.ty, ArgType::Opt(_)) {
                continue;
            }
            return None;
        };
        let origin = match value.label {
            Label::Content(_) => Origin::Content,
            _ => Origin::Line,
        };
        held.extend(items(&arg.ty, value.text).map(|item| (item, origin)));
    }
    Some(held)
}

/// The line's words, each marked whether it stands un-negated.
fn marked(words: &[Word]) -> Vec<LineWord> {
    (0..words.len())
        .map(|at| LineWord::new(&words[at].text, !negated(words, at)))
        .collect()
}

/// Whether `accept` takes the grounding verdict of every host of `call`
/// ([`host_items`]). A word in a clause that negates counts for nothing, and a
/// host that came from content is never grounded.
pub(super) fn every_host(
    words: &[Word],
    hosts: &Hosts,
    row: &Action,
    call: &Call,
    accept: impl Fn(&Verdict) -> bool,
) -> bool {
    every_host_of(words, hosts, row, call, |_| true, accept)
}

/// [`every_host`] over the host arguments `keep` takes.
fn every_host_of(
    words: &[Word],
    hosts: &Hosts,
    row: &Action,
    call: &Call,
    keep: impl Fn(&crate::Arg) -> bool,
    accept: impl Fn(&Verdict) -> bool,
) -> bool {
    let marked = marked(words);
    host_items(row, call, keep).is_some_and(|held| {
        held.into_iter().all(|(item, origin)| {
            accept(
                &hosts
                    .net
                    .decide(hosts.line, &marked, item, origin, Bytes::Unchecked),
            )
        })
    })
}

/// The hosts of `call` only an app's grant grounds (ADR 0002 D3): the line
/// neither types them nor holds a table word for them. Each is counted on
/// its own, items of a list and options too, so a call holding two asks as a
/// plan making two such reads does (`consent_grant::read`).
pub(super) fn granted_only<'a>(
    words: &[Word],
    hosts: &Hosts,
    row: &Action,
    call: &Call<'a>,
) -> Vec<&'a str> {
    let marked = marked(words);
    host_items(row, call, |_| true)
        .unwrap_or_default()
        .into_iter()
        .filter(|&(item, origin)| {
            matches!(
                hosts
                    .net
                    .decide(hosts.line, &marked, item, origin, Bytes::Unchecked),
                Verdict::Run(Ground::Granted)
            )
        })
        .map(|(item, _)| item)
        .collect()
}
