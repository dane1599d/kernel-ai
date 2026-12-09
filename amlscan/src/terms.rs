//! The walk's table of opcodes: how it steps over each term it knows at the
//! namespace level, and where it stops.

use crate::{MAX_DEPTH, Stop, Walk, name_start, name_string, pkg_length, skip_data, values};

impl Walk<'_> {
    /// A term list from `at` to `end`, in a scope `scope` deep.
    pub(crate) fn terms(
        &mut self,
        mut at: usize,
        end: usize,
        depth: usize,
        scope: usize,
    ) -> Result<(), Stop> {
        if depth > MAX_DEPTH {
            return Err(Stop);
        }
        // Whether an If just before held, for an Else after it; None when
        // there was none or the walk could not tell.
        let mut held = None;
        while at < end {
            let prior = held.take();
            at = match self.byte(at)? {
                // Zero and Noop: padding between objects.
                0x00 | 0xA3 => at + 1,
                // Name: NameString, DataRefObject. A definition counts once
                // the walk has stepped over it.
                0x08 => {
                    let (path, after) = name_string(self.aml, at + 1).ok_or(Stop)?;
                    let next = skip_data(self.aml, after, end)?;
                    if self.may_be(path, scope) {
                        let values = values(self.aml, after, end);
                        self.saw(at, values);
                    }
                    next
                }
                // Scope: PkgLength, NameString, terms.
                0x10 => self.enter(at, end, 0, depth, scope)?,
                // Method: skipped whole; one of the name is a definition.
                0x14 => {
                    let (body, close) = pkg_length(self.aml, at + 1, end).map_err(|_| Stop)?;
                    self.named(at, body, scope)?;
                    close
                }
                // Buffer, Package, VarPackage: skipped whole.
                0x11..=0x13 => pkg_length(self.aml, at + 1, end).map_err(|_| Stop)?.1,
                // If, Else, While: entered past the predicate.
                op @ 0xA0..=0xA2 => {
                    let (close, truth) = self.branch(at, end, depth, scope, prior)?;
                    if op == 0xA0 {
                        held = truth;
                    }
                    close
                }
                // Alias: the NameString of what it names, then its own. It
                // is made only if what it names is there, which the walk
                // cannot tell, so one of the name is under a condition.
                0x06 => {
                    let (_, after) = name_string(self.aml, at + 1).ok_or(Stop)?;
                    let under = core::mem::replace(&mut self.under, true);
                    let next = self.named(at, after, scope);
                    self.under = under;
                    next?
                }
                // External: NameString, ObjectType, ArgumentCount.
                0x15 => name_string(self.aml, at + 1).ok_or(Stop)?.1 + 2,
                // CreateDWordField, CreateWordField, CreateByteField,
                // CreateBitField, CreateQWordField: the buffer, the index,
                // then the field's NameString.
                0x8A..=0x8D | 0x8F => self.create(at, at + 1, 2, end, scope)?,
                0x5B => match self.byte(at + 1)? {
                    // Device, ThermalZone: PkgLength, NameString, terms.
                    0x82 | 0x85 => self.enter(at, end, 0, depth, scope)?,
                    // Processor: ProcID, PblkAddr, PblkLen before its terms.
                    0x83 => self.enter(at, end, 6, depth, scope)?,
                    // PowerResource: SystemLevel, ResourceOrder.
                    0x84 => self.enter(at, end, 3, depth, scope)?,
                    // Field, IndexField, BankField: skipped whole, but where
                    // the scope may be the root, a unit of the name counts.
                    kind @ (0x81 | 0x86 | 0x87) if scope == 0 || self.loose => {
                        self.units(kind, at + 1, end)?
                    }
                    0x81 | 0x86 | 0x87 => pkg_length(self.aml, at + 2, end).map_err(|_| Stop)?.1,
                    // CreateField: the buffer, the bit index, the bit count,
                    // then the field's NameString.
                    0x13 => self.create(at, at + 2, 3, end, scope)?,
                    // Mutex: NameString, SyncFlags. Event: NameString.
                    0x01 => self.named(at, at + 2, scope)? + 1,
                    0x02 => self.named(at, at + 2, scope)?,
                    // OperationRegion: NameString, space, offset, length.
                    0x80 => {
                        let after = self.named(at, at + 2, scope)?;
                        let offset = skip_data(self.aml, after + 1, end)?;
                        skip_data(self.aml, offset, end)?
                    }
                    _ => return Err(Stop),
                },
                _ => return Err(Stop),
            };
        }
        // An object that ran past its scope is not one the walk can follow.
        if at > end { Err(Stop) } else { Ok(()) }
    }

    /// A CreateField or one of its kin at `at`, whose `operands` TermArgs
    /// start at `from`, inside a scope `scope` deep ending at `end`. Each
    /// operand is stepped over as a DataRefObject is (a constant, a String,
    /// a Buffer, a Package or a name, which is taken for an object, not a
    /// method call with arguments), and the walk stops at any other. Then
    /// the NameString of the buffer field it makes: a definition if it may
    /// be the name in the root. One with a name among its operands is under
    /// a condition: the name may be missing as the table loads, or a method
    /// whose arguments are the terms the walk read after it, and then the
    /// firmware makes no field of the name. Returns where it ends.
    fn create(
        &mut self,
        at: usize,
        from: usize,
        operands: usize,
        end: usize,
        scope: usize,
    ) -> Result<usize, Stop> {
        let mut next = from;
        let mut named = false;
        for _ in 0..operands {
            named |= self.aml.get(next).is_some_and(|&byte| name_start(byte));
            next = skip_data(self.aml, next, end)?;
        }
        let under = self.under;
        self.under |= named;
        let made = self.named(at, next, scope);
        self.under = under;
        made
    }
}
