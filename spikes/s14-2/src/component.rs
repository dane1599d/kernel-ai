//! The component half of S14-2: a component (not a core module) made ahead of
//! time, loaded through `wasmtime::component`, with a host import that takes a
//! string and exports that pass strings both ways over the canonical ABI. Its
//! world, as WIT:
//!
//! ```wit
//! world spike {
//!     import log: func(msg: string);
//!     export fib: func(n: u32) -> u32;
//!     export greet: func(name: string) -> string;
//!     export boom: func();
//!     export oob: func() -> u32;
//!     export div: func(a: s32, b: s32) -> s32;
//!     export deep: func(n: u32) -> u32;
//! }
//! ```
//!
//! `greet` writes "hello, <name>", logs it through the host's `log` and
//! returns it. `boom`, `oob`, `div(1, 0)` and `deep(huge)` each trap: an
//! unreachable, a load past the memory, a division by zero, and a stack
//! overflow. Traps are checks here, not signals (`signals_based_traps(false)`).

use crate::{Kind, config};
use alloc::string::String;
use alloc::vec::Vec;
use wasmtime::component::{Component, Linker};
use wasmtime::{Engine, Store, Trap};

/// What one component load and run measured, in nanoseconds of `clock`.
#[derive(Debug, Default, Clone)]
pub struct Report {
    pub cwasm_bytes: usize,
    pub verify_ns: u64,
    pub deserialize_ns: u64,
    pub instantiate_ns: u64,
    /// `clock()` when the first call (`fib(20)`) returned.
    pub first_call_at: u64,
    pub fib: u32,
    pub greeting: String,
    /// What the component passed the host's `log`.
    pub logged: Vec<String>,
    /// Each trap export, with the trap it raised (or what went wrong).
    pub traps: Vec<(&'static str, Result<Trap, String>)>,
    /// How many trapped stores refused a call after their trap.
    pub trapped_refused: usize,
    /// `fib(20)` on a fresh store after the traps.
    pub fib_after_traps: u32,
}

/// Each trap export and the trap it must raise.
pub const TRAPS: [(&str, Trap); 4] = [
    ("boom", Trap::UnreachableCodeReached),
    ("oob", Trap::MemoryOutOfBounds),
    ("div", Trap::IntegerDivisionByZero),
    ("deep", Trap::StackOverflow),
];

/// Checks `signature` over `cwasm` against `public_key`, then loads the
/// component, calls `fib(20)` and `greet("Kai")`, then each trap export in a
/// store of its own, then `fib(20)` again in a fresh one.
pub fn run(
    kind: Kind,
    cwasm: &[u8],
    signature: &[u8],
    public_key: &[u8],
    clock: &dyn Fn() -> u64,
) -> Result<Report, String> {
    let text = |e: wasmtime::Error| alloc::format!("{e:#}");
    let mut report = Report {
        cwasm_bytes: cwasm.len(),
        ..Report::default()
    };
    let t = clock();
    crate::verify(cwasm, signature, public_key)?;
    report.verify_ns = clock() - t;

    let t = clock();
    let engine = Engine::new(&config(kind).map_err(text)?).map_err(text)?;
    // SAFETY: `cwasm` is what this crate's host tool made, and its signature
    // verified just above; deserialize trusts what it is given.
    let component = unsafe { Component::deserialize(&engine, cwasm) }.map_err(text)?;
    let mut linker = Linker::<Vec<String>>::new(&engine);
    linker
        .root()
        .func_wrap("log", |mut cx, (msg,): (String,)| {
            cx.data_mut().push(msg);
            Ok(())
        })
        .map_err(text)?;
    let pre = linker.instantiate_pre(&component).map_err(text)?;
    report.deserialize_ns = clock() - t;

    let t = clock();
    let mut store = Store::new(&engine, Vec::<String>::new());
    let instance = pre.instantiate(&mut store).map_err(text)?;
    report.instantiate_ns = clock() - t;

    let fib = instance
        .get_typed_func::<(u32,), (u32,)>(&mut store, "fib")
        .map_err(text)?;
    (report.fib,) = fib.call(&mut store, (20,)).map_err(text)?;
    report.first_call_at = clock();
    let greet = instance
        .get_typed_func::<(&str,), (String,)>(&mut store, "greet")
        .map_err(text)?;
    (report.greeting,) = greet.call(&mut store, ("Kai",)).map_err(text)?;

    report.logged = core::mem::take(store.data_mut());

    // Wasmtime 51 poisons a whole store once wasm in it traps (no wasm runs in
    // it again), so each trap gets a store of its own, and the trapped store
    // must refuse the next call.
    for (name, _) in TRAPS {
        let mut store = Store::new(&engine, Vec::<String>::new());
        let instance = pre.instantiate(&mut store).map_err(text)?;
        let raised = match name {
            "boom" => instance
                .get_typed_func::<(), ()>(&mut store, name)
                .and_then(|f| f.call(&mut store, ())),
            "oob" => instance
                .get_typed_func::<(), (u32,)>(&mut store, name)
                .and_then(|f| f.call(&mut store, ()).map(drop)),
            "div" => instance
                .get_typed_func::<(i32, i32), (i32,)>(&mut store, name)
                .and_then(|f| f.call(&mut store, (1, 0)).map(drop)),
            _ => instance
                .get_typed_func::<(u32,), (u32,)>(&mut store, name)
                .and_then(|f| f.call(&mut store, (u32::MAX,)).map(drop)),
        };
        let trap = match raised {
            Ok(()) => Err(String::from("returned")),
            Err(e) => e.downcast_ref::<Trap>().copied().ok_or_else(|| text(e)),
        };
        report.traps.push((name, trap));
        let again = instance
            .get_typed_func::<(u32,), (u32,)>(&mut store, "fib")
            .and_then(|f| f.call(&mut store, (20,)));
        let refused = match again {
            Err(e) => e.downcast_ref::<Trap>() == Some(&Trap::CannotEnterComponent),
            Ok(_) => false,
        };
        report.trapped_refused += usize::from(refused);
    }

    let mut store = Store::new(&engine, Vec::<String>::new());
    let instance = pre.instantiate(&mut store).map_err(text)?;
    let fib = instance
        .get_typed_func::<(u32,), (u32,)>(&mut store, "fib")
        .map_err(text)?;
    (report.fib_after_traps,) = fib.call(&mut store, (20,)).map_err(text)?;
    Ok(report)
}

/// Whether `report` has every answer right: what `check` returns is the
/// first wrong one.
pub fn check(report: &Report) -> Result<(), String> {
    if report.fib != 6765 || report.fib_after_traps != 6765 {
        return Err(alloc::format!(
            "fib(20) answered {} and {} after the traps",
            report.fib,
            report.fib_after_traps
        ));
    }
    if report.greeting != "hello, Kai" || report.logged != ["hello, Kai"] {
        return Err(alloc::format!(
            "greet answered {:?} and logged {:?}",
            report.greeting,
            report.logged
        ));
    }
    if report.traps.len() != TRAPS.len() || report.trapped_refused != TRAPS.len() {
        return Err(alloc::format!(
            "{} traps, {} trapped stores refused the next call",
            report.traps.len(),
            report.trapped_refused
        ));
    }
    for ((name, want), (_, got)) in TRAPS.iter().zip(&report.traps) {
        if got.as_ref() != Ok(want) {
            return Err(alloc::format!("{name} raised {got:?}, not {want:?}"));
        }
    }
    Ok(())
}

/// The component the host tool compiles, as text. `$libc` holds the memory,
/// so the host's `log` can be lowered with it before the main module is made.
pub const WAT: &str = r#"
(component
  (import "log" (func $log (param "msg" string)))
  (core module $libc
    (memory (export "memory") 2))
  (core instance $libc (instantiate $libc))
  (core func $log_lower (canon lower (func $log) (memory (core memory $libc "memory"))))
  (core instance $host (export "log" (func $log_lower)))
  (core module $m
    (import "libc" "memory" (memory 2))
    (import "host" "log" (func $log (param i32 i32)))
    (global $bump (mut i32) (i32.const 4096))
    (data (i32.const 16) "hello, ")
    (func $realloc (export "realloc")
      (param $old i32) (param $old_size i32) (param $align i32) (param $new_size i32)
      (result i32)
      (local $p i32)
      (local.set $p
        (i32.and
          (i32.add (global.get $bump) (i32.sub (local.get $align) (i32.const 1)))
          (i32.sub (i32.const 0) (local.get $align))))
      (global.set $bump (i32.add (local.get $p) (local.get $new_size)))
      (if (local.get $old)
        (then (memory.copy (local.get $p) (local.get $old) (local.get $old_size))))
      (local.get $p))
    (func (export "fib") (param $n i32) (result i32)
      (local $a i32) (local $b i32) (local $t i32)
      (local.set $b (i32.const 1))
      (block $done
        (loop $next
          (br_if $done (i32.eqz (local.get $n)))
          (local.set $t (i32.add (local.get $a) (local.get $b)))
          (local.set $a (local.get $b))
          (local.set $b (local.get $t))
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br $next)))
      (local.get $a))
    (func (export "greet") (param $ptr i32) (param $len i32) (result i32)
      (local $out i32) (local $n i32) (local $ret i32)
      (local.set $n (i32.add (i32.const 7) (local.get $len)))
      (local.set $out (call $realloc (i32.const 0) (i32.const 0) (i32.const 1) (local.get $n)))
      (memory.copy (local.get $out) (i32.const 16) (i32.const 7))
      (memory.copy (i32.add (local.get $out) (i32.const 7)) (local.get $ptr) (local.get $len))
      (call $log (local.get $out) (local.get $n))
      (local.set $ret (call $realloc (i32.const 0) (i32.const 0) (i32.const 4) (i32.const 8)))
      (i32.store (local.get $ret) (local.get $out))
      (i32.store offset=4 (local.get $ret) (local.get $n))
      (local.get $ret))
    (func (export "boom") unreachable)
    (func (export "oob") (result i32) (i32.load (i32.const 0x7ffffff0)))
    (func (export "div") (param $a i32) (param $b i32) (result i32)
      (i32.div_s (local.get $a) (local.get $b)))
    (func $deep (export "deep") (param $n i32) (result i32)
      (if (result i32) (i32.eqz (local.get $n))
        (then (i32.const 0))
        (else (i32.add (i32.const 1) (call $deep (i32.sub (local.get $n) (i32.const 1))))))))
  (core instance $i (instantiate $m
    (with "libc" (instance $libc))
    (with "host" (instance $host))))
  (func (export "fib") (param "n" u32) (result u32) (canon lift (core func $i "fib")))
  (func (export "greet") (param "name" string) (result string)
    (canon lift (core func $i "greet") (memory (core memory $libc "memory")) (realloc (core func $i "realloc"))))
  (func (export "boom") (canon lift (core func $i "boom")))
  (func (export "oob") (result u32) (canon lift (core func $i "oob")))
  (func (export "div") (param "a" s32) (param "b" s32) (result s32)
    (canon lift (core func $i "div")))
  (func (export "deep") (param "n" u32) (result u32) (canon lift (core func $i "deep"))))
"#;
