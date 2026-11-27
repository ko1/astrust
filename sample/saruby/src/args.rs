// The builtin ABI for a moving collector: docs/gc_moving_1c.md (koruby's korb_ref / korb_slice in Rust form).
//
// A converted builtin (`cfa!`) gets its receiver and arguments as `Args`: the staged slots, never copies.
// A value read from a root is a `Local`, which borrows the context: using it after a `&mut Ctx` call (every GC
// point is one) is a borrow error.
//
// SLOT_ARGS (feature `slot_args`, implied by `precise`): `Args` is the staged slots and the call cache calls the
// slots entry.  Without it (the fallback representation, section 5.6): `Args` is the by-value parameters.
#![forbid(unsafe_code)]
use crate::slots::Slot;
use crate::value::*;
use crate::vm::{Ctx, RV};
use std::marker::PhantomData;

pub const SLOT_ARGS: bool = cfg!(any(feature = "precise", feature = "slot_args"));

/// A value read from a root now.  Dead at the next `&mut Ctx` call.
#[derive(Clone, Copy)]
pub struct Local<'c>(Value, PhantomData<&'c Ctx>);
impl Local<'_> {
    /// The raw value: for an argument position only (a `let` of it is what tools/heap_audit.rb counts).
    #[inline(always)] pub fn v(self) -> Value { self.0 }
}

/// A place the collector keeps current (koruby's korb_ref).
pub trait Rooted: Copy {
    /// The value now, raw: for an argument position only.
    fn v(self, c: &Ctx) -> Value;
    /// The value now, usable until the next `&mut Ctx` call.
    #[inline(always)] fn read(self, c: &Ctx) -> Local<'_> { Local(self.v(c), PhantomData) }
}
impl Rooted for &Slot { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.get() } }

/// A Value that cannot move: an immediate, or an object of the non-moving space (a class).
#[derive(Clone, Copy)]
pub struct Fixed(Value);
impl Fixed {
    #[inline(always)] pub fn imm(v: Value) -> Fixed { debug_assert!(!v.is_heap()); Fixed(v) }
    /// A class or module (non-moving space).  Not checked yet: the gc_check assertion comes with the first user.
    #[inline(always)] pub fn class(v: Value) -> Fixed { Fixed(v) }
}
impl Rooted for Fixed { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.0 } }

/// One staged slot of a call: the receiver or an argument.
#[cfg(any(feature = "precise", feature = "slot_args"))]
#[derive(Clone, Copy)]
pub struct Arg<'s>(&'s Slot);
#[cfg(any(feature = "precise", feature = "slot_args"))]
impl Rooted for Arg<'_> { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.0.get() } }
#[cfg(not(any(feature = "precise", feature = "slot_args")))]
#[derive(Clone, Copy)]
pub struct Arg<'s>(Value, PhantomData<&'s Slot>);
#[cfg(not(any(feature = "precise", feature = "slot_args")))]
impl Rooted for Arg<'_> { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.0 } }

/// The receiver and the positional arguments of a builtin's activation (koruby's self ref + korb_slice).
#[cfg(any(feature = "precise", feature = "slot_args"))]
#[derive(Clone, Copy)]
pub struct Args<'s> { recv: &'s Slot, rest: &'s [Slot] }
#[cfg(not(any(feature = "precise", feature = "slot_args")))]
#[derive(Clone, Copy)]
pub struct Args<'s> { recv: Value, rest: &'s [Value] }

#[cfg(any(feature = "precise", feature = "slot_args"))]
impl<'s> Args<'s> {
    /// The call glue's (cfa!'s entries'): no builtin makes one.
    #[doc(hidden)] #[inline(always)] pub fn of_slots(recv: &'s Slot, rest: &'s [Slot]) -> Args<'s> { Args { recv, rest } }
    #[inline(always)] pub fn recv(self) -> Arg<'s> { Arg(self.recv) }
    #[inline(always)] pub fn arg(self, i: usize) -> Arg<'s> { Arg(&self.rest[i]) }
    #[inline(always)] pub fn get(self, i: usize) -> Option<Arg<'s>> { self.rest.get(i).map(Arg) }
}
#[cfg(not(any(feature = "precise", feature = "slot_args")))]
impl<'s> Args<'s> {
    #[doc(hidden)] #[inline(always)] pub fn of_values(recv: Value, rest: &'s [Value]) -> Args<'s> { Args { recv, rest } }
    #[inline(always)] pub fn recv(self) -> Arg<'s> { Arg(self.recv, PhantomData) }
    #[inline(always)] pub fn arg(self, i: usize) -> Arg<'s> { Arg(self.rest[i], PhantomData) }
    #[inline(always)] pub fn get(self, i: usize) -> Option<Arg<'s>> { self.rest.get(i).map(|&v| Arg(v, PhantomData)) }
}
impl Args<'_> {
    #[inline(always)] pub fn len(self) -> usize { self.rest.len() }
    #[inline(always)] pub fn is_empty(self) -> bool { self.rest.is_empty() }
}

/// A slots entry: `(c, receiver slot, argument slots, block)`.
pub type CFuncS = for<'a> fn(&mut Ctx, &'a Slot, &'a [Slot], crate::vm::Blk<'a>) -> RV;

/// The by-value entry of a converted builtin under SLOT_ARGS: its inputs staged in slots of its own (for callers
/// that hold only Values: direct Rust calls, invoke_cfunc), released when the body returns.
#[cfg(any(feature = "precise", feature = "slot_args"))]
#[inline(always)]
pub fn enter_v(c: &mut Ctx, recv: Value, a: &[Value], f: impl FnOnce(&mut Ctx, &Slot, &[Slot]) -> RV) -> RV {
    c.park(1 + a.len(), |c, p| {
        p.set(0, recv);
        for (i, &x) in a.iter().enumerate() { p.set(1 + i, x); }
        let s = p.slots(1 + a.len());
        f(c, &s[0], &s[1..])
    })
}

/// `f` with `v` in a slot (koruby's value-taking `foo` over `foo_ref`): for a caller that holds only a Value.
#[inline(always)]
pub fn rooted<R>(c: &mut Ctx, v: Value, f: impl FnOnce(&mut Ctx, &Slot) -> Result<R, crate::vm::Esc>) -> Result<R, crate::vm::Esc> {
    c.park(1, |c, p| { p.set(0, v); f(c, p.slot(0)) })
}

// The slots entries of the converted builtins, by index (a call cache keeps the index in `bi`), and the by-value
// entry each belongs to.  Filled at boot by cfa_pairs!; read without a lock at each call.
#[cfg(any(feature = "precise", feature = "slot_args"))]
const MAX_SLOT_FNS: usize = 4096;
#[cfg(any(feature = "precise", feature = "slot_args"))]
static SLOT_FNS: [std::sync::OnceLock<CFuncS>; MAX_SLOT_FNS] = [const { std::sync::OnceLock::new() }; MAX_SLOT_FNS];
#[cfg(any(feature = "precise", feature = "slot_args"))]
static BY_VALUE: std::sync::RwLock<Vec<usize>> = std::sync::RwLock::new(Vec::new());
#[cfg(any(feature = "precise", feature = "slot_args"))]
pub fn pair(v: crate::vm::CFunc, s: CFuncS) {
    let mut t = BY_VALUE.write().unwrap();
    if t.contains(&(v as usize)) { return; }
    assert!(t.len() < MAX_SLOT_FNS, "args.rs: raise MAX_SLOT_FNS");
    let _ = SLOT_FNS[t.len()].set(s);
    t.push(v as usize);
}
/// The index of the slots entry of the builtin whose by-value entry is `v`.
#[cfg(any(feature = "precise", feature = "slot_args"))]
pub fn slot_index(v: crate::vm::CFunc) -> Option<u32> { BY_VALUE.read().unwrap().iter().position(|&p| p == v as usize).map(|i| i as u32) }
#[cfg(any(feature = "precise", feature = "slot_args"))]
#[inline(always)]
pub fn slot_fn(i: u32) -> Option<CFuncS> { SLOT_FNS.get(i as usize)?.get().copied() }

/// A converted builtin: `$name` is its by-value entry (what is registered and what Rust callers call), `$sname` its
/// slots entry (SLOT_ARGS only; what a call cache calls).  The body sees only `Args`.
#[macro_export]
macro_rules! cfa { ($(#[$m:meta])* $name:ident, $sname:ident, |$c:ident, $a:ident, $b:ident| $body:expr) => {
    #[cfg(any(feature = "precise", feature = "slot_args"))]
    $(#[$m])* #[allow(unused_variables)]
    pub fn $sname($c: &mut Ctx, recv: &$crate::slots::Slot, rest: &[$crate::slots::Slot], $b: Blk) -> RV {
        let $a = $crate::args::Args::of_slots(recv, rest);
        $body
    }
    #[cfg(any(feature = "precise", feature = "slot_args"))]
    pub fn $name(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk) -> RV {
        $crate::args::enter_v(c, slf, a, |c, recv, rest| $sname(c, recv, rest, blk))
    }
    #[cfg(not(any(feature = "precise", feature = "slot_args")))]
    $(#[$m])* #[allow(unused_variables)]
    pub fn $name($c: &mut Ctx, slf: Value, a: &[Value], $b: Blk) -> RV {
        let $a = $crate::args::Args::of_values(slf, a);
        $body
    }
}; }

/// At boot: the (by-value, slots) entries of a file's converted builtins.
#[macro_export]
macro_rules! cfa_pairs { ($($name:ident / $sname:ident),* $(,)?) => {
    #[cfg(any(feature = "precise", feature = "slot_args"))]
    { $($crate::args::pair($name, $sname);)* }
}; }
