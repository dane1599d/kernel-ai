//! Response heads `Fetch::run` reads whatever the status (bug hunt 9): a
//! 416's `Content-Range: bytes */<length>` comes back as the 416, and a
//! status outside 100 to 599 is refused at the head.

use kainet::http::{Connect, Fetch, Fetched, HttpError, Limits, Method, Range, Stream, Url};

/// One connection that answers with `reply`, whole, then ends.
struct Once {
    reply: Vec<u8>,
    at: usize,
}

impl Stream for Once {
    fn send(&mut self, _: &[u8]) -> Result<(), HttpError> {
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8]) -> Result<usize, HttpError> {
        let n = buf.len().min(self.reply.len() - self.at);
        buf[..n].copy_from_slice(&self.reply[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

struct Server(Vec<u8>);

impl Connect for Server {
    type Stream = Once;

    fn connect(&mut self, _: &Url) -> Result<Once, HttpError> {
        Ok(Once {
            reply: self.0.clone(),
            at: 0,
        })
    }
}

fn anyone(_: &str, _: u16) -> bool {
    true
}

fn zero() -> u64 {
    0
}

fn get(reply: &[u8], range: Option<Range>) -> (Result<Fetched, HttpError>, Vec<u8>) {
    let fetch = Fetch {
        limits: Limits::new(1 << 20, u64::MAX),
        allow: &anyone,
        clock: &zero,
    };
    let mut body = Vec::new();
    let url = Url::parse("https://a.test/f").unwrap();
    let got = fetch.run(
        &mut Server(reply.to_vec()),
        Method::Get,
        &url,
        range,
        &mut |d| {
            body.extend_from_slice(d);
            Ok(())
        },
    );
    (got, body)
}

/// H9-6: resuming past the end gets RFC 9110's 416 with `bytes */1000`,
/// which is the caller's answer, not a head that cannot be read.
#[test]
fn a_416_with_its_unsatisfied_range_comes_back_as_itself() {
    let past = Some(Range {
        first: 1000,
        last: None,
    });
    for unit in ["bytes", "Bytes"] {
        let reply = format!(
            "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: {unit} */1000\r\nContent-Length: 0\r\n\r\n"
        );
        let (got, body) = get(reply.as_bytes(), past);
        let got = got.unwrap();
        assert_eq!((got.head.status, got.received), (416, 0), "{unit}");
        assert_eq!(got.head.content_range, None);
        assert!(body.is_empty());
    }
    // A 206's range is still held to its form.
    let bad =
        b"HTTP/1.1 206 Partial Content\r\nContent-Range: bytes */1000\r\nContent-Length: 0\r\n\r\n";
    assert_eq!(
        get(bad, past).0.err(),
        Some(HttpError::Head("a bad Content-Range"))
    );
    let good = b"HTTP/1.1 206 Partial Content\r\nContent-Range: Bytes 1000-1001/1002\r\nContent-Length: 2\r\n\r\nok";
    let (got, body) = get(good, past);
    assert_eq!(
        (got.unwrap().head.status, body.as_slice()),
        (206, &b"ok"[..])
    );
}

/// H9-8: a status wire cannot carry (`ok <100..=599>`) is refused at the head,
/// as `status_line` refuses it.
#[test]
fn a_status_outside_100_to_599_is_refused() {
    for status in ["999", "600", "042", "000"] {
        let reply = format!("HTTP/1.1 {status} Odd\r\nContent-Length: 0\r\n\r\n");
        assert_eq!(
            get(reply.as_bytes(), None).0.err(),
            Some(HttpError::Head("a status outside 100 to 599")),
            "{status}"
        );
    }
    let (got, _) = get(b"HTTP/1.1 599 Edge\r\nContent-Length: 0\r\n\r\n", None);
    assert_eq!(got.unwrap().head.status, 599);
}
