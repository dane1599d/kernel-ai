use super::*;
use alloc::string::String;
use alloc::vec;

/// A completion whose text is `content`, cut off when `finish` is `length`.
fn body(content: &str, finish: &str) -> Completion {
    Completion {
        text: String::from(content),
        cut_off: finish == "length",
    }
}

/// A server's response body read as the llm service reads it.
fn from_server(body: &[u8]) -> Result<Answer, AnswerError> {
    let response = crate::http::Response {
        status: 200,
        body: body.to_vec(),
    };
    crate::openai::completion(&response)
        .map_err(server_error)
        .and_then(|completion| answer(&completion))
}

fn envelope(script: &str, summary: &str) -> String {
    serde_json::json!({ "script": script, "summary": summary }).to_string()
}

#[test]
fn the_prompt_lists_every_function_and_never_changes() {
    let prompt = system_prompt();
    for function in API {
        let signature = function.signature().to_string();
        assert!(prompt.contains(&signature), "{}", function.name);
    }
    assert_eq!(prompt, system_prompt());
    assert!(prompt.len() < 4000, "prompt is {} bytes", prompt.len());
}

#[test]
fn every_example_passes_the_text_checks() {
    for (_, script, summary) in crate::examples::SCRIPT {
        assert_eq!(check_text(script).unwrap(), *script);
        let checked = match script.is_empty() {
            true => check_reply(summary),
            false => check_summary(summary),
        };
        assert_eq!(checked.unwrap(), *summary);
    }
    // A chat example answers with no script, its reply in the summary.
    assert!(
        crate::examples::SCRIPT
            .iter()
            .any(|(_, script, _)| script.is_empty())
    );
}

#[test]
fn the_request_asks_for_the_envelope_with_thinking_off() {
    let request: serde_json::Value =
        serde_json::from_slice(&chat_request("qwen3-8b", "how many CPUs?", None)).unwrap();
    assert_eq!(request["model"], "qwen3-8b");
    assert_eq!(request["max_tokens"], SCRIPT_MAX_TOKENS);
    assert_eq!(request["seed"], SEED);
    assert_eq!(request["chat_template_kwargs"]["enable_thinking"], false);
    assert_eq!(request["response_format"], response_format());
    assert_eq!(request["messages"][0]["content"], system_prompt());
    assert_eq!(request["messages"][1]["role"], "user");
    assert!(
        request["messages"][1]["content"]
            .as_str()
            .unwrap()
            .contains("how many CPUs?")
    );
    assert_eq!(request["messages"].as_array().unwrap().len(), 2);
}

#[test]
fn a_repair_request_carries_the_refused_script_and_the_error() {
    let repair = Repair {
        script: "print(memory_free());",
        error: "Function not found: memory_free ()",
    };
    let request: serde_json::Value =
        serde_json::from_slice(&chat_request("m", "free memory?", Some(repair))).unwrap();
    let messages = request["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 4);
    assert_eq!(messages[2]["role"], "assistant");
    assert!(
        messages[2]["content"]
            .as_str()
            .unwrap()
            .contains("memory_free()")
    );
    assert!(
        messages[3]["content"]
            .as_str()
            .unwrap()
            .contains("Function not found: memory_free")
    );
}

#[test]
fn answers_are_read_from_plain_fenced_and_thinking_replies() {
    let wanted = Answer {
        summary: String::from("Prints the CPUs."),
        script: String::from("print(cpus());"),
    };
    let plain = envelope("print(cpus());", "Prints the CPUs.");
    assert_eq!(answer(&body(&plain, "stop")), Ok(wanted.clone()));
    let fenced = format!("```json\n{plain}\n```");
    assert_eq!(answer(&body(&fenced, "stop")), Ok(wanted.clone()));
    let thinking = format!("<think>\nhmm\n</think>\n{plain}");
    assert_eq!(answer(&body(&thinking, "stop")), Ok(wanted));
}

#[test]
fn cut_off_and_non_envelope_answers_are_refused() {
    let plain = envelope("print(1);", "x");
    assert_eq!(answer(&body(&plain, "length")), Err(AnswerError::CutOff));
    assert_eq!(
        answer(&body("print(1);", "stop")),
        Err(AnswerError::NoEnvelope)
    );
    assert_eq!(
        from_server(b"{\"error\":{\"message\":\"no model\"}}"),
        Err(AnswerError::Server(String::from("no model")))
    );
    let plain = envelope("print(cpus());", "Prints the CPUs.");
    let reply = serde_json::json!({
        "choices": [{ "message": { "content": plain }, "finish_reason": "stop" }]
    });
    assert_eq!(
        from_server(reply.to_string().as_bytes()).map(|answer| answer.script),
        Ok(String::from("print(cpus());"))
    );
    assert!(matches!(
        answer(&body("", "stop")),
        Err(AnswerError::Server(_))
    ));
    let refused = server_error(crate::openai::CompletionError::Status(
        500,
        String::from("overloaded\nretry"),
    ));
    assert_eq!(
        refused,
        AnswerError::Server(String::from("HTTP 500: overloaded"))
    );
    assert!(!refused.repairable());
    assert_eq!(
        answer(&body(&envelope("  \n", "I cannot do that."), "stop")),
        Err(AnswerError::NoScript(String::from("I cannot do that.")))
    );
}

#[test]
fn scripts_that_could_display_differently_are_refused() {
    let esc = char::from(27u8);
    let cr = char::from(13u8);
    let rtl = char::from_u32(0x202E).unwrap();
    for bad in [
        format!("print(\"a{esc}[2J\");"),
        format!("print(1);{cr}print(2);"),
        format!("print(\"{rtl}\");"),
        String::from("print(\"caf\u{e9}\");"),
    ] {
        let answer = answer(&body(&envelope(&bad, "x"), "stop"));
        assert!(matches!(answer, Err(AnswerError::Rejected(_))), "{bad:?}");
        assert!(answer.unwrap_err().repairable());
    }
    // CRLF line endings and tabs are normalised, not refused.
    let tabbed = format!("if true {{{cr}\n\tprint(1);{cr}\n}}");
    assert_eq!(check_text(&tabbed).unwrap(), "if true {\n    print(1);\n}");
}

#[test]
fn oversized_scripts_and_summaries_are_refused_not_cut() {
    let long_line = format!("print(\"{}\");", "x".repeat(SCRIPT_MAX_LINE_CHARS));
    let many_lines = "print(1);\n".repeat(SCRIPT_MAX_LINES + 1);
    let huge = format!("let a = \"{}\";\n", "y".repeat(100)).repeat(35);
    for bad in [long_line, many_lines, huge] {
        assert!(matches!(check_text(&bad), Err(AnswerError::Rejected(_))));
    }
    let two_lines = envelope("print(1);", "Prints 1.\nrun it? yes/no");
    assert!(matches!(
        answer(&body(&two_lines, "stop")),
        Err(AnswerError::Rejected(_))
    ));
    let long_summary = envelope("print(1);", &"s".repeat(SUMMARY_MAX_CHARS + 1));
    assert!(matches!(
        answer(&body(&long_summary, "stop")),
        Err(AnswerError::Rejected(_))
    ));
}

#[test]
fn a_reply_in_words_may_be_longer_than_a_scripts_summary() {
    let reply = "r".repeat(REPLY_MAX_CHARS);
    assert_eq!(
        answer(&body(&envelope("", &reply), "stop")),
        Err(AnswerError::NoScript(reply))
    );
    let too_long = envelope("", &"r".repeat(REPLY_MAX_CHARS + 1));
    assert!(matches!(
        answer(&body(&too_long, "stop")),
        Err(AnswerError::Rejected(_))
    ));
    // With a script, the summary keeps the shorter limit `show` lays out for.
    let wordy = envelope("print(1);", &"s".repeat(SUMMARY_MAX_CHARS + 1));
    assert!(matches!(
        answer(&body(&wordy, "stop")),
        Err(AnswerError::Rejected(_))
    ));
}

#[test]
fn script_requests_frame_exactly_whatever_they_contain() {
    let tricky = ScriptRequest {
        request: String::from("show memory"),
        repair: Some((
            String::from("print(1);\nscript 1 2 3 4\n"),
            String::from("Syntax error"),
        )),
        timeout_ms: 60_000,
        lang: Lang::Rhai,
    };
    assert_eq!(
        ScriptRequest::decode(&tricky.encode()),
        Some(tricky.clone())
    );
    let plain = ScriptRequest {
        request: String::from("how many CPUs?"),
        repair: None,
        timeout_ms: 1,
        lang: Lang::C,
    };
    assert_eq!(ScriptRequest::decode(&plain.encode()), Some(plain.clone()));
    // Rhai's framing is unchanged; a C program request says so in its word.
    assert_eq!(
        tricky.encode(),
        "script 60000 11 25 12\nshow memoryprint(1);\nscript 1 2 3 4\nSyntax error"
    );
    assert_eq!(plain.encode(), "program 1 14 0 0\nhow many CPUs?");
    // An answer refused with no script keeps its reason for the repair.
    let unscripted = ScriptRequest {
        repair: Some((String::new(), String::from("no JSON envelope"))),
        ..plain.clone()
    };
    assert_eq!(
        ScriptRequest::decode(&unscripted.encode()),
        Some(unscripted.clone())
    );
    // An app request ("Kai builds apps") says so in its word too.
    let app = ScriptRequest {
        lang: Lang::App,
        ..plain.clone()
    };
    assert_eq!(app.encode(), "app 1 14 0 0\nhow many CPUs?");
    assert_eq!(ScriptRequest::decode(&app.encode()), Some(app));
    assert_eq!(ScriptRequest::decode("apps 1 14 0 0\nhow many CPUs?"), None);
    let mut damaged = plain.encode();
    damaged.push('x');
    assert_eq!(ScriptRequest::decode(&damaged), None);
    assert_eq!(ScriptRequest::decode("script 1 2\nab"), None);
}

#[test]
fn answers_frame_exactly_whatever_they_contain() {
    let answer = Answer {
        summary: String::from("Prints 2 numbers"),
        script: String::from("print(1);\n2 3\nprint(2);"),
    };
    assert_eq!(decode_answer(&encode_answer(&answer)), Some(answer));
    assert_eq!(decode_answer("5 3\nab"), None);
    let _ = vec![0u8; 1];
}

/// What the llm service says when no backend writes scripts.
const NO_BACKEND: &str = "plain-English requests need an LLM server";

#[test]
fn errors_cross_between_services_with_their_kind() {
    for error in [
        AnswerError::Server(String::from("HTTP 500: boom")),
        AnswerError::CutOff,
        AnswerError::NoEnvelope,
        AnswerError::Rejected(String::from("line 3 is longer than 120 characters")),
        AnswerError::NoScript(String::from("Cannot reboot from a script.")),
        AnswerError::Unavailable(String::from(NO_BACKEND)),
        AnswerError::Local(String::from(
            "the request is too long for the model's context",
        )),
    ] {
        assert_eq!(decode_error(&encode_error(&error)), error);
    }
    // No backend is shown as the plain words it carries, and is never repaired.
    let none = AnswerError::Unavailable(String::from(NO_BACKEND));
    assert_eq!(none.describe(), NO_BACKEND);
    assert!(!none.repairable());
    // Nor is a failure of the local model, which says where it happened.
    let local = AnswerError::Local(String::from("it ran out of time"));
    assert_eq!(local.describe(), "local model: it ran out of time");
    assert!(!local.repairable());
    // Text from an older or broken service is a server error, never repairable.
    let unknown = decode_error("no LLM server configured (boot with llm=IP:PORT)");
    assert!(!unknown.repairable());
    assert_eq!(
        unknown.describe(),
        "LLM server: no LLM server configured (boot with llm=IP:PORT)"
    );
}

#[test]
fn an_app_round_gets_minutes_and_scripts_keep_their_limit() {
    assert_eq!(Lang::Rhai.service_timeout_ms(), SERVICE_TIMEOUT_MS);
    assert_eq!(Lang::C.service_timeout_ms(), SERVICE_TIMEOUT_MS);
    // A full c-app-1 answer takes minutes; it runs as a job between requests.
    assert_eq!(Lang::App.service_timeout_ms(), APP_SERVICE_TIMEOUT_MS);
}

/// Audit (lane M, item 7): a model's answer in words travels whole on llm's
/// error line; other errors are still cut to llm's error length, on one line.
#[test]
fn an_answer_in_words_is_never_cut_on_the_error_line() {
    let summary = "word ".repeat(REPLY_MAX_CHARS / 5);
    let summary = summary.trim_end();
    let text = encode_error(&AnswerError::NoScript(summary.into()));
    let line = error_line(&text, 160);
    assert_eq!(decode_error(&line), AnswerError::NoScript(summary.into()));
    let long = alloc::format!("server {}", "x".repeat(400));
    assert_eq!(error_line(&long, 160).chars().count(), 160);
    assert_eq!(error_line("server one\ntwo", 160), "server one");
}

/// A C program or an app at its answer's limit that calls `strlen` with no
/// `#include <string.h>`, in lines within the limits.
fn at_limit_calling_strlen(limits: TextLimits) -> String {
    const CALL: &str = "int f(char *s) { return strlen(s); }";
    let mut source = String::new();
    while source.len() + CALL.len() < limits.bytes {
        let left = limits.bytes - CALL.len() - source.len();
        let chars = (left - 1).min(limits.line_chars);
        source.push_str("//");
        source.push_str(&"x".repeat(chars.saturating_sub(2)));
        source.push('\n');
    }
    source.push_str(CALL);
    source
}

/// precheck puts the include in front, and that source is what the shell
/// keeps and sends back for a repair or a change: its request must frame.
#[test]
fn a_repair_of_a_source_precheck_lengthened_still_frames() {
    for (lang, limits) in [(Lang::App, APP_LIMITS), (Lang::C, SCRIPT_LIMITS)] {
        let answer = at_limit_calling_strlen(limits);
        assert_eq!(answer.len(), limits.bytes);
        assert!(check_text_within(&answer, limits).is_ok());
        let prepared = match lang {
            Lang::App => crate::precheck::prepare_app(&answer),
            _ => crate::precheck::prepare(&answer, &["cpus"]),
        };
        assert!(prepared.source.len() > limits.bytes);
        let repair = ScriptRequest {
            request: String::from("notes\nadd a counter"),
            repair: Some((prepared.source, String::from("cc build refused it:\nx"))),
            timeout_ms: 1,
            lang,
        };
        assert_eq!(
            ScriptRequest::decode(&repair.encode()),
            Some(repair.clone())
        );
        // A byte past anything precheck makes is still refused.
        let over = ScriptRequest {
            repair: Some(("x".repeat(limits.bytes + 21), String::new())),
            ..repair
        };
        assert_eq!(ScriptRequest::decode(&over.encode()), None);
    }
    // Rhai, which precheck never touches, keeps its exact limit.
    let rhai = ScriptRequest {
        request: String::from("show memory"),
        repair: Some(("x".repeat(SCRIPT_MAX_BYTES + 1), String::new())),
        timeout_ms: 1,
        lang: Lang::Rhai,
    };
    assert_eq!(ScriptRequest::decode(&rhai.encode()), None);
}
