//! Random damage: no panic, and what comes back keeps its invariants.
mod common;
use common::*;
use kaiauth::{Kind, Limits, Next, Session, parse_challenges, parse_params};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

const SEEDS: [&str; 6] = [
    "Newauth realm=\"apps\", type=1, title=\"Login to \\\"apps\\\"\", Basic realm=\"simple\"",
    "Negotiate YIIB+wYGKwYBBQUCoIIB7zCCAeug==, Basic realm=x",
    "Digest realm=\"http-auth@example.org\", qop=\"auth, auth-int\", algorithm=SHA-256, nonce=\"7ypf/xlj9XXwfDPEoM4URrv/xwf94BcCAzFZH4GiTo0v\", opaque=\"FQhe\", userhash=true, stale=true",
    "Bearer realm=\"example\", error=\"invalid_token\", error_description=\"The access token expired\"",
    "Basic realm=\"WallyWorld\", charset=\"UTF-8\"",
    "nextnonce=\"abc\", qop=auth, rspauth=\"00\", cnonce=\"x\", nc=00000001",
];

fn mutate(rng: &mut Rng, s: &str) -> String {
    let mut b = s.as_bytes().to_vec();
    for _ in 0..(rng.next() % 6) {
        if b.is_empty() {
            break;
        }
        let at = (rng.next() as usize) % b.len();
        match rng.next() % 5 {
            0 => b[at] ^= 1 << (rng.next() % 8),
            1 => b[at] = b"\",=\\ \r\n\t;"[(rng.next() % 9) as usize],
            2 => {
                b.remove(at);
            }
            3 => b.insert(at, b"\",=\\ a\r"[(rng.next() % 7) as usize]),
            _ => b.truncate(at),
        }
    }
    String::from_utf8_lossy(&b).into_owned()
}

#[test]
fn damaged_headers_never_panic_and_keep_their_shape() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let l = Limits::default();
    let (mut ok, mut err) = (0, 0);
    for _ in 0..40_000 {
        let seed = SEEDS[(rng.next() % 6) as usize];
        let h = mutate(&mut rng, seed);
        match parse_challenges(&[&h], &l) {
            Ok(cs) => {
                ok += 1;
                assert!(cs.len() <= l.max_challenges);
                for c in &cs {
                    assert!(
                        !c.scheme().is_empty()
                            && c.scheme().bytes().all(|b| !b.is_ascii_uppercase())
                    );
                    assert!(c.params().len() <= l.max_params);
                    assert!(c.token68().is_none() || c.params().is_empty());
                    for (n, v) in c.params() {
                        assert!(!n.is_empty() && n.len() <= l.max_value && v.len() <= l.max_value);
                        assert!(
                            !v.bytes().any(|b| (b < 0x20 && b != b'\t') || b == 0x7F),
                            "{h:?}"
                        );
                    }
                    let mut names: Vec<&String> = c.params().iter().map(|(n, _)| n).collect();
                    let n = names.len();
                    names.sort();
                    names.dedup();
                    assert_eq!(names.len(), n, "{h:?}");
                }
            }
            Err(_) => err += 1,
        }
        let _ = parse_params(&h, &l);
    }
    assert!(ok > 2000 && err > 2000, "{ok} {err}");
}

#[test]
fn whatever_is_offered_the_header_built_has_no_line_breaks() {
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let l = lim();
    let o = origin("https://example.org");
    let st = store_for("https://example.org", REALM);
    let mut built = 0;
    for _ in 0..30_000 {
        let seed = [
            "Digest realm=\"http-auth@example.org\", qop=auth, nonce=\"n1\", opaque=\"o\"",
            "Basic realm=\"http-auth@example.org\"",
        ][(rng.next() % 2) as usize];
        let h = mutate(&mut rng, seed);
        let Ok(cs) = parse_challenges(&[&h], &l) else {
            continue;
        };
        let Ok(mut s) = Session::start(&o, Kind::Server, &cs, &st, CNONCE, &l) else {
            continue;
        };
        let hdr = s.authorize(&o, "GET", "/x").unwrap();
        assert!(!hdr.value().contains(['\r', '\n']), "{h:?}");
        built += 1;
        // Whatever the next reply says, it is a named result.
        let r = s.next(401, &[&mutate(&mut rng, SEEDS[2])], "abcdefgh12");
        assert!(matches!(
            r,
            Ok(Next::Retry | Next::Rejected | Next::Done) | Err(_)
        ));
        let _ = s.check_info(&mutate(&mut rng, SEEDS[5]));
    }
    assert!(built > 500, "{built}");
}
