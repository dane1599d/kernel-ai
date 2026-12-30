//! `kai-call 1` and `kai-reply 1`, calls to an app's actions on the wire (ADR 0003
//! section 5):
//!
//! ```text
//! kai-call 1
//! func app:notes/actions@1.0.0#add
//! args {text: "buy milk"}
//! ```
//!
//! ```text
//! kai-reply 1
//! result ok(1)
//! ```
//!
//! `args` is a WAVE record of the export's parameters, by name; `result` is the
//! WAVE value it returned (absent for a function with no result). A call the
//! host cannot make (malformed, or naming nothing the app declares) is answered
//! `refused <why>` on one line instead.
//!
//! After the result come the call's effects, `effect <ticket> <WAVE effect>`
//! (`txn`), and `undo <id>` when it changed the app's state, which a
//! `kai-undo 1` names to put the state back (`undo`). Effect lines
//! join the reply with the effect transaction. `ctl ` requests are unchanged.

use crate::actions::Actions;
use crate::{Fault, Instance};
use alloc::format;
use alloc::string::{String, ToString};
use appabi::{Val, wave};

pub const CALL_HEADER: &str = "kai-call 1";
pub const REPLY_HEADER: &str = "kai-reply 1";

/// A parsed call: the export and its arguments' WAVE text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    pub export: String,
    pub args: String,
}

/// Why a call was not answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallError {
    /// The request is malformed or names nothing the app declares: the caller's
    /// mistake, not the version's.
    Request(String),
    /// The version failed.
    Fault(Fault),
}

impl Call {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.len() > kabi::MAX_MESSAGE {
            return Err("the call is too long".into());
        }
        let mut lines = text.lines();
        if lines.next() != Some(CALL_HEADER) {
            return Err("not a kai-call 1 request".into());
        }
        let export = lines
            .next()
            .and_then(|l| l.strip_prefix("func "))
            .filter(|e| !e.is_empty() && !e.contains(' '))
            .ok_or("expected func <export>")?
            .to_string();
        let args = lines
            .next()
            .and_then(|l| l.strip_prefix("args "))
            .ok_or("expected args <WAVE record>")?
            .to_string();
        if lines.any(|l| !l.trim().is_empty()) {
            return Err("unexpected lines after args".into());
        }
        Ok(Self { export, args })
    }

    pub fn format(&self) -> String {
        format!("{CALL_HEADER}\nfunc {}\nargs {}\n", self.export, self.args)
    }
}

/// A reply: the result's WAVE text, if the export returns one.
pub fn format_reply(result: Option<&str>) -> String {
    match result {
        Some(result) => format!("{REPLY_HEADER}\nresult {result}\n"),
        None => format!("{REPLY_HEADER}\n"),
    }
}

/// The reply to a call the host refused: the caller's mistake, on one line.
pub fn format_refusal(why: &str) -> String {
    let why: String = why
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    format!(
        "{REPLY_HEADER}
refused {why}
"
    )
}

/// A whole reply: the result, the effects with their tickets, and the undo entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub result: Option<String>,
    pub effects: alloc::vec::Vec<(u32, String)>,
    pub undo: Option<u64>,
}

impl Reply {
    /// Reads a reply; a refusal is an error.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some(REPLY_HEADER) {
            return Err("not a kai-reply 1".into());
        }
        let mut reply = Self::default();
        for line in lines {
            let (key, rest) = line.split_once(' ').unwrap_or((line, ""));
            match key {
                "refused" => return Err(line.to_string()),
                "result" if reply.result.is_none() && reply.effects.is_empty() => {
                    reply.result = Some(rest.to_string());
                }
                "effect" => {
                    let (ticket, effect) = rest
                        .split_once(' ')
                        .and_then(|(t, e)| Some((t.parse().ok()?, e)))
                        .ok_or_else(|| format!("bad effect line {line:?}"))?;
                    reply.effects.push((ticket, effect.to_string()));
                }
                "undo" if reply.undo.is_none() => {
                    reply.undo = Some(
                        rest.parse()
                            .map_err(|_| format!("bad undo line {line:?}"))?,
                    );
                }
                _ => return Err(format!("unexpected line {line:?}")),
            }
        }
        Ok(reply)
    }
}

/// The result text of a reply; a refusal is an error.
pub fn parse_reply(text: &str) -> Result<Option<String>, String> {
    let mut lines = text.lines();
    if lines.next() != Some(REPLY_HEADER) {
        return Err("not a kai-reply 1".into());
    }
    match lines.next() {
        None => Ok(None),
        Some(line) if line.starts_with("refused ") => Err(line.to_string()),
        Some(line) => line
            .strip_prefix("result ")
            .map(|r| Some(r.to_string()))
            .ok_or_else(|| format!("unexpected line {line:?}")),
    }
}

/// Answers a `kai-call 1` request on `instance`, typing it from `actions`.
pub fn serve(
    instance: &mut dyn Instance,
    actions: &Actions,
    request: &str,
) -> Result<String, CallError> {
    let call = Call::parse(request).map_err(CallError::Request)?;
    let row = actions.by_export(&call.export).ok_or_else(|| {
        CallError::Request(format!("{} is not an action of this app", call.export))
    })?;
    let args = match wave::parse(&call.args, &row.args_record()) {
        Ok(Val::Record(fields)) => fields,
        Ok(_) => unreachable!("a record type parses to a record"),
        Err(why) => return Err(CallError::Request(format!("args: {why}"))),
    };
    check_bounds(row, &args).map_err(CallError::Request)?;
    let value = instance.call(&row.func, &args).map_err(CallError::Fault)?;
    let text = match (&value, &row.func.result) {
        (Some(v), Some(ty)) => Some(wave::print(v, ty).map_err(|why| {
            CallError::Fault(Fault::new(crate::Reason::Abi, format!("result: {why}")))
        })?),
        _ => None,
    };
    Ok(format_reply(text.as_deref()))
}

/// The `max=` and `min=` of each argument: text length in bytes, integer value.
/// Inside an option they bound the value, and on a list each element, as the
/// shell reads the row.
fn check_bounds(row: &crate::actions::ActionRow, args: &[Val]) -> Result<(), String> {
    for (arg, value) in row.args.iter().zip(args) {
        if out_of_bounds(value, arg.max, arg.min) {
            return Err(format!("{} is out of its bounds", arg.name));
        }
    }
    Ok(())
}

fn out_of_bounds(value: &Val, max: Option<i64>, min: Option<i64>) -> bool {
    let n: i128 = match value {
        Val::Option(Some(inner)) => return out_of_bounds(inner, max, min),
        Val::List(items) => return items.iter().any(|item| out_of_bounds(item, max, min)),
        Val::String(s) => s.len() as i128,
        Val::U8(v) => (*v).into(),
        Val::U16(v) => (*v).into(),
        Val::U32(v) => (*v).into(),
        Val::U64(v) => (*v).into(),
        Val::S8(v) => (*v).into(),
        Val::S16(v) => (*v).into(),
        Val::S32(v) => (*v).into(),
        Val::S64(v) => (*v).into(),
        _ => return false,
    };
    max.is_some_and(|max| n > max.into()) || min.is_some_and(|min| n < min.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions;
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    const ADD: &str = "kai-call 1\nfunc app:notes/actions@1.0.0#add\nargs {text: \"buy milk\"}\n";

    /// A notes stand-in: `add` returns `ok(<length of text>)`.
    struct Notes;

    impl Instance for Notes {
        fn schema(&mut self) -> Result<u32, Fault> {
            Ok(1)
        }
        fn init(&mut self) -> Result<u32, Fault> {
            Ok(0)
        }
        fn import(&mut self, _: &[u8], _: u32) -> Result<u32, Fault> {
            Ok(0)
        }
        fn export(&mut self, _: u32) -> Result<Option<Vec<u8>>, Fault> {
            Ok(None)
        }
        fn handle(&mut self, _: &[u8]) -> Result<Vec<u8>, Fault> {
            Ok(Vec::new())
        }
        fn health(&mut self) -> Result<u32, Fault> {
            Ok(0)
        }
        fn self_test(&mut self) -> Result<u32, Fault> {
            Ok(0)
        }
        fn quiet(&mut self, _: bool) {}
        fn call(&mut self, func: &appabi::Func, args: &[Val]) -> Result<Option<Val>, Fault> {
            match (func.export.as_str(), args) {
                ("app:notes/actions@1.0.0#add", [Val::String(text)]) => Ok(Some(Val::Result(Ok(
                    Some(Box::new(Val::U32(text.len() as u32))),
                )))),
                ("app:notes/actions@1.0.0#find", _) => Ok(Some(Val::List(Vec::new()))),
                _ => Err(Fault::new(crate::Reason::Trap, "unexpected")),
            }
        }
    }

    fn notes() -> Actions {
        actions::parse(actions::tests::NOTES).unwrap()
    }

    #[test]
    fn a_call_round_trips() {
        let call = Call::parse(ADD).unwrap();
        assert_eq!(call.export, "app:notes/actions@1.0.0#add");
        assert_eq!(call.format(), ADD);
        let reply = serve(&mut Notes, &notes(), ADD).unwrap();
        assert_eq!(reply, "kai-reply 1\nresult ok(8)\n");
        assert_eq!(parse_reply(&reply).unwrap().as_deref(), Some("ok(8)"));
        let find =
            "kai-call 1\nfunc app:notes/actions@1.0.0#find\nargs {word: \"milk\", order: newest}\n";
        assert_eq!(
            serve(&mut Notes, &notes(), find).unwrap(),
            "kai-reply 1\nresult []\n"
        );
    }

    #[test]
    fn bad_calls_are_the_callers() {
        let request = |e: Result<String, CallError>| matches!(e, Err(CallError::Request(_)));
        for bad in [
            "kai-call 2\nfunc x\nargs {}\n",
            "kai-call 1\nargs {}\n",
            "kai-call 1\nfunc app:notes/actions@1.0.0#delete\nargs {}\n",
            "kai-call 1\nfunc app:notes/actions@1.0.0#add\nargs {txt: \"a\"}\n",
            "kai-call 1\nfunc app:notes/actions@1.0.0#add\nargs {text: 3}\n",
            "kai-call 1\nfunc app:notes/actions@1.0.0#add\nargs {text: \"a\"}\nmore\n",
        ] {
            assert!(request(serve(&mut Notes, &notes(), bad)), "{bad}");
        }
        let long = "x".repeat(2001);
        let over = alloc::format!(
            "kai-call 1\nfunc app:notes/actions@1.0.0#add\nargs {{text: \"{long}\"}}\n"
        );
        assert!(request(serve(&mut Notes, &notes(), &over)));
    }

    #[test]
    fn a_whole_reply_reads_back() {
        let text = "kai-reply 1\nresult ok(3)\neffect 7 notify(\"saved\")\nundo 4\n";
        let reply = Reply::parse(text).unwrap();
        assert_eq!(reply.result.as_deref(), Some("ok(3)"));
        assert_eq!(reply.effects, [(7, String::from("notify(\"saved\")"))]);
        assert_eq!(reply.undo, Some(4));
        assert_eq!(Reply::parse("kai-reply 1\n").unwrap(), Reply::default());
        for bad in [
            "kai-reply 2\n",
            "kai-reply 1\nrefused no\n",
            "kai-reply 1\neffect x notify(\"a\")\n",
            "kai-reply 1\nundo 1\nundo 2\n",
            "kai-reply 1\nwhat\n",
        ] {
            assert!(Reply::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_refusal_is_one_line_and_reads_back_as_an_error() {
        let reply = format_refusal(
            "args: expected
a record",
        );
        assert_eq!(
            reply,
            "kai-reply 1
refused args: expected a record
"
        );
        assert_eq!(
            parse_reply(&reply),
            Err(String::from("refused args: expected a record"))
        );
    }

    /// H8-18: `max=` and `min=` hold inside an option and on each list element.
    #[test]
    fn bounds_hold_inside_an_option_and_on_each_list_element() {
        let call = |text: &str| {
            format!("kai-call 1\nfunc app:notes/actions@1.0.0#add\nargs {{text: {text}}}\n")
        };
        let with = |kind: &str, sig: &str| {
            let rows = actions::tests::NOTES
                .replace("sig func(text: string)", &format!("sig func(text: {sig})"))
                .replace("arg text text max=2000", &format!("arg text {kind} max=3"));
            actions::parse(&rows).unwrap()
        };
        let option = with("option:text", "option<string>");
        let list = with("list:text", "list<string>");
        let refused = |actions: &Actions, text: &str| {
            matches!(
                serve(&mut Notes, actions, &call(text)),
                Err(CallError::Request(_))
            )
        };
        assert!(refused(&option, "some(\"far too long\")"));
        assert!(refused(&list, "[\"ok\", \"far too long\"]"));
        // Within the bound the call reaches the app (which faults on its shape).
        assert!(!refused(&option, "some(\"ok\")"));
        assert!(!refused(&list, "[\"ok\", \"no\"]"));
        assert!(!refused(&option, "none"));
    }
}
