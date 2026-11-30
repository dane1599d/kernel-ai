//! A call's arguments, checked against its row and written as Rhai literals.

use super::Arguments;
use agentabi::{Action, ArgType};
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use llmproto::act::Call;
use serde_json::Value;

/// A string argument, or "" when the model left it out.
pub(super) fn text_arg(call: &Call, name: &str) -> String {
    call.arguments
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// A call's arguments in the row's order, checked against its types: as text for
/// consent and as Rhai literals for the one-line script.
pub(crate) fn arguments(row: &'static Action, call: &Call) -> Result<Arguments, String> {
    if let Some(extra) = call
        .arguments
        .keys()
        .find(|key| !row.args.iter().any(|arg| arg.name == key.as_str()))
    {
        return Err(format!("{} has no argument {extra:?}", row.name));
    }
    let mut args = Arguments {
        values: Vec::new(),
        rhai: Vec::new(),
    };
    for arg in row.args {
        // An optional argument left out, or given as null, is a shorter call.
        let given = call.arguments.get(arg.name).filter(|v| !v.is_null());
        let Some(value) = given else {
            if matches!(arg.ty, ArgType::Opt(_)) {
                continue;
            }
            return Err(format!("{} needs its {} argument", row.name, arg.name));
        };
        // A list the user's line must name is refused: consent reads it as one
        // joined text, in which an item with no words ("*", "/", "..", "") is
        // not there at all. Checking each item is a later consent change.
        let (text, rhai) = (!(arg.from_request && holds_list(&arg.ty)))
            .then(|| literal(&arg.ty, value))
            .flatten()
            .ok_or_else(|| format!("{} is not a valid {}", value, arg.name))?;
        args.values.push((arg.name, text));
        args.rhai.push(rhai);
    }
    Ok(args)
}

/// `value` as text and as a Rhai literal, if it has the type `ty` allows.
pub(super) fn literal(ty: &ArgType, value: &Value) -> Option<(String, String)> {
    match (ty, value) {
        (ArgType::Opt(inner), value) => literal(inner, value),
        (ArgType::Int { min, max }, Value::Number(n)) => {
            let n = n.as_i64().filter(|n| (*min..=*max).contains(n))?;
            Some((n.to_string(), n.to_string()))
        }
        (ArgType::Enum(words), Value::String(s)) if words.contains(&s.as_str()) => {
            Some((s.clone(), quote(s)?))
        }
        (ArgType::Text { max }, Value::String(s)) if s.chars().count() <= usize::from(*max) => {
            Some((s.clone(), quote(s)?))
        }
        (ArgType::Path | ArgType::Host, Value::String(s)) => Some((s.clone(), quote(s)?)),
        // A list, as the decoder writes one: each item checked as its own
        // type. Consent reads the items joined by ","; the call takes a Rhai
        // array of their literals.
        // A list of hosts is refused: the consent filters that ground a
        // destination match only a bare host, so its items would go unchecked.
        (ArgType::List(inner, max), Value::Array(items))
            if items.len() <= usize::from(*max) && !is_host(inner) =>
        {
            let (texts, rhai): (Vec<String>, Vec<String>) = items
                .iter()
                .map(|item| literal(inner, item))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .unzip();
            Some((texts.join(","), format!("[{}]", rhai.join(", "))))
        }
        _ => None,
    }
}

/// Whether `ty` is a list, or an option of one.
fn holds_list(ty: &ArgType) -> bool {
    match ty {
        ArgType::List(..) => true,
        ArgType::Opt(inner) => holds_list(inner),
        _ => false,
    }
}

/// Whether `ty` is a host, or an option of one.
fn is_host(ty: &ArgType) -> bool {
    match ty {
        ArgType::Host => true,
        ArgType::Opt(inner) => is_host(inner),
        _ => false,
    }
}

/// A Rhai string literal for plain one-line text, quoted as the canonical call
/// text the ONCE digest names (`termcore::once::quote`).
pub(super) fn quote(s: &str) -> Option<String> {
    termcore::once::quote(s)
}

/// Where content a call was steered by came from, in words: a window's view,
/// a file, or an app's answer, named as people know the app.
pub(crate) fn read_from(source: &str) -> String {
    match source {
        "ui" => String::from("what a window shows"),
        "fs" => String::from("a file"),
        "web" => String::from("a web page"),
        "dns" => String::from("a name lookup"),
        agentabi::consent::consent_grant::SYSTEM => String::from("the system's own state"),
        app => format!("what {} answered", crate::apps::title(app)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(json: &str) -> Call {
        llmproto::act::parse(json).unwrap()
    }

    fn query() -> &'static Action {
        agentabi::find(&agentabi::ROWS, "query").unwrap()
    }

    #[test]
    fn a_list_is_its_items_each_checked_as_their_type() {
        let asked = call(
            r#"{"name":"query","arguments":{"data":"I love it","question":"is it positive?","answers":["yes","no"]}}"#,
        );
        let args = arguments(query(), &asked).unwrap();
        assert_eq!(
            args.rhai,
            ["\"I love it\"", "\"is it positive?\"", "[\"yes\", \"no\"]"]
        );
        assert_eq!(args.values[2], ("answers", String::from("yes,no")));
    }

    #[test]
    fn a_list_too_long_or_with_an_item_its_type_refuses_is_not_valid() {
        let with = |answers: Value| {
            let asked = serde_json::json!({"name": "query", "arguments": {
                "data": "d", "question": "q", "answers": answers}});
            arguments(query(), &call(&asked.to_string())).map(|args| args.rhai[2].clone())
        };
        assert_eq!(with(serde_json::json!([])), Ok(String::from("[]")));
        let nine: Vec<String> = (0..9).map(|n| format!("w{n}")).collect();
        for bad in [
            serde_json::json!(nine),
            serde_json::json!([1, 2]),
            serde_json::json!(["x".repeat(33)]),
            serde_json::json!(["a\u{7}"]),
            serde_json::json!("yes"),
        ] {
            assert!(with(bad.clone()).is_err(), "{bad}");
        }
    }
}
