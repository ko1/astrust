// The builtin ABI for a moving collector: docs/gc_moving_1c.md (koruby's korb_ref / korb_slice in Rust form),
// how to convert a file: docs/gc_moving_1c_recipe.md.
//
// A converted builtin (`cfa!`) gets its receiver and arguments as `Args`: the staged slots, never copies.
// A value read from a root is a `Local`, which borrows the context: using it after a `&mut Ctx` call (every GC
// point is one) is a borrow error.
#![forbid(unsafe_code)]
use crate::slots::Slot;
use crate::value::*;
use crate::vm::{Ctx, RV};
use std::marker::PhantomData;

/// A value read from a root now.  Dead at the next `&mut Ctx` call.
#[derive(Clone, Copy)]
pub struct Local<'c>(Value, PhantomData<&'c Ctx>);
impl Local<'_> {
    /// The raw value: for an argument position only (tools/heap_audit.rb rejects a `let` of it).
    #[inline(always)] pub fn v(self) -> Value { self.0 }
}

/// A place the collector keeps current (koruby's korb_ref).
pub trait Rooted: Copy {
    /// The value now, raw: for an argument position only.
    fn v(self, c: &Ctx) -> Value;
    /// The value now, where the context is mutably borrowed by a payload reference (`let v = c.ary_mut(x); v.push(y.raw())`):
    /// no GC point can run while that borrow lives.  For an argument position only, like `v`.
    #[inline(always)] fn raw(self) -> Value where Self: RawRead { RawRead::raw_read(self) }
    /// The value now, usable until the next `&mut Ctx` call.
    #[inline(always)] fn read(self, c: &Ctx) -> Local<'_> { Local(self.v(c), PhantomData) }
}
impl Rooted for &Slot { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.get() } }
/// A root that can be read without the context (Rooted::raw).
pub trait RawRead { fn raw_read(self) -> Value; }
impl RawRead for &Slot { #[inline(always)] fn raw_read(self) -> Value { self.get() } }
impl RawRead for Arg<'_> { #[inline(always)] fn raw_read(self) -> Value { self.0.get() } }

/// A Value that cannot move: an immediate, or an object of the non-moving space (a class).
#[derive(Clone, Copy)]
pub struct Fixed(Value);
impl Fixed {
    #[inline(always)] pub fn imm(v: Value) -> Fixed { debug_assert!(!v.is_heap()); Fixed(v) }
    /// A class or module (non-moving space).  Under gc_check: panics unless `v` is an immediate or a class / module in the fixed space.
    #[inline(always)] pub fn class(v: Value) -> Fixed {
        #[cfg(feature = "gc_check")] check_class(v);
        Fixed(v)
    }
}
#[cfg(feature = "gc_check")]
#[cold] #[inline(never)]
fn check_class(v: Value) {
    if !v.is_heap() { return; }
    assert!(crate::heap::is_class_or_module(v), "Fixed::class: {:#x} is a heap object that is not a class or module", v.raw());
    assert!(crate::gc::is_fixed(v), "Fixed::class: {:#x} is a class that is not in the non-moving space", v.raw());
}
impl Fixed { /// The value, for a binding the audit reads as safe (no context needed: it cannot move).
    #[inline(always)] pub fn get(self) -> Value { self.0 } }
impl Rooted for Fixed { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.0 } }

/// One staged slot of a call: the receiver or an argument.
#[derive(Clone, Copy)]
pub struct Arg<'s>(&'s Slot);
impl Rooted for Arg<'_> { #[inline(always)] fn v(self, _: &Ctx) -> Value { self.0.get() } }

/// The receiver and the positional arguments of a builtin's activation (koruby's self ref + korb_slice).
#[derive(Clone, Copy)]
pub struct Args<'s> { recv: &'s Slot, rest: &'s [Slot] }   // wb-audit: a view of stack slots, only ever a call's argument (CBlockFn's), never a field
impl<'s> Args<'s> {
    /// The call glue's (cfa!'s entries', the VM's Cfunc block call, run_each's integer-range loop): no other builtin makes one.
    #[doc(hidden)] #[inline(always)] pub fn of_slots(recv: &'s Slot, rest: &'s [Slot]) -> Args<'s> { Args { recv, rest } }
    #[inline(always)] pub fn recv(self) -> Arg<'s> { Arg(self.recv) }
    /// The receiver's slot, for a helper that takes a root.
    #[inline(always)] pub fn recv_slot(self) -> &'s Slot { self.recv }
    /// Argument i (panics when absent, as `a[i]` did: for fixed-arity builtins).
    #[inline(always)] pub fn arg(self, i: usize) -> Arg<'s> { Arg(&self.rest[i]) }
    #[inline(always)] pub fn get(self, i: usize) -> Option<Arg<'s>> { self.rest.get(i).map(Arg) }
    #[inline(always)] pub fn len(self) -> usize { self.rest.len() }
    #[inline(always)] pub fn is_empty(self) -> bool { self.rest.is_empty() }
    /// The arguments from `i` on (with the same receiver).
    #[inline(always)] pub fn from(self, i: usize) -> Args<'s> { Args { recv: self.recv, rest: &self.rest[i.min(self.rest.len())..] } }
    /// The first `n` arguments.
    #[inline(always)] pub fn first_n(self, n: usize) -> Args<'s> { Args { recv: self.recv, rest: &self.rest[..n.min(self.rest.len())] } }
    /// The argument slots, for a helper that takes a run of roots.
    #[inline(always)] pub fn slots(self) -> &'s [Slot] { self.rest }
    /// The arguments' values now (`&a.vals(c)` is a `&[Value]`): for passing on at once to a callee that takes
    /// `&[Value]` and stages or only inspects them (funcall, yield, enum_for, an unconverted helper).  Up to 8 on the
    /// machine stack.  Not to be kept across a GC point (docs/gc_moving.md 2.4).
    #[inline] pub fn vals(self, _: &Ctx) -> ArgVals {
        let n = self.rest.len();
        if n <= 8 { let mut a = [NIL; 8]; for (d, s) in a.iter_mut().zip(self.rest) { *d = s.get(); } ArgVals { inl: a, n, heap: Vec::new(), #[cfg(feature = "gc_check")] epoch: 0 } }
        else { ArgVals { inl: [NIL; 8], n, heap: self.rest.iter().map(crate::slots::Slot::get).collect(), #[cfg(feature = "gc_check")] epoch: crate::gc::collections() } }
    }
    /// A Cfunc block's by-value shim: its data (the receiver slot) and arguments as `Value`s, for a body not yet
    /// converted to slots.  Not to be kept across a GC point (docs/gc_moving.md 2.4).
    #[inline] pub fn with_vals<R>(self, c: &mut Ctx, f: impl FnOnce(&mut Ctx, Value, &[Value]) -> R) -> R {
        // 0-3 arguments on the machine stack, no ArgVals / Vec / memcpy
        let d = self.recv.get();
        match self.rest {
            [] => f(c, d, &[]),
            [a] => f(c, d, &[a.get()]),
            [a, b] => f(c, d, &[a.get(), b.get()]),
            [a, b, e] => f(c, d, &[a.get(), b.get(), e.get()]),
            _ => { let v = self.vals(c); f(c, d, &v) }
        }
    }
    /// The positional arguments and the keyword Hash's slot, when this call was given keywords (vm::kw_split on
    /// slots): the Hash stays rooted in its slot.
    #[inline] pub fn kw_split(self, c: &Ctx) -> (Args<'s>, Option<Arg<'s>>) {
        match self.rest.last() {
            Some(l) if crate::vm::kw_given(c) && crate::heap::is_hash(l.get()) => (self.first_n(self.rest.len() - 1), Some(Arg(l))),
            _ => (self, None),
        }
    }
    /// The keyword Hash's slot, if this call was given keywords (vm::kw_arg on slots).
    #[inline] pub fn kw(self, c: &Ctx) -> Option<Arg<'s>> { self.kw_split(c).1 }
    /// check_argc on the number of arguments.
    #[inline] pub fn check_argc(self, c: &mut Ctx, min: usize, max: usize) -> Result<(), crate::vm::Esc> {
        if self.rest.len() < min || self.rest.len() > max { return crate::vm::argc_err(c, self.rest.len(), min as i32, max as i32); }
        Ok(())
    }
}

/// A transient copy of a call's argument values (Args::vals).
/// More than 8 arguments live in an unscanned Vec: a collection after the copy leaves them stale (moving backends),
/// so under gc_check a read after one panics.  The inline (<= 8) copy has the same contract but is not checked.
pub struct ArgVals { inl: [Value; 8], n: usize, heap: Vec<Value>, #[cfg(feature = "gc_check")] epoch: usize }
impl std::ops::Deref for ArgVals {
    type Target = [Value];
    #[inline(always)] fn deref(&self) -> &[Value] {
        if self.n <= 8 { return &self.inl[..self.n]; }
        #[cfg(feature = "gc_check")]
        assert!(self.epoch == crate::gc::collections(), "ArgVals: {} arguments read after a collection (copied before it)", self.n);
        &self.heap
    }
}

/// A builtin's entry (the slots convention).
pub type CFuncS = crate::vm::CFunc;

/// A call's inputs staged in slots of their own (for Rust callers that hold only Values), released when the body returns.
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

/// Calls a builtin from Rust code that holds only Values: the inputs staged in slots of their own, released when it returns.
#[inline(always)]
pub fn call_cfunc(c: &mut Ctx, f: crate::vm::CFunc, recv: Value, a: &[Value], blk: crate::vm::Blk) -> RV {
    enter_v(c, recv, a, |c, recv, rest| f(c, recv, rest, blk))
}

/// A converted builtin.  `$name` is its entry (what is registered); `$name::slots` is the same function by path.  The body
/// sees only `Args`.  (A constant and a module of the same name: the namespaces differ.)
#[macro_export]
macro_rules! cfa { ($(#[$m:meta])* $name:ident, |$c:ident, $a:ident, $b:ident| $body:expr) => {
    #[allow(non_snake_case)]
    pub mod $name {
        #[allow(unused_imports)] use super::*;
        $(#[$m])* #[allow(unused_variables, unused_braces)]
        pub fn slots($c: &mut Ctx, recv: &$crate::slots::Slot, rest: &[$crate::slots::Slot], $b: Blk) -> RV {
            let $a = $crate::args::Args::of_slots(recv, rest);
            $body
        }
        /// For Rust code that holds only Values (not an entry: nothing registers it).
        #[allow(dead_code)]
        pub fn call($c: &mut Ctx, slf: Value, a: &[Value], blk: Blk) -> RV { $crate::args::call_cfunc($c, slots, slf, a, blk) }
    }
    #[allow(non_upper_case_globals)]
    pub const $name: $crate::vm::CFunc = $name::slots;
}; }
