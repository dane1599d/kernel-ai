//! The fallback scan, for a table the walk cannot follow.

use crate::{Found, HEADER, How, MAX_DEPTH, name_string, pkg_length, values};

/// One pass that steps over each object it knows by its encoding and over
/// one byte of anything else. A Buffer, Package, String, Method, Field or
/// integer constant is stepped over whole, and so are the NameStrings and
/// fixed bytes of an External, Alias, Mutex, Event and OperationRegion, read
/// as the walk reads them. Scope, Device, Processor, PowerResource and
/// ThermalZone are stepped into and their depth kept until they end, so only
/// the root's name counts, as in the walk; past [`MAX_DEPTH`] of them, only a
/// name anchored at the root does.
///
/// A NameOp counts only where the pass steps, so never inside one of those
/// objects once the pass has met its opcode. But the pass steps through
/// anything else a byte at a time (a Store and its operands, say), and a
/// byte there that reads as one of those opcodes can carry it past a real
/// NameOp or into the middle of an object: what the scan finds is a guess.
pub(crate) fn scan(aml: &[u8], name: [u8; 4]) -> Found {
    let mut found = Found {
        first: None,
        definitions: 0,
        how: How::Scan,
    };
    // The objects the pass is inside, innermost last: where each ends, and
    // the depth of its scope, None once that is not known.
    let mut open = [(0, None); MAX_DEPTH];
    let mut inside = 0;
    // No String starts before here: the bytes up to it hold no NUL.
    let mut no_string = 0;
    let mut at = HEADER;
    while at < aml.len() {
        while inside > 0 && at >= open[inside - 1].0 {
            inside -= 1;
        }
        let (end, scope) = match inside {
            0 => (aml.len(), Some(0)),
            n => open[n - 1],
        };
        let next = aml.get(at + 1).copied();
        // Scope and its kin: where the PkgLength is, and the bytes between
        // the NameString and the terms.
        let kin = match (aml[at], next) {
            (0x10, _) => Some((at + 1, 0)),
            (0x5B, Some(0x82 | 0x85)) => Some((at + 2, 0)),
            (0x5B, Some(0x83)) => Some((at + 2, 6)),
            (0x5B, Some(0x84)) => Some((at + 2, 3)),
            _ => None,
        };
        if let Some((terms, close, depth)) =
            kin.and_then(|(pkg, fixed)| header(aml, pkg, fixed, end, scope))
        {
            if inside < MAX_DEPTH {
                open[inside] = (close, depth);
                inside += 1;
            } else {
                // Too deep to keep: the depth is lost until the innermost
                // kept one ends.
                open[inside - 1].1 = None;
            }
            at = terms;
            continue;
        }
        let whole = move |pkg: usize| pkg_length(aml, pkg, end).map_or(at + 1, |(_, close)| close);
        let fits = move |next: usize| if next <= end { next } else { at + 1 };
        // A NameString at `from` and `fixed` bytes after it.
        let named = move |from: usize, fixed: usize| {
            name_string(aml, from).map_or(at + 1, |(_, after)| fits(after + fixed))
        };
        at = match (aml[at], next) {
            // Name: the name, then its data stepped over as the next object.
            (0x08, _) => match name_string(aml, at + 1) {
                Some((path, after)) if after <= end => {
                    if path.names_root(name, scope) {
                        found.definitions = found.definitions.saturating_add(1);
                        if found.first.is_none() {
                            found.first = Some((at, values(aml, after, end)));
                        }
                    }
                    after
                }
                _ => at + 1,
            },
            // Integer constants.
            (0x0A, _) => fits(at + 2),
            (0x0B, _) => fits(at + 3),
            (0x0C, _) => fits(at + 5),
            (0x0E, _) => fits(at + 9),
            // String: any bytes up to its NUL, as ACPICA reads one.
            (0x0D, _) if at >= no_string => match string_end(aml, at + 1, end) {
                Some(next) => next,
                None => {
                    no_string = end;
                    at + 1
                }
            },
            // Buffer, Package, VarPackage, Method; Field, IndexField, BankField.
            (0x11..=0x14, _) => whole(at + 1),
            (0x5B, Some(0x81 | 0x86 | 0x87)) => whole(at + 2),
            // Alias: two NameStrings.
            (0x06, _) => match name_string(aml, at + 1) {
                Some((_, after)) => named(after, 0),
                None => at + 1,
            },
            // External: a NameString, ObjectType and ArgumentCount.
            (0x15, _) => named(at + 1, 2),
            // Mutex: a NameString and SyncFlags. Event: a NameString.
            (0x5B, Some(0x01)) => named(at + 2, 1),
            (0x5B, Some(0x02)) => named(at + 2, 0),
            // OperationRegion: a NameString and RegionSpace, then on through
            // its offset and length.
            (0x5B, Some(0x80)) => named(at + 2, 1),
            // If, Else, While: on into the predicate and the terms.
            (0xA0..=0xA2, _) => pkg_length(aml, at + 1, end).map_or(at + 1, |(body, _)| body),
            _ => at + 1,
        };
    }
    found
}

/// Scope or one of its kin whose PkgLength is at `pkg`, inside an object
/// ending at `end`, in a scope `scope` deep: where its terms start (past its
/// NameString and `fixed` bytes), where it ends, and the depth of its scope.
fn header(
    aml: &[u8],
    pkg: usize,
    fixed: usize,
    end: usize,
    scope: Option<usize>,
) -> Option<(usize, usize, Option<usize>)> {
    let (body, close) = pkg_length(aml, pkg, end).ok()?;
    let (path, after) = name_string(aml, body)?;
    let terms = after + fixed;
    (terms <= close).then_some((terms, close, path.depth(scope)))
}

/// Where a String whose characters start at `at` ends, past its NUL; None
/// when no NUL comes before `end`. Any byte but NUL is read as a character,
/// as ACPICA and the walk read one.
fn string_end(aml: &[u8], at: usize, end: usize) -> Option<usize> {
    let rest = aml.get(at..end).unwrap_or(&[]);
    rest.iter().position(|&b| b == 0).map(|i| at + i + 1)
}
