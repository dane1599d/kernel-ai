//! Shared helper: a whole stream, cut into pieces, read into owned events.
#![allow(dead_code)]

use kaisse::{Error, Parser};

pub type Ev = (String, String, String);

/// Feeds `stream` in pieces of `chunk` bytes; the events, or the error with
/// the events before it.
pub fn run(p: &mut Parser, stream: &[u8], chunk: usize) -> (Vec<Ev>, Option<Error>) {
    let mut evs = vec![];
    for piece in stream.chunks(chunk) {
        let mut rest = piece;
        while !rest.is_empty() {
            match p.feed(rest) {
                Ok((n, e)) => {
                    assert!(n > 0, "no progress");
                    rest = &rest[n..];
                    if let Some(e) = e {
                        evs.push((e.event.into(), e.data.into(), e.last_event_id.into()));
                    }
                }
                Err(e) => return (evs, Some(e)),
            }
        }
    }
    (evs, None)
}

pub fn ev(t: &str, d: &str, id: &str) -> Ev {
    (t.into(), d.into(), id.into())
}

pub fn parse(stream: &[u8]) -> Vec<Ev> {
    let mut p = Parser::new(Default::default());
    let (e, err) = run(&mut p, stream, stream.len().max(1));
    assert_eq!(err, None);
    e
}
