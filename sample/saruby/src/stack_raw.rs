// The VM value stack, unchecked backend (the default): raw pointers.
// Same API as stack.rs, which checks everything; docs/safe_stack.md compares the two.
//
// All the unsafe of the value stack is in this file.  Its functions are safe to call only
// under these rules, which the checked backend enforces (so: run the tests with it):
//   R1  an index into a frame is below its iseq's nlocals; into a staged area, below the
//       count given to stage(), or covered by has_room();
//   R2  a Stk / Fp is used only while its frame or staged call is live;
//   R3  sp is at or above every live slot (stage / set_sp / enter keep it so): staging never
//       overwrites one and live() covers them all;
//   R4  nothing writes the slots with_args lends to a cfunc while it runs (they are below sp).
pub use crate::slots::*;
use crate::value::*;
use crate::vm::{raise_stack_overflow, Ctx, Esc};
use std::ops::{Index, Range};

/// A position in a stack (a frame base, a staged call).
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Stk(*const Slot);
pub type Fp = Stk;
pub type FpHead = Stk;
/// An allocated stack.
#[derive(Clone, Copy)]
pub struct Stack(&'static [Slot]);
/// Ctx.sp: the first free slot.
pub type Sp = *const Slot;
/// Ctx.stk: the stack's bounds; `end` is SLACK slots below the real end.
#[derive(Clone, Copy)]
pub struct StackRef { end: *const Slot, base: *const Slot, all: &'static [Slot] }
pub const NO_SP: Sp = std::ptr::null();
pub const NO_STACK: StackRef = StackRef { end: std::ptr::null(), base: std::ptr::null(), all: &[] };

/// Staging is not checked; frame entries are, and leave this much room for it.
const SLACK: usize = 64;

impl Index<usize> for Stk {
    type Output = Slot;
    #[inline(always)]
    fn index(&self, i: usize) -> &Slot { unsafe { &*self.0.add(i) } }
}
impl Index<Range<usize>> for Stk {
    type Output = [Slot];
    #[inline(always)]
    fn index(&self, r: Range<usize>) -> &[Slot] {
        unsafe { std::slice::from_raw_parts(self.0.add(r.start), r.end.saturating_sub(r.start)) }
    }
}

pub fn stack_new(n: usize) -> Stack { Stack(slots_new(n)) }
pub fn stack_new_at(n: usize, at: usize) -> Stack { Stack(slots_at(slots_new(n), at)) }
pub fn stack_release(s: Stack) { slots_release(s.0) }

/// The position n slots above `st` (the slots below it stay the caller's: a value kept under a call's frame).
#[inline(always)]
pub fn skip(st: Stk, n: usize) -> Stk { Stk(st.0.wrapping_add(n)) }

#[inline(always)]
pub fn head(st: Stk) -> FpHead { st }

#[inline(always)]
pub fn slot(fp: Fp, i: u32) -> &'static Slot { unsafe { &*fp.0.add(i as usize) } }

#[inline(always)]
pub fn frame(_c: &mut Ctx, st: Stk) -> Result<Fp, Esc> { Ok(st) }

impl Ctx {
    pub fn attach_stack(&mut self, s: Stack) {
        let base = s.0.as_ptr();
        self.sp = base;
        self.stk = StackRef { end: base.wrapping_add(s.0.len().saturating_sub(SLACK)), base, all: s.0 };
    }
    pub fn bottom(&self) -> Stk { Stk(self.stk.base) }
    #[inline(always)]
    pub fn top(&self) -> Stk { Stk(self.sp) }
    /// The number of slots below sp.
    fn used(&self) -> usize { (self.sp as usize).wrapping_sub(self.stk.base as usize) / std::mem::size_of::<Slot>() }
    pub fn live(&self) -> &'static [Slot] { &self.stk.all[..self.used().min(self.stk.all.len())] }
    /// Reset the slots above sp to `fill` / nil (at a collection: docs/gc_moving.md 12.2).
    pub fn clear_free(&self, fill: Value) { crate::fiber_os::slots_clear(self.stk.all, self.used(), fill) }
    #[inline(always)]
    pub fn set_sp(&mut self, st: Stk, n: usize) {
        self.sp = st.0.wrapping_add(n);
        #[cfg(feature = "gc_check")] crate::gc::check_park(self);
    }
    #[cfg(feature = "gc_check")]
    pub fn stack_id(&self) -> usize { self.stk.base as usize }
    #[cfg(feature = "gc_check")]
    pub fn top_addr(&self) -> usize { self.sp as usize }
    #[inline(always)]
    pub fn has_room(&self, n: usize) -> bool { self.sp.wrapping_add(n) < self.stk.end }
    #[inline(always)]
    pub fn sp_mark(&self) -> Sp { self.sp }
    #[inline(always)]
    pub fn sp_reset(&mut self, m: Sp) {
        self.sp = m;
        #[cfg(feature = "gc_check")] crate::gc::check_park(self);
    }
}

#[inline(always)]
pub fn stage(c: &mut Ctx, n: usize) -> Result<Stk, Esc> {
    let b = c.sp;
    c.sp = b.wrapping_add(n);
    Ok(Stk(b))
}

#[inline(always)]
pub fn stage_low(c: &mut Ctx, n: usize) -> Option<Stk> { stage(c, n).ok() }

#[inline(always)]
pub fn at_entry(_c: &mut Ctx, _st: Stk, _argc: usize) {}

/// Method entry: the overflow check, and sp goes above the frame's n slots.
#[inline(always)]
pub fn enter(c: &mut Ctx, fp: Fp, n: u32, _nparams: u32) -> Result<(), Esc> {
    let top = fp.0.wrapping_add(n as usize);
    if top.wrapping_add(16) >= c.stk.end { return Err(raise_stack_overflow(c)); }
    c.sp = top;
    Ok(())
}

/// Block entry: the same, from the frame's base.
#[inline(always)]
pub fn enter_base(c: &mut Ctx, fp: Fp, n: u32) -> Result<(), Esc> { enter(c, fp, n, 0) }

#[inline(always)]
fn fence() { std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst); }
#[inline(always)]
pub fn put(st: Stk, at: usize, vals: &[Value]) {
    let d = &st[at..at + vals.len()];
    match vals.len() {
        0 => {}
        1 => d[0].set(vals[0]),
        2 => { let a = vals[0]; fence(); d[0].set(a); d[1].set(vals[1]); }
        3 => { let a = vals[0]; fence(); let b = vals[1]; fence(); d[0].set(a); d[1].set(b); d[2].set(vals[2]); }
        _ => put_many(d, vals),
    }
}
#[inline(never)]
fn put_many(d: &[Slot], vals: &[Value]) {
    for (s, v) in d.iter().zip(vals) { s.set(*v); }
}

#[inline(always)]
pub fn nil_fill(st: Stk, from: usize, to: usize) {
    let mut i = from;
    while i < to { st[i].set(NIL); i += 1; }
}

/// The staged arguments themselves (Cell<Value> has the layout of Value).
#[inline(always)]
pub fn with_args<R>(st: Stk, argc: usize, f: impl FnOnce(&[Value]) -> R) -> R {
    f(unsafe { std::slice::from_raw_parts(st.0.add(2) as *const Value, argc) })
}
