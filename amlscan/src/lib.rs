//! A small, bounded scan of ACPI's AML (ACPI 6.5 chapter 20) for one Name
//! object: \_S5_, whose package gives the SLP_TYPa and SLP_TYPb values that
//! PM1 control takes to turn the machine off, or \_S3_ for later. It is not
//! an interpreter: a \_S5_ that is a method, or whose package holds anything
//! but constants, is reported as needing one.
//!
//! The scan walks the table's namespace level as AML lays it out: Scope,
//! Device, Processor, PowerResource and ThermalZone are entered; If, Else
//! and While are entered past their predicate; Name's data is skipped by its
//! own encoding; Method, Field, Buffer and Package are skipped whole by their
//! PkgLength. So while the walk can follow the table, a "_S5_" inside a
//! string, a buffer or a method body is never taken for the object. Only the
//! root's name counts: `\_S5_`, or `_S5_` where the scope is the root, never
//! a device's own. Any object the root defines of the name is a definition:
//! a Method, a field unit, a Mutex or a Device made first is what the name
//! is, and a Name after it fails. An Alias is made only if what it names is
//! there, so one of the name is under a condition.
//!
//! A definition under a condition may not be the firmware's. An If whose
//! predicate is an integer constant that holds, or fails, alike as 32 bits
//! and as 64 is evaluated with its Else, and a branch that fails is skipped;
//! any other condition, a second definition, or a branch the walk could not
//! follow makes the answer [`How::Conditional`]. The table skips the terms
//! of a Device, Processor, PowerResource or ThermalZone that repeats one
//! already there (an earlier table's, a predefined one such as \_SB_, or one
//! an earlier Scope (\_SB) held), and those of a Scope whose target is
//! missing or cannot hold terms; the walk cannot tell, so what each holds is
//! taken as under a condition: every Device and its kin, and every Scope but
//! of the root or of \_SB_, \_PR_, \_GPE, \_TZ_ or \_SI_, which the
//! namespace always has.
//!
//! If the walk meets an opcode it does not know at that level before it has
//! found a definition, or finds nothing after stepping over a condition whose
//! predicate or terms it could not follow, it falls back to a scan
//! ([`How::Scan`]): one pass that steps over each object it knows by its
//! encoding and over one byte of anything else, and takes a NameOp only where
//! it steps. What the scan finds is a guess the walk could not check, and
//! [`sleep_type`] says so.
//!
//! Every read is checked against the table: a PkgLength past its enclosing
//! object, one of 2 to 4 bytes with its reserved bits set, a claimed table
//! length past the bytes given (4 GiB, say), a package of no elements and a
//! sleep type past 7 are each an [`Error`] or a [`Refused`] definition. Both
//! ways are linear in the table, and nesting is bounded by [`MAX_DEPTH`].
//!
//! Written from the ACPI 6.5 specification; no code was taken from ACPICA
//! or another parser.

#![no_std]
#![forbid(unsafe_code)]

mod scan;

/// Bytes of the table header before the AML.
pub const HEADER: usize = 36;
/// How deep Scope and its kin nest before the walk gives up.
pub const MAX_DEPTH: usize = 64;

pub const S5: [u8; 4] = *b"_S5_";
pub const S3: [u8; 4] = *b"_S3_";

/// The scopes the namespace always has in the root: a Scope of one opens it
/// whatever the tables hold.
const PREDEFINED: [[u8; 4]; 5] = [*b"_SB_", *b"_PR_", *b"_GPE", *b"_TZ_", *b"_SI_"];

/// Why a table was not scanned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Shorter than its header, or not a DSDT or SSDT.
    NotAml,
    /// A header claiming more bytes than were given, or fewer than itself.
    BadLength { claimed: u64, have: usize },
}

/// Why a definition of the name gave no values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It is a method or another object that is not a Name (a field unit, a
    /// Mutex, a Device or a Scope of it, say), or its value is not a package
    /// of constants: only an interpreter can say.
    NeedsInterpreter,
    /// Its PkgLength runs past what holds it.
    PastEnd,
    /// A PkgLength of 2 to 4 bytes with its reserved bits 5:4 set.
    ReservedBits,
    /// A package of no elements.
    Empty,
    /// A sleep type past 7 (SLP_TYP is 3 bits).
    TooBig(u64),
}

/// How the definition was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// By the walk of the namespace level, and the firmware's as the table
    /// loads: it is the only definition and no Alias, no branch was stepped
    /// over unseen, and it is in no Device or its kin, in no Scope but of
    /// the root or of \_SB_, \_PR_, \_GPE, \_TZ_ or \_SI_, and under no If,
    /// Else or While but an If whose integer constant holds, or the Else
    /// after one whose constant fails, as 32 bits and as 64 alike. The walk
    /// may have stopped after it. The walk runs no AML, so this does not
    /// cover AML that stores to the name later (a method that a Buffer's
    /// size or an OperationRegion's offset calls, say), nor AML after the
    /// definition, in this table or a later one, that retypes the name or
    /// ends the table's load, which deletes what the table made: a Scope of
    /// the name past where the walk stopped or in a later table, or a Scope
    /// of a Method, which ACPICA may take as the table's failure.
    Walk,
    /// By the walk, but the firmware may give other values or none: the
    /// first definition is under a condition the walk did not evaluate (a
    /// While is never taken to hold), in a Device or its kin or a Scope the
    /// table may skip, or an Alias, the name is defined more than once, or
    /// the walk stepped over a branch or a field list it could not follow.
    Conditional,
    /// By the fallback scan for NameOp and the name: the walk could not
    /// follow the table, so the values are not checked.
    Scan,
}

/// The sleep type values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sleep {
    pub typ_a: u8,
    pub typ_b: u8,
}

/// What a table says of the name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Found {
    /// The first definition: its offset in the table and its values, or why
    /// it gave none.
    pub first: Option<(usize, Result<Sleep, Refused>)>,
    /// Definitions of the name seen: Names, and other objects of the name
    /// (see [`Refused::NeedsInterpreter`]). The walk leaves out those in a
    /// branch it found to fail, but when it stopped, the count is the
    /// scan's Names with the walk's other objects if that is more, and the
    /// scan counts every Name, in any branch: then the count may be more
    /// than the firmware's. An If and its Else may each hold one, so more
    /// than one is not by itself the firmware's mistake, but which the
    /// firmware takes is not known here: the first is kept, as
    /// [`How::Conditional`].
    pub definitions: u32,
    pub how: How,
}

/// Scans `table`, a whole DSDT or SSDT, for the Name object `name`.
pub fn find(table: &[u8], name: [u8; 4]) -> Result<Found, Error> {
    if table.len() < HEADER || !(table.starts_with(b"DSDT") || table.starts_with(b"SSDT")) {
        return Err(Error::NotAml);
    }
    let claimed = u32::from_le_bytes([table[4], table[5], table[6], table[7]]);
    let have = table.len();
    if (claimed as usize) < HEADER || u64::from(claimed) > have as u64 {
        return Err(Error::BadLength {
            claimed: u64::from(claimed),
            have,
        });
    }
    let aml = &table[..claimed as usize];
    let mut walk = Walk::new(aml, name);
    let walked = walk.terms(HEADER, aml.len(), 0, 0).is_ok();
    let Some(first) = walk.first else {
        // Nothing found: the walk answers unless it stopped, or could not
        // see everything.
        return Ok(if walked && !walk.unseen {
            Found {
                first: None,
                definitions: 0,
                how: How::Walk,
            }
        } else {
            scan::scan(aml, name)
        });
    };
    // A definition the walk stepped over before it stopped stands; the scan
    // counts the Names past the stop, and the walk the other objects before
    // it, which the scan does not count.
    let definitions = if walked {
        walk.definitions
    } else {
        let scanned = scan::scan(aml, name).definitions;
        walk.definitions.max(walk.others.saturating_add(scanned))
    };
    let how = if walk.first_under || walk.unseen || definitions > 1 {
        How::Conditional
    } else {
        How::Walk
    };
    Ok(Found {
        first: Some(first),
        definitions,
        how,
    })
}

/// The values of `name` from the first table that defines it, the DSDT then
/// each SSDT in order, and how they were found; None when that definition
/// gives no values, or no table defines it. The firmware keeps the first
/// object of a name, so a later table's Name of one an earlier table made
/// fails. Values the scan found ([`How::Scan`]) were not checked by the
/// walk, and values under a condition ([`How::Conditional`]) may not be the
/// firmware's; nor may a later table's once a table before it was not
/// walked whole, as it may define the name where the walk did not see. A
/// caller that takes only checked values takes [`How::Walk`] alone.
pub fn sleep_type(tables: &[&[u8]], name: [u8; 4]) -> Option<(Sleep, How)> {
    // Each table before was walked whole and defines nothing of the name.
    let mut sure = true;
    for found in tables.iter().filter_map(|table| find(table, name).ok()) {
        let Some((_, values)) = found.first else {
            sure &= found.how == How::Walk;
            continue;
        };
        let how = match found.how {
            How::Walk if !sure => How::Conditional,
            how => how,
        };
        return values.ok().map(|sleep| (sleep, how));
    }
    None
}

/// The walk stopped: what it met is not something it knows at this level.
struct Stop;

struct Walk<'a> {
    aml: &'a [u8],
    name: [u8; 4],
    first: Option<(usize, Result<Sleep, Refused>)>,
    definitions: u32,
    /// Of those, the objects that are not Names, which the scan does not
    /// count.
    others: u32,
    /// A condition the walk could not follow was stepped over whole, or a
    /// field list it could not read where the scope may be the root.
    unseen: bool,
    /// The terms being walked are under a condition the walk did not
    /// evaluate, a While, or in a Device or its kin or a Scope the table
    /// may skip.
    under: bool,
    /// The first definition was.
    first_under: bool,
    /// The scope being walked may be nearer the root than the walk counts:
    /// it is in a Scope of one NameSeg outside the root, which the namespace
    /// search rules may find in a scope above. So any name in it may be the
    /// root's, but one anchored there.
    loose: bool,
}

impl<'a> Walk<'a> {
    fn new(aml: &'a [u8], name: [u8; 4]) -> Self {
        Walk {
            aml,
            name,
            first: None,
            definitions: 0,
            others: 0,
            unseen: false,
            under: false,
            first_under: false,
            loose: false,
        }
    }

    fn byte(&self, at: usize) -> Result<u8, Stop> {
        self.aml.get(at).copied().ok_or(Stop)
    }

    fn saw(&mut self, at: usize, values: Result<Sleep, Refused>) {
        self.definitions = self.definitions.saturating_add(1);
        if self.first.is_none() {
            self.first = Some((at, values));
            self.first_under = self.under;
        }
    }

    /// An object at `at` of the name that is not a Name: what the name is
    /// if it came first, which only an interpreter can read.
    fn other(&mut self, at: usize) {
        self.others = self.others.saturating_add(1);
        self.saw(at, Err(Refused::NeedsInterpreter));
    }

    /// Whether `path`, defined from a scope `scope` deep, may be the name
    /// in the root: it is, or the scope is loose and it is not anchored.
    fn may_be(&self, path: Path, scope: usize) -> bool {
        path.last == Some(self.name)
            && (path.depth(Some(scope)) == Some(1) || (self.loose && !path.root))
    }

    /// The NameString at `from` of the object at `at`, not a Name, defined
    /// in a scope `scope` deep: a definition if it may be the name in the
    /// root. Returns where it ends.
    fn named(&mut self, at: usize, from: usize, scope: usize) -> Result<usize, Stop> {
        let (path, after) = name_string(self.aml, from).ok_or(Stop)?;
        if self.may_be(path, scope) {
            self.other(at);
        }
        Ok(after)
    }

    /// A Field, IndexField or BankField (`kind`) where the scope may be the
    /// root, whose opcode ends at `op`: a unit it lists of the name is a
    /// definition. One whose
    /// list the walk cannot read marks the rest unseen. Returns where it
    /// ends.
    fn units(&mut self, kind: u8, op: usize, end: usize) -> Result<usize, Stop> {
        let (body, close) = pkg_length(self.aml, op + 1, end).map_err(|_| Stop)?;
        if self.listed(kind, body, close).is_none() {
            self.unseen = true;
        }
        Ok(close)
    }

    /// The units of a field whose contents run from `body` to `close`: the
    /// region's NameString (an IndexField's index and data, a BankField's
    /// region and bank, then its value), the flags, then the field list.
    fn listed(&mut self, kind: u8, body: usize, close: usize) -> Option<()> {
        let mut at = name_string(self.aml, body)?.1;
        if kind != 0x81 {
            at = name_string(self.aml, at)?.1;
        }
        if kind == 0x87 {
            at = skip_data(self.aml, at, close).ok()?;
        }
        // FieldFlags.
        at += 1;
        while at < close {
            let (name, next) = field_element(self.aml, at, close)?;
            if name == Some(self.name) {
                self.other(at);
            }
            at = next;
        }
        (at == close).then_some(())
    }

    /// A term list from `at` to `end`, in a scope `scope` deep.
    fn terms(&mut self, mut at: usize, end: usize, depth: usize, scope: usize) -> Result<(), Stop> {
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

    /// Scope (0x10), or Device or its kin (0x5B and a second byte), at `at`:
    /// PkgLength, NameString, `fixed` bytes, then its terms, walked in the
    /// scope it names. Returns where it ends.
    ///
    /// A Device or its kin defines a name, so may be a definition; and if
    /// it repeats an object already there, the table skips its terms, which
    /// the walk cannot tell. So its terms are under a condition, and so are
    /// a Scope's unless it opens the root or a predefined scope (see
    /// [`opens_predefined`]): the table skips the terms of one whose target
    /// is missing, and one of an object that cannot hold terms (a Method)
    /// may end its load. A Scope of the name may retype it, so is a
    /// definition; and in one of a single NameSeg outside the root, which
    /// the search rules may find in a scope above, the scope is loose.
    fn enter(
        &mut self,
        at: usize,
        end: usize,
        fixed: usize,
        depth: usize,
        scope: usize,
    ) -> Result<usize, Stop> {
        let is_scope = self.byte(at)? == 0x10;
        let pkg = if is_scope { at + 1 } else { at + 2 };
        let (body, close) = pkg_length(self.aml, pkg, end).map_err(|_| Stop)?;
        let (path, after) = name_string(self.aml, body).ok_or(Stop)?;
        let inner = path.depth(Some(scope)).ok_or(Stop)?;
        let (under, loose) = (self.under, self.loose);
        if !is_scope {
            if self.may_be(path, scope) {
                self.other(at);
            }
            self.under = true;
        } else if !opens_predefined(path, scope) {
            self.under = true;
            if path.last == Some(self.name) {
                self.other(at);
            }
            self.loose |= !path.root && path.up == 0 && path.segments == 1 && scope > 0;
        }
        let walked = self.terms(after + fixed, close, depth + 1, inner);
        (self.under, self.loose) = (under, loose);
        walked.map(|()| close)
    }

    /// If, Else or While at `at`: PkgLength, a predicate (not for Else),
    /// then terms, walked in the same scope; `prior` is whether the If
    /// before an Else held. A branch the walk finds to fail is skipped
    /// whole; what it finds in one it cannot tell holds is under a
    /// condition. One whose predicate or terms the walk cannot follow is
    /// stepped over whole, nothing found in it is kept, and it is noted as
    /// unseen. Returns where it ends and, for an If, whether it held.
    fn branch(
        &mut self,
        at: usize,
        end: usize,
        depth: usize,
        scope: usize,
        prior: Option<bool>,
    ) -> Result<(usize, Option<bool>), Stop> {
        let op = self.byte(at)?;
        let (body, close) = pkg_length(self.aml, at + 1, end).map_err(|_| Stop)?;
        let (terms, truth) = match op {
            0xA1 => (Ok(body), prior.map(|held| !held)),
            _ => {
                let terms = predicate(self.aml, body, close, depth + 1);
                let truth = terms
                    .as_ref()
                    .ok()
                    .and_then(|&terms| truth(self.aml, body, terms));
                (terms, truth)
            }
        };
        let held = if op == 0xA0 { truth } else { None };
        if truth == Some(false) {
            return Ok((close, held));
        }
        let kept = (self.first, self.definitions, self.others, self.first_under);
        let outer = self.under;
        self.under = outer || truth.is_none() || op == 0xA2;
        let walked = terms.and_then(|terms| self.terms(terms, close, depth + 1, scope));
        self.under = outer;
        if walked.is_err() {
            (self.first, self.definitions, self.others, self.first_under) = kept;
            self.unseen = true;
        }
        Ok((close, held))
    }
}

/// Whether a Scope of `path`, from a scope `scope` deep, opens one the
/// namespace always has: the root, or one of [`PREDEFINED`] in it, anchored
/// or from the root.
fn opens_predefined(path: Path, scope: usize) -> bool {
    match path.last {
        None => path.root,
        Some(seg) => {
            path.up == 0
                && path.segments == 1
                && (path.root || scope == 0)
                && PREDEFINED.contains(&seg)
        }
    }
}

/// Whether the predicate from `at` to `terms` holds, when the walk can
/// tell: when it is an integer constant that holds, or fails, alike as 32
/// bits and as 64. ACPICA reads integers as 32 bits in a table of revision
/// below 2, and may take that width from the DSDT for every table, so
/// If (0x100000000) is not evaluated. The walk evaluates nothing else: a
/// name may not be the Name it looks like (a Method, a field unit or an
/// Alias may have been first, or another table's), and AML may store to it
/// as the table loads (a method that a Buffer's size calls, say).
fn truth(aml: &[u8], at: usize, terms: usize) -> Option<bool> {
    let (value, _) = integer(aml, at, terms)?;
    let holds = value != 0;
    (holds == (value & u64::from(u32::MAX) != 0)).then_some(holds)
}

/// Steps over a predicate, a TermArg of the forms firmware puts at the
/// namespace level: a constant, a name, a Local or an Arg, and LNot, LAnd,
/// LOr, LEqual, LGreater, LLess, And, Or and CondRefOf over those. A name is
/// taken for an object, not a method call with arguments; if it is one, the
/// arguments are not terms the walk knows, and the branch is stepped over.
fn predicate(aml: &[u8], at: usize, end: usize, depth: usize) -> Result<usize, Stop> {
    if depth > MAX_DEPTH {
        return Err(Stop);
    }
    let operand = |from: usize| predicate(aml, from, end, depth + 1);
    let next = match *aml.get(at).ok_or(Stop)? {
        // Local0 to Local7, Arg0 to Arg6.
        0x60..=0x6E => at + 1,
        // LNot.
        0x92 => operand(at + 1)?,
        // LAnd, LOr, LEqual, LGreater, LLess.
        0x90 | 0x91 | 0x93..=0x95 => operand(operand(at + 1)?)?,
        // And, Or: two operands and a target.
        0x7B | 0x7D => target(aml, operand(operand(at + 1)?)?)?,
        // CondRefOf: a name and a target.
        0x5B if aml.get(at + 1) == Some(&0x12) => target(aml, target(aml, at + 2)?)?,
        _ => skip_data(aml, at, end)?,
    };
    if next > end { Err(Stop) } else { Ok(next) }
}

/// Steps over a Target: the null name, a Local or an Arg, Debug, or a name.
fn target(aml: &[u8], at: usize) -> Result<usize, Stop> {
    match *aml.get(at).ok_or(Stop)? {
        0x00 | 0x60..=0x6E => Ok(at + 1),
        0x5B if aml.get(at + 1) == Some(&0x31) => Ok(at + 2),
        _ => Ok(name_string(aml, at).ok_or(Stop)?.1),
    }
}

/// One element of a field list at `at`, in a field ending at `end`: the
/// name of a NamedField (None for the others), and where it ends.
fn field_element(aml: &[u8], at: usize, end: usize) -> Option<(Option<[u8; 4]>, usize)> {
    // A width: a PkgLength that counts bits, not its own bytes.
    let width = |at: usize| Some(at + 1 + usize::from(*aml.get(at)? >> 6));
    let (name, next) = match *aml.get(at)? {
        // ReservedField: a width.
        0x00 => (None, width(at + 1)?),
        // AccessField: AccessType, AccessAttrib.
        0x01 => (None, at + 3),
        // ConnectField: a Buffer or a NameString.
        0x02 if aml.get(at + 1) == Some(&0x11) => (None, pkg_length(aml, at + 2, end).ok()?.1),
        0x02 => (None, name_string(aml, at + 1)?.1),
        // ExtendedAccessField: AccessType, ExtendedAccessAttrib, AccessLength.
        0x03 => (None, at + 4),
        // NamedField: a NameSeg and a width.
        byte if lead_char(byte) => {
            let (path, after) = name_string(aml, at)?;
            (path.last, width(after)?)
        }
        _ => return None,
    };
    (next <= end).then_some((name, next))
}

/// A PkgLength at `at`, inside an object ending at `end`: where its contents
/// start and where the object ends.
fn pkg_length(aml: &[u8], at: usize, end: usize) -> Result<(usize, usize), Refused> {
    let lead = *aml.get(at).ok_or(Refused::PastEnd)?;
    let follow = usize::from(lead >> 6);
    let length = match follow {
        0 => usize::from(lead & 0x3F),
        _ => {
            if lead & 0x30 != 0 {
                return Err(Refused::ReservedBits);
            }
            let bytes = aml.get(at + 1..at + 1 + follow).ok_or(Refused::PastEnd)?;
            let mut length = usize::from(lead & 0x0F);
            for (i, byte) in bytes.iter().enumerate() {
                length |= usize::from(*byte) << (4 + 8 * i);
            }
            length
        }
    };
    // The length counts its own bytes.
    let close = at.checked_add(length).ok_or(Refused::PastEnd)?;
    if length < 1 + follow || close > end {
        return Err(Refused::PastEnd);
    }
    Ok((at + 1 + follow, close))
}

fn lead_char(byte: u8) -> bool {
    byte.is_ascii_uppercase() || byte == b'_'
}

fn name_char(byte: u8) -> bool {
    lead_char(byte) || byte.is_ascii_digit()
}

/// A NameString: anchored at the root, or `up` scopes above the one it is
/// in; how many segments it has, and its last (None for the null name).
#[derive(Clone, Copy)]
struct Path {
    root: bool,
    up: usize,
    segments: usize,
    last: Option<[u8; 4]>,
}

impl Path {
    /// The depth of what it names from a scope `scope` deep (None when that
    /// is not known); None when it climbs past the root.
    fn depth(self, scope: Option<usize>) -> Option<usize> {
        let base = if self.root {
            0
        } else {
            scope?.checked_sub(self.up)?
        };
        base.checked_add(self.segments)
    }

    /// Whether it names `name` in the root.
    fn names_root(self, name: [u8; 4], scope: Option<usize>) -> bool {
        self.last == Some(name) && self.depth(scope) == Some(1)
    }
}

/// A NameString at `at`, and where it ends.
fn name_string(aml: &[u8], mut at: usize) -> Option<(Path, usize)> {
    let mut path = Path {
        root: false,
        up: 0,
        segments: 0,
        last: None,
    };
    match aml.get(at)? {
        b'\\' => {
            path.root = true;
            at += 1;
        }
        b'^' => {
            while aml.get(at) == Some(&b'^') {
                path.up += 1;
                at += 1;
            }
        }
        _ => {}
    }
    let count = match *aml.get(at)? {
        0x00 => return Some((path, at + 1)),
        0x2E => {
            at += 1;
            2
        }
        0x2F => {
            at += 2;
            usize::from(*aml.get(at - 1)?)
        }
        _ => 1,
    };
    for _ in 0..count {
        let segment: [u8; 4] = aml.get(at..at + 4)?.try_into().ok()?;
        if !lead_char(segment[0]) || !segment[1..].iter().all(|&b| name_char(b)) {
            return None;
        }
        path.last = Some(segment);
        at += 4;
    }
    path.segments = count;
    Some((path, at))
}

/// Skips one DataRefObject (or a constant TermArg) at `at`.
fn skip_data(aml: &[u8], at: usize, end: usize) -> Result<usize, Stop> {
    let next = match *aml.get(at).ok_or(Stop)? {
        0x00 | 0x01 | 0xFF => at + 1,
        0x0A => at + 2,
        0x0B => at + 3,
        0x0C => at + 5,
        0x0E => at + 9,
        // String: ASCII up to its NUL.
        0x0D => {
            let rest = aml.get(at + 1..end).ok_or(Stop)?;
            at + 2 + rest.iter().position(|&b| b == 0).ok_or(Stop)?
        }
        0x11..=0x13 => pkg_length(aml, at + 1, end).map_err(|_| Stop)?.1,
        // Revision.
        0x5B if aml.get(at + 1) == Some(&0x30) => at + 2,
        // A reference to another object.
        byte if lead_char(byte) || matches!(byte, b'\\' | b'^' | 0x2E | 0x2F) => {
            name_string(aml, at).ok_or(Stop)?.1
        }
        _ => return Err(Stop),
    };
    if next > end { Err(Stop) } else { Ok(next) }
}

/// One integer constant at `at`, and where it ends; None for anything else.
fn integer(aml: &[u8], at: usize, end: usize) -> Option<(u64, usize)> {
    let take = |n: usize| -> Option<u64> {
        let bytes = aml.get(at + 1..at + 1 + n).filter(|_| at + 1 + n <= end)?;
        Some(bytes.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b)))
    };
    match *aml.get(at)? {
        0x00 => Some((0, at + 1)),
        0x01 => Some((1, at + 1)),
        0xFF => Some((u64::MAX, at + 1)),
        0x0A => Some((take(1)?, at + 2)),
        0x0B => Some((take(2)?, at + 3)),
        0x0C => Some((take(4)?, at + 5)),
        0x0E => Some((take(8)?, at + 9)),
        _ => None,
    }
}

fn sleep_value(value: u64) -> Result<u8, Refused> {
    match value {
        0..=7 => Ok(value as u8),
        _ => Err(Refused::TooBig(value)),
    }
}

/// The name's value at `at`: a package whose first two elements are integer
/// constants, SLP_TYPa and SLP_TYPb. A package of one element gives both
/// from its two low bytes, as ACPICA reads it.
fn values(aml: &[u8], at: usize, end: usize) -> Result<Sleep, Refused> {
    if aml.get(at) != Some(&0x12) {
        return Err(Refused::NeedsInterpreter);
    }
    let (body, close) = pkg_length(aml, at + 1, end)?;
    let count = *aml.get(body).ok_or(Refused::PastEnd)?;
    if count == 0 || body + 1 >= close {
        return Err(Refused::Empty);
    }
    let (a, next) = integer(aml, body + 1, close).ok_or(Refused::NeedsInterpreter)?;
    if count == 1 || next >= close {
        return Ok(Sleep {
            typ_a: sleep_value(a & 0xFF)?,
            typ_b: sleep_value((a >> 8) & 0xFF)?,
        });
    }
    let (b, _) = integer(aml, next, close).ok_or(Refused::NeedsInterpreter)?;
    Ok(Sleep {
        typ_a: sleep_value(a)?,
        typ_b: sleep_value(b)?,
    })
}
