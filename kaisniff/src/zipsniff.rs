//! What a zip holds, from its local file headers.

use crate::Limits;

const DOCX: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const PPTX: &str = "application/vnd.openxmlformats-officedocument.presentationml.presentation";

fn odf(mimetype: &[u8]) -> Option<&'static str> {
    [
        "application/vnd.oasis.opendocument.text",
        "application/vnd.oasis.opendocument.spreadsheet",
        "application/vnd.oasis.opendocument.presentation",
        "application/vnd.oasis.opendocument.graphics",
    ]
    .into_iter()
    .find(|t| t.as_bytes() == mimetype)
}

fn le16(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes([b[at], b[at + 1]]) as usize
}

fn le32(b: &[u8], at: usize) -> usize {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize
}

/// The document type a zip names, from its first entries: an ODF `mimetype`
/// first entry (stored), or a `[Content_Types].xml` entry and then a `word/`, `xl/`
/// or `ppt/` one. Reads at most `max_zip` bytes and `max_zip_entries`
/// entries, and stops at the first entry whose size is not in its header
/// (a data descriptor) or whose header is cut.
pub fn refine_zip(bytes: &[u8], l: &Limits) -> Option<&'static str> {
    let b = &bytes[..bytes.len().min(l.max_zip)];
    let (mut at, mut seen_ct) = (0usize, false);
    for _ in 0..l.max_zip_entries {
        if b.get(at..at.checked_add(30)?)?[..4] != *b"PK\x03\x04" {
            return None;
        }
        let flags = le16(b, at + 6);
        let method = le16(b, at + 8);
        let csize = le32(b, at + 18);
        let (nlen, elen) = (le16(b, at + 26), le16(b, at + 28));
        let name = b.get(at + 30..at + 30 + nlen)?;
        let data = at + 30 + nlen + elen;
        if name == b"mimetype" && at == 0 {
            // The first entry, stored, as the ODF packaging says; a short value.
            if method == 0 && csize <= 128 {
                return odf(b.get(data..data.checked_add(csize)?)?);
            }
            return None;
        }
        if name == b"[Content_Types].xml" {
            seen_ct = true;
        } else if seen_ct {
            if name.starts_with(b"word/") {
                return Some(DOCX);
            }
            if name.starts_with(b"xl/") {
                return Some(XLSX);
            }
            if name.starts_with(b"ppt/") {
                return Some(PPTX);
            }
        }
        // Its size is in the header, or this is as far as it goes.
        if flags & 8 != 0 && csize == 0 {
            return None;
        }
        at = data.checked_add(csize)?;
    }
    None
}
