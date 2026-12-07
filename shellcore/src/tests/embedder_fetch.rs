//! `search`'s embedder, downloaded by name (`models download <id>`): `updated`
//! keeps it out of the role's models, so the shell logs its download with the
//! undo `updated`'s answer carries, and a bare `undo` takes it back and does
//! not reach the change before.

use super::*;
use comp_models::hex;

/// The SHA-256 the fake `updated` gives the embedder in its answer.
pub(super) const EMBEDDER: [u8; 32] = [0xef; 32];

const REMOVED: &str = "Undone: the fetched model removed for good (no undo brings it back); its space frees in a moment";

/// `models download fixture-embedder`, asked and allowed once.
fn downloaded(host: &FakeHost, shell: &mut Shell, id: u64) -> Reply {
    let asked = shell.eval("models download fixture-embedder");
    assert!(asked.text.contains("Download 4.0 MiB"), "{asked:?}");
    let once = host.mint(id, "model_fetch(\"net\", \"fixture-embedder\")");
    shell.eval(&format!("answer {id} allow once={once}"))
}

#[test]
fn an_embedder_download_is_logged_with_its_undo_and_says_where_to_look() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    let reply = downloaded(&host, &mut shell, 1);
    assert!(reply.ok, "{reply:?}");
    assert!(
        reply
            .text
            .contains("search's status says when it can use it")
            && !reply.text.contains("model_list"),
        "{reply:?}"
    );
    let log = shell.eval("log actlog").text;
    assert!(
        log.contains(&format!(
            "res=model-store before=- after=fixture-embedder inv=fetched:{}",
            hex(&EMBEDDER)
        )),
        "{log}"
    );
}

#[test]
fn undo_of_an_embedder_download_asks_updated_to_remove_it_and_touches_nothing_else() {
    let host = FakeHost::new();
    let mut shell = shell(&host);
    host.calls.borrow_mut().push_back(Ok(llmproto::act::parse(
        r#"{"name":"model_use","arguments":{"name":"qwen3-0.6b"}}"#,
    )
    .unwrap()));
    shell.eval("please switch the model to qwen3-0.6b");
    let before = host.models.borrow().store.clone();
    assert!(downloaded(&host, &mut shell, 2).ok);
    // A bare `undo` is the download's, not the switch before it.
    let asked = shell.eval("undo");
    assert!(
        asked
            .text
            .contains("Remove model fixture-embedder for good?"),
        "{asked:?}"
    );
    let done = shell.eval("y");
    assert!(done.ok && done.text.contains(REMOVED), "{done:?}");
    assert_eq!(
        host.model_requests.borrow().last(),
        Some(&format!("models remove {}", hex(&EMBEDDER)))
    );
    assert_eq!(host.models.borrow().store, before);
    // A second bare `undo` redoes nothing and leaves the switch before it.
    let again = shell.eval("undo");
    assert!(
        !again.ok
            && again
                .text
                .contains("Can't redo removing model fixture-embedder"),
        "{again:?}"
    );
    assert_eq!(host.models.borrow().store, before);
}
