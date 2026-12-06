//! Finding a controller's active namespaces, with one Identify Namespace for
//! each: from the active namespace list (CNS 02h) from NVMe 1.1, and otherwise,
//! or if the list fails, by identifying each NSID up to NN in turn and keeping
//! the pages that give a size.

use crate::command::{CNS_ACTIVE_NAMESPACES, CNS_NAMESPACE};
use crate::identify::{self, Namespace};

/// Where Identify pages come from: the kernel's admin queue, or a test's fake.
pub trait Identify {
    type Error;
    /// The page that Identify with `cns` for `nsid` returns.
    fn identify(&mut self, cns: u32, nsid: u32) -> Result<&[u8], Self::Error>;
}

/// Hands `found` each active namespace, at most `MAX`, in ascending order, with
/// its Identify Namespace page, on a controller of version `vs` (the VS
/// register) and NN `count`. Each namespace is identified once: the scan hands
/// on the page it found the namespace active by.
pub fn each<const MAX: usize, I: Identify>(
    source: &mut I,
    vs: u32,
    count: u32,
    mut found: impl FnMut(u32, &[u8]) -> Result<(), I::Error>,
) -> Result<(), I::Error> {
    if identify::lists_namespaces(vs)
        && let Ok(page) = source.identify(CNS_ACTIVE_NAMESPACES, 0)
    {
        // The list's page is overwritten by the next Identify, so the IDs are
        // copied out first.
        let mut listed = [0u32; MAX];
        let mut taken = 0;
        for (slot, nsid) in listed.iter_mut().zip(identify::active_namespaces(page)) {
            *slot = nsid;
            taken += 1;
        }
        for &nsid in &listed[..taken] {
            found(nsid, source.identify(CNS_NAMESPACE, nsid)?)?;
        }
        return Ok(());
    }
    for nsid in identify::scanned_namespaces(count, MAX) {
        let page = source.identify(CNS_NAMESPACE, nsid)?;
        if Namespace::active(page) {
            found(nsid, page)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identify::IDENTIFY_BYTES;

    /// A controller with namespaces `active` out of NN, counting the Identify
    /// commands sent to it.
    struct Fake {
        active: &'static [u32],
        list_fails: bool,
        page: [u8; IDENTIFY_BYTES],
        sent: usize,
    }

    impl Fake {
        fn new(active: &'static [u32]) -> Self {
            Self {
                active,
                list_fails: false,
                page: [0; IDENTIFY_BYTES],
                sent: 0,
            }
        }
    }

    impl Identify for Fake {
        type Error = ();
        fn identify(&mut self, cns: u32, nsid: u32) -> Result<&[u8], ()> {
            self.sent += 1;
            self.page = [0; IDENTIFY_BYTES];
            match cns {
                CNS_ACTIVE_NAMESPACES if self.list_fails => return Err(()),
                CNS_ACTIVE_NAMESPACES => {
                    for (at, id) in self.active.iter().enumerate() {
                        self.page[4 * at..4 * at + 4].copy_from_slice(&id.to_le_bytes());
                    }
                }
                CNS_NAMESPACE if self.active.contains(&nsid) => {
                    // NSZE: a size that tells the page from an inactive NSID's.
                    self.page[0..8].copy_from_slice(&u64::from(nsid).to_le_bytes());
                }
                _ => {}
            }
            Ok(&self.page)
        }
    }

    /// The namespaces one scan hands on, checking each comes with its own page,
    /// and the Identify commands it sent.
    fn scan(fake: &mut Fake, vs: u32, count: u32) -> ([u32; 8], usize, usize) {
        let mut found = [0; 8];
        let mut taken = 0;
        each::<8, _>(fake, vs, count, |nsid, page| {
            assert_eq!(page[0..8], u64::from(nsid).to_le_bytes(), "nsid {nsid}");
            found[taken] = nsid;
            taken += 1;
            Ok(())
        })
        .unwrap();
        (found, taken, fake.sent)
    }

    #[test]
    fn a_scan_identifies_each_namespace_once() {
        // NVMe 1.0, NN 4, with 1 and 3 active: one Identify Namespace for each
        // NSID, and the active ones are handed on with that page.
        let (found, taken, sent) = scan(&mut Fake::new(&[1, 3]), 0x0001_0000, 4);
        assert_eq!(found[..taken], [1, 3]);
        assert_eq!(sent, 4);
        // A list that fails falls back to the same scan, after the list's one.
        let mut fake = Fake::new(&[2]);
        fake.list_fails = true;
        let (found, taken, sent) = scan(&mut fake, 0x0001_0400, 3);
        assert_eq!(found[..taken], [2]);
        assert_eq!(sent, 1 + 3);
    }

    #[test]
    fn a_listed_namespace_is_identified_once() {
        let (found, taken, sent) = scan(&mut Fake::new(&[2, 5]), 0x0001_0400, 8);
        assert_eq!(found[..taken], [2, 5]);
        assert_eq!(sent, 1 + 2);
    }

    #[test]
    fn no_more_than_max_are_handed_on() {
        static MANY: [u32; 10] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let (found, taken, sent) = scan(&mut Fake::new(&MANY), 0x0001_0400, 10);
        assert_eq!(found[..taken], MANY[..8]);
        assert_eq!(sent, 1 + 8);
        let (_, taken, sent) = scan(&mut Fake::new(&MANY), 0x0001_0000, 10);
        assert_eq!((taken, sent), (8, 8));
    }
}
