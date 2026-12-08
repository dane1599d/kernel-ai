//! A call's arguments, checked against its row and written as Rhai literals.

use super::Arguments;
use agentabi::consent::ITEM;
use agentabi::{Action, ArgType, Role};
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
    let given = |name: &str| call.arguments.get(name).filter(|v| !v.is_null());
    for (n, arg) in row.args.iter().enumerate() {
        // An optional argument left out, or given as null, is a shorter call.
        // A text one left out before a later one that is given is an empty
        // literal in its place in the one-line call (r269), so the later one
        // never lands in its slot; rows read by name (`values`) see it left
        // out, as before.
        let Some(value) = given(arg.name) else {
            let ArgType::Opt(inner) = &arg.ty else {
                return Err(format!("{} needs its {} argument", row.name, arg.name));
            };
            let later = row.args[n + 1..].iter().any(|l| given(l.name).is_some());
            if later
                && matches!(
                    **inner,
                    ArgType::Text { .. } | ArgType::Enum(_) | ArgType::Path | ArgType::Host
                )
            {
                args.rhai.push(String::from("\"\""));
            }
            continue;
        };
        // A send's text may run over lines: the card shows it whole above the
        // menu, and only its digest is in the call.
        let send_text =
            arg.role == Role::Payload && agentabi::SEND_ROWS.iter().any(|r| r.name == row.name);
        let made = match send_text {
            true => lines_literal(&arg.ty, value),
            false => literal(&arg.ty, value),
        };
        let (text, rhai) = made.ok_or_else(|| format!("{} is not a valid {}", value, arg.name))?;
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
        // type. Consent reads the items joined by `consent::ITEM`, a control
        // character `quote` refuses in any item, and checks each on its own;
        // the call takes a Rhai array of their literals.
        (ArgType::List(inner, max), Value::Array(items)) if items.len() <= usize::from(*max) => {
            let (texts, rhai): (Vec<String>, Vec<String>) = items
                .iter()
                .map(|item| literal(inner, item))
                .collect::<Option<Vec<_>>>()?
                .into_iter()
                .unzip();
            let text = texts.join(ITEM.encode_utf8(&mut [0; 4]));
            Some((text, format!("[{}]", rhai.join(", "))))
        }
        _ => None,
    }
}

/// A text argument that may run over lines (a send's): every control
/// character but the line break is refused, and the literal escapes it.
fn lines_literal(ty: &ArgType, value: &Value) -> Option<(String, String)> {
    let (ArgType::Text { max }, Value::String(s)) = (ty, value) else {
        return None;
    };
    if s.chars().count() > usize::from(*max) || s.chars().any(|c| c.is_control() && c != '\n') {
        return None;
    }
    let escaped = s
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    Some((s.clone(), format!("\"{escaped}\"")))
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
        "search" => String::from("a search of your files"),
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
        assert_eq!(args.values[2], ("answers", alloc::format!("yes{ITEM}no")));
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

    /// S4: a search's answer is named as what it is, never as an app's.
    #[test]
    fn a_search_is_named_as_a_search_of_the_files() {
        assert_eq!(read_from("search"), "a search of your files");
        assert_eq!(read_from("fs"), "a file");
    }
}
