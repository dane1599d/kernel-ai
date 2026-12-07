//! **Interim** (S10-3): the model's identity for its KV files' key when the boot
//! names no SHA-256, moved out of `local.rs` whole.

use user::sys;

/// The first bytes [`model_id`] hashes: the GGUF header, tokenizer and tensor
/// table, and the first tensors.
const ID_HEAD: usize = 32 << 20;
/// Further 1 MiB samples it hashes, evenly spaced.
const ID_SAMPLES: usize = 64;
/// Hashed between 1 ms sleeps, so the burst limit never sees one long run.
const ID_STEP: usize = 16 << 20;

/// **Interim** (S10-3), the model's identity for its KV files' key when the
/// boot names no SHA-256 (a model attached by path): the file's length, and FNV-1a64 over its first
/// [`ID_HEAD`] bytes and [`ID_SAMPLES`] 1 MiB samples spread over the rest,
/// about 96 MiB. All of the 2.5 GB would take the guest over 10 s.
pub(crate) fn model_id(bytes: &[u8]) -> [u8; 32] {
    let mut fnv = kabi::model::Fnv1a::new();
    let mut hash = |part: &[u8]| {
        for piece in part.chunks(ID_STEP) {
            fnv.update(piece);
            sys::sleep_ms(1);
        }
    };
    hash(&bytes[..bytes.len().min(ID_HEAD)]);
    let rest = bytes.len().saturating_sub(ID_HEAD);
    for i in 0..ID_SAMPLES {
        let at = ID_HEAD + rest / ID_SAMPLES * i;
        hash(&bytes[at.min(bytes.len())..(at + (1 << 20)).min(bytes.len())]);
    }
    let mut id = [0u8; 32];
    id[..8].copy_from_slice(&fnv.finish().to_le_bytes());
    id[8..16].copy_from_slice(&(bytes.len() as u64).to_le_bytes());
    id
}
