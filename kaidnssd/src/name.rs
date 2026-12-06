//! Domain names.

use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;

/// A domain name: labels of 1 to 63 bytes (any bytes: DNS-SD instance names are
/// UTF-8 and may hold dots and spaces), at most 255 bytes on the wire. It is one
/// buffer of length-prefixed labels, without the root's zero.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Name {
    wire: Vec<u8>,
}

/// The labels of a name.
pub struct Labels<'a>(&'a [u8]);

impl<'a> Iterator for Labels<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<&'a [u8]> {
        let (n, rest) = self.0.split_first()?;
        let (label, rest) = rest.split_at(usize::from(*n));
        self.0 = rest;
        Some(label)
    }
}

impl Name {
    pub fn from_labels<I, L>(labels: I) -> Result<Name, Error>
    where
        I: IntoIterator<Item = L>,
        L: AsRef<[u8]>,
    {
        let mut wire = Vec::new();
        for l in labels {
            let l = l.as_ref();
            if l.is_empty() || l.len() > 63 {
                return Err(Error::LabelTooLong);
            }
            wire.push(l.len() as u8);
            wire.extend_from_slice(l);
            if wire.len() + 1 > 255 {
                return Err(Error::NameTooLong);
            }
        }
        Ok(Name { wire })
    }

    /// `"_ipp._tcp.local"`: dotted labels, an optional final dot, no escapes.
    pub fn parse(s: &str) -> Result<Name, Error> {
        let s = s.strip_suffix('.').unwrap_or(s);
        if s.is_empty() {
            return Ok(Name::default());
        }
        if s.split('.').any(str::is_empty) {
            return Err(Error::BadName);
        }
        Name::from_labels(s.split('.').map(str::as_bytes))
    }

    pub fn labels(&self) -> Labels<'_> {
        Labels(&self.wire)
    }

    pub fn label_count(&self) -> usize {
        self.labels().count()
    }

    pub fn is_root(&self) -> bool {
        self.wire.is_empty()
    }

    /// Bytes on the wire without compression.
    pub fn wire_len(&self) -> usize {
        self.wire.len() + 1
    }

    /// Equal, ignoring ASCII case. (A length byte is under 64, so lowering case
    /// leaves it alone.)
    pub fn same(&self, o: &Name) -> bool {
        self.wire.eq_ignore_ascii_case(&o.wire)
    }

    /// Whether `suffix` is this name or a parent of it, ignoring ASCII case.
    pub fn ends_with(&self, suffix: &Name) -> bool {
        let (a, b) = (&self.wire, &suffix.wire);
        let Some(off) = a.len().checked_sub(b.len()) else {
            return false;
        };
        // The tail must start on a label, not inside one.
        let mut at = 0;
        while at < off {
            at += 1 + usize::from(a[at]);
        }
        at == off && a[off..].eq_ignore_ascii_case(b)
    }

    /// A key for ordered maps: the labels lower-cased, each with its length.
    pub fn canon(&self) -> Vec<u8> {
        self.wire.to_ascii_lowercase()
    }

    /// The labels from the `n`th on, as a name.
    pub(crate) fn skip(&self, n: usize) -> Name {
        let mut at = 0;
        for _ in 0..n {
            if at >= self.wire.len() {
                break;
            }
            at += 1 + usize::from(self.wire[at]);
        }
        Name {
            wire: self.wire[at..].to_vec(),
        }
    }

    /// The suffixes starting at each label, as wire bytes (for compression).
    pub(crate) fn suffixes(&self) -> impl Iterator<Item = &[u8]> {
        let mut at = 0;
        core::iter::from_fn(move || {
            let w = self.wire.get(at..).filter(|w| !w.is_empty())?;
            at += 1 + usize::from(w[0]);
            Some(w)
        })
    }

    /// Dotted, for display: bytes shown as they are where they are ASCII.
    pub fn to_dotted(&self) -> String {
        let mut s = String::new();
        for (i, l) in self.labels().enumerate() {
            if i > 0 {
                s.push('.');
            }
            s.push_str(&String::from_utf8_lossy(l));
        }
        s
    }
}

/// Read the name at `start`, following pointers. Returns it and the offset after
/// it in the stream it was read from (after its first pointer, if it has one).
/// A pointer must go to before the run of labels it ends and not into the header,
/// so a run starts lower each time and no loop can form; and at most `max_jumps`
/// are followed. Each step adds one to `work`, so a name costs at most
/// `255 + max_jumps` steps, and one allocation of at most 254 bytes.
pub(crate) fn read_name(
    pkt: &[u8],
    start: usize,
    max_jumps: usize,
    work: &mut u64,
) -> Result<(Name, usize), Error> {
    let mut buf = [0u8; 255];
    let (mut len, mut pos, mut run, mut end, mut jumps) = (0usize, start, start, None, 0);
    loop {
        *work += 1;
        let b = *pkt.get(pos).ok_or(Error::Truncated)?;
        match b >> 6 {
            0 if b == 0 => {
                pos += 1;
                break;
            }
            0 => {
                let n = usize::from(b);
                let l = pkt.get(pos + 1..pos + 1 + n).ok_or(Error::Truncated)?;
                if len + 1 + n + 1 > 255 {
                    return Err(Error::NameTooLong);
                }
                buf[len] = b;
                buf[len + 1..len + 1 + n].copy_from_slice(l);
                len += 1 + n;
                pos += 1 + n;
            }
            3 => {
                let lo = *pkt.get(pos + 1).ok_or(Error::Truncated)?;
                let target = usize::from(b & 0x3F) << 8 | usize::from(lo);
                end.get_or_insert(pos + 2);
                if target >= run || target < 12 {
                    return Err(Error::BadPointer);
                }
                jumps += 1;
                if jumps > max_jumps {
                    return Err(Error::TooManyJumps);
                }
                (pos, run) = (target, target);
            }
            _ => return Err(Error::BadLabel(b)),
        }
    }
    Ok((
        Name {
            wire: buf[..len].to_vec(),
        },
        end.unwrap_or(pos),
    ))
}
