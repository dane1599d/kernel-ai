//! Domain names.

use crate::Error;
use alloc::string::String;
use alloc::vec::Vec;

/// A domain name: labels of 1 to 63 bytes (any bytes: DNS-SD instance names are
/// UTF-8 and may hold dots and spaces), at most 255 bytes on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Name {
    labels: Vec<Vec<u8>>,
}

impl Name {
    pub fn from_labels(labels: Vec<Vec<u8>>) -> Result<Name, Error> {
        let mut len = 1usize;
        for l in &labels {
            if l.is_empty() || l.len() > 63 {
                return Err(Error::LabelTooLong);
            }
            len += l.len() + 1;
        }
        if len > 255 {
            return Err(Error::NameTooLong);
        }
        Ok(Name { labels })
    }

    /// `"_ipp._tcp.local"`: dotted labels, an optional final dot, no escapes.
    pub fn parse(s: &str) -> Result<Name, Error> {
        let s = s.strip_suffix('.').unwrap_or(s);
        if s.is_empty() {
            return Ok(Name::default());
        }
        let labels = s.split('.').map(|l| l.as_bytes().to_vec());
        if s.split('.').any(str::is_empty) {
            return Err(Error::BadName);
        }
        Name::from_labels(labels.collect())
    }

    pub fn labels(&self) -> &[Vec<u8>] {
        &self.labels
    }

    pub fn is_root(&self) -> bool {
        self.labels.is_empty()
    }

    /// Bytes on the wire without compression.
    pub fn wire_len(&self) -> usize {
        1 + self.labels.iter().map(|l| l.len() + 1).sum::<usize>()
    }

    /// Equal, ignoring ASCII case.
    pub fn same(&self, o: &Name) -> bool {
        self.labels.len() == o.labels.len()
            && self
                .labels
                .iter()
                .zip(&o.labels)
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    }

    /// Whether `suffix` is this name or a parent of it, ignoring ASCII case.
    pub fn ends_with(&self, suffix: &Name) -> bool {
        let (n, m) = (self.labels.len(), suffix.labels.len());
        n >= m
            && self.labels[n - m..]
                .iter()
                .zip(&suffix.labels)
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
    }

    /// A key for ordered maps: lower-cased labels, each with its length.
    pub fn canon(&self) -> Vec<u8> {
        let mut k = Vec::with_capacity(self.wire_len());
        for l in &self.labels {
            k.push(l.len() as u8);
            k.extend(l.iter().map(u8::to_ascii_lowercase));
        }
        k
    }

    /// Dotted, for display: bytes shown as they are where they are ASCII.
    pub fn to_dotted(&self) -> String {
        let mut s = String::new();
        for (i, l) in self.labels.iter().enumerate() {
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
/// `255 + max_jumps` steps.
pub(crate) fn read_name(
    pkt: &[u8],
    start: usize,
    max_jumps: usize,
    work: &mut u64,
) -> Result<(Name, usize), Error> {
    let (mut labels, mut pos, mut run, mut end) = (Vec::new(), start, start, None);
    let (mut jumps, mut wire) = (0, 1usize);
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
                wire += n + 1;
                if wire > 255 {
                    return Err(Error::NameTooLong);
                }
                labels.push(l.to_vec());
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
    Ok((Name { labels }, end.unwrap_or(pos)))
}
