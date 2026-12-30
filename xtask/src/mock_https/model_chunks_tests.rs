//! A model downloaded against the chunk list the image carries: the `models`
//! role as xtask signs it, in the image's layout, its `kai-chunks 1` list read
//! as `updated` reads it (`kaipkg::models`), then the model fetched by `kainet`
//! from the HTTPS mock and held to that list.

use super::*;
use crate::pkgrepo::{image_layout, models, tuf};
use kainet::chunks::{CHUNK, Chunks};
use kainet::client::{self, Wall};
use kainet::download::{Answer, DownloadError, Partial, download};
use kainet::http::{Dial, Fetch, HttpError, Limits, Method, Range, TlsConnect, Url};
use kaipkg::generation::Time;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;

/// 2030-01-01, inside the mock's certificates.
const NOW: u64 = 1_893_456_000;
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

fn at_2030() -> Option<u64> {
    Some(NOW)
}

struct Local(u16);

impl Dial for Local {
    type Transport = Tcp;

    fn dial(&mut self, _: &str, _: u16) -> Result<Tcp, HttpError> {
        let stream = TcpStream::connect(("127.0.0.1", self.0))
            .map_err(|_| HttpError::Connect("the mock refused"))?;
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .map_err(|_| HttpError::Connect("no timeout"))?;
        Ok(Tcp(stream))
    }
}

fn connect(mock: &Mock) -> TlsConnect<Local> {
    let mut roots = RootCertStore::empty();
    roots.add(CertificateDer::from(mock.ca().to_vec())).unwrap();
    let wall = Wall {
        now_s: at_2030,
        floor_s: client::FLOOR_S,
    };
    TlsConnect {
        config: client::config(pki::provider(), roots, Arc::new(wall)).unwrap(),
        dial: Local(mock.port),
    }
}

fn on_443(host: &str, port: u16) -> bool {
    port == 443 && host == MODELS
}

/// The list the image carries for `model`, held to its signed target.
fn signed_list(model: &models::Model) -> Chunks {
    let keys = tuf::Keys::generate().unwrap();
    let repo = tuf::build_with_models(&[], std::slice::from_ref(model), &keys, Time(NOW)).unwrap();
    let mut image = image_layout(repo).unwrap();
    let checked = kaipkg::models::check(&mut image).unwrap();
    let [(sha, target)] = checked.chunks.as_slice() else {
        panic!("one model, one list");
    };
    let bytes = kaipkg::models::image_chunks(&mut image, sha, target).unwrap();
    Chunks::parse(&bytes.unwrap()).unwrap()
}

#[derive(Default)]
struct Memory {
    bytes: Vec<u8>,
    done: usize,
    finished: bool,
}

impl Partial for Memory {
    fn checkpoint(&mut self) -> Result<usize, DownloadError> {
        Ok(self.done)
    }

    fn record(&mut self, done: usize) -> Result<(), DownloadError> {
        self.done = done;
        Ok(())
    }

    fn write(&mut self, offset: u64, bytes: &[u8]) -> Result<(), DownloadError> {
        let end = offset as usize + bytes.len();
        if self.bytes.len() < end {
            self.bytes.resize(end, 0);
        }
        self.bytes[offset as usize..end].copy_from_slice(bytes);
        Ok(())
    }

    fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), DownloadError> {
        let start = offset as usize;
        buf.copy_from_slice(&self.bytes[start..start + buf.len()]);
        Ok(())
    }

    fn finish(&mut self) -> Result<(), DownloadError> {
        self.finished = true;
        Ok(())
    }

    fn size(&mut self) -> Result<u64, DownloadError> {
        Ok(self.bytes.len() as u64)
    }
}

#[test]
fn the_images_signed_list_checks_a_models_download_chunk_by_chunk() {
    let model = models::fixture();
    let bytes = crate::disk::Fixture::Gguf.bytes();
    let file = "fixture.gguf";
    let mock = start(Content::new().model("kai/fixture", REVISION, file, bytes.clone())).unwrap();
    let list = signed_list(&model);
    assert_eq!(list.chunk, CHUNK);
    assert_eq!(list.count() as u64, model.length.div_ceil(CHUNK));
    let zero = || 0;
    let fetch = Fetch {
        limits: Limits::new(CHUNK, u64::MAX),
        allow: &on_443,
        clock: &zero,
    };
    let url = Url::parse(&format!(
        "https://{MODELS}/kai/fixture/resolve/{REVISION}/{file}"
    ))
    .unwrap();
    let mut partial = Memory::default();
    let mut connect = connect(&mock);
    download(&list, &mut partial, &mut |range: Range, sink| {
        let got = fetch.run(&mut connect, Method::Get, &url, Some(range), sink)?;
        Ok(Answer::from(&got))
    })
    .unwrap();
    assert!(partial.finished);
    assert_eq!(partial.bytes, bytes);
}
