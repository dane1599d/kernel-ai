//! The header blocks of one entry as the writer lays them: a ustar header,
//! behind a pax header when a field does not fit ustar's.

use crate::header::BLOCK;

/// The largest value of an 11-digit octal field: 8 GiB less one, and 2^33 - 1
/// as a time.
pub(crate) const MAX_OCTAL: u64 = 0o77_777_777_777;
/// ustar's name and link name fields.
const FIELD: usize = 100;
/// ustar's prefix field.
const PREFIX: usize = 155;

/// What one entry's headers say.
pub(crate) struct Fields<'a> {
    /// The path; a folder's ends in `/`.
    pub(crate) path: &'a str,
    /// The type flag: `0` file, `5` folder, `2` symbolic link.
    pub(crate) kind: u8,
    pub(crate) mode: u32,
    pub(crate) size: u64,
    pub(crate) mtime: i64,
    pub(crate) link: Option<&'a str>,
}

/// `path` split for ustar: the prefix and the name, at a `/`, each within
/// its field and not empty; the whole when it fits the name field.
fn split(path: &str) -> Option<(&str, &str)> {
    if path.len() <= FIELD {
        return Some(("", path));
    }
    // The first `/` that leaves a name that fits; a later one would only
    // lengthen the prefix.
    let at = path.len() - FIELD - 1;
    let slash = at + path[at..].find('/')?;
    let (prefix, name) = (&path[..slash], &path[slash + 1..]);
    (slash > 0 && slash <= PREFIX && !name.is_empty()).then_some((prefix, name))
}

/// `text` as ustar can carry it when it cannot: ASCII (a character that is
/// not becomes `_`), the last 100 bytes. A reader that knows pax reads the
/// real one from the pax header.
fn fallback(text: &str) -> String {
    let ascii: String = text
        .chars()
        .map(|c| if c.is_ascii() { c } else { '_' })
        .collect();
    let from = ascii.len().saturating_sub(FIELD);
    ascii[from..].trim_start_matches('/').to_string()
}

/// One pax record, `"%d %s=%s\n"` with its length counting itself.
fn record(out: &mut Vec<u8>, key: &str, value: &str) {
    let body = key.len() + value.len() + 3; // space, '=' and '\n'
    let mut len = body + 1;
    while len.to_string().len() + body != len {
        len += 1;
    }
    out.extend_from_slice(format!("{len} {key}={value}\n").as_bytes());
}

/// An octal field of `width` bytes: digits, then a NUL.
fn octal(block: &mut [u8; BLOCK], at: usize, width: usize, value: u64) {
    let text = format!("{value:0w$o}", w = width - 1);
    block[at..at + width - 1].copy_from_slice(text.as_bytes());
}

/// A header block: every field but the name, size and link set by the caller,
/// then its checksum.
fn block(name: &[u8], prefix: &[u8], f: (u8, u32, u64, u64), link: &[u8]) -> [u8; BLOCK] {
    let (kind, mode, size, mtime) = f;
    let mut b = [0u8; BLOCK];
    b[..name.len()].copy_from_slice(name);
    octal(&mut b, 100, 8, u64::from(mode));
    octal(&mut b, 108, 8, 0);
    octal(&mut b, 116, 8, 0);
    octal(&mut b, 124, 12, size);
    octal(&mut b, 136, 12, mtime);
    b[156] = kind;
    b[157..157 + link.len()].copy_from_slice(link);
    b[257..265].copy_from_slice(b"ustar\x0000");
    octal(&mut b, 329, 8, 0);
    octal(&mut b, 337, 8, 0);
    b[345..345 + prefix.len()].copy_from_slice(prefix);
    b[148..156].fill(b' ');
    let sum: u32 = b.iter().map(|&x| u32::from(x)).sum();
    b[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    b[155] = b' ';
    b
}

/// The blocks of one entry's headers: a pax header first when a name, a link
/// name, a size or a time does not fit ustar's fields, then the ustar header.
pub(crate) fn headers(f: &Fields) -> Vec<u8> {
    let mut pax = Vec::new();
    let split = if f.path.is_ascii() {
        split(f.path)
    } else {
        None
    };
    let fallback_name;
    let (prefix, name) = match split {
        Some(parts) => parts,
        None => {
            record(&mut pax, "path", f.path);
            fallback_name = fallback(f.path);
            ("", fallback_name.as_str())
        }
    };
    let fallback_link;
    let link = match f.link {
        Some(link) if link.is_ascii() && link.len() <= FIELD => link,
        Some(link) => {
            record(&mut pax, "linkpath", link);
            fallback_link = fallback(link);
            fallback_link.as_str()
        }
        None => "",
    };
    let size = if f.size > MAX_OCTAL {
        record(&mut pax, "size", &f.size.to_string());
        MAX_OCTAL
    } else {
        f.size
    };
    let mtime = match u64::try_from(f.mtime) {
        Ok(t) if t <= MAX_OCTAL => t,
        _ => {
            record(&mut pax, "mtime", &f.mtime.to_string());
            if f.mtime < 0 { 0 } else { MAX_OCTAL }
        }
    };
    let mut out = Vec::new();
    if !pax.is_empty() {
        let label = format!("PaxHeaders/{}", fallback(f.path));
        let label = &label.as_bytes()[..label.len().min(FIELD)];
        let head = block(label, b"", (b'x', 0o644, pax.len() as u64, 0), b"");
        out.extend_from_slice(&head);
        out.extend_from_slice(&pax);
        out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
    }
    out.extend_from_slice(&block(
        name.as_bytes(),
        prefix.as_bytes(),
        (f.kind, f.mode, size, mtime),
        link.as_bytes(),
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The writer refuses sizes over `MAX_OCTAL` for now; the header code
    /// that gives them a pax `size` is held to its form until it is used.
    #[test]
    fn a_size_of_8_gib_is_a_pax_record_and_the_largest_field() {
        let f = Fields {
            path: "f",
            kind: b'0',
            mode: 0o644,
            size: 8 << 30,
            mtime: 1,
            link: None,
        };
        let h = headers(&f);
        assert_eq!(h.len(), 3 * BLOCK);
        assert_eq!(h[156], b'x');
        assert!(h[BLOCK..].starts_with(b"19 size=8589934592\n"));
        assert_eq!(&h[2 * BLOCK + 124..2 * BLOCK + 135], b"77777777777");
    }
}
