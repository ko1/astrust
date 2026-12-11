// Array core API on the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
// Methods are in builtins/array_methods.rs.
#![forbid(unsafe_code)]
pub use crate::heap::{obj_clear_flags, obj_flags, obj_klass, obj_set_flags, obj_set_klass};
// the legacy accessors, for the modules not converted yet
pub use crate::object::*;
pub use imp::*;

// a module of its own: `no_legacy` must not meet the re-export above
mod imp {
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::heap::obj_flags;
use crate::avec::AVec;
use crate::object::*;
use crate::value::*;
use crate::vm::*;

impl Ctx {
    #[inline]
    pub fn ary_new(&mut self) -> Value { let k = self.vm().c_array.get(); self.alloc_with(k, move || Body::Array(AVec::new())) }
    #[inline]
    pub fn ary_new_capa(&mut self, n: usize) -> Value {
        self.malloc_increase(n * 8);
        let k = self.vm().c_array.get();
        self.alloc_with(k, move || Body::Array(AVec::with_capacity(n)))
    }
    /// Sound for any slice: every backend's `alloc` runs make() (which reads `v`) before any collection, then
    /// passes the built object as the pending root (runtime/gc/*.rs, mod.rs alloc_slow); malloc_increase only sets a flag.
    #[inline]
    pub fn ary_new_from(&mut self, v: &[Value]) -> Value {
        self.malloc_increase(v.len() * 8);
        let k = self.vm().c_array.get();
        self.alloc_with(k, move || Body::Array(AVec::from_slice(v)))
    }
    /// An Array of the first n (<= avec::INLINE) of `w`.
    #[inline(always)]
    pub fn ary_new_small(&mut self, n: usize, w: [Value; crate::avec::INLINE]) -> Value {
        let k = self.vm().c_array.get();
        self.alloc_with(k, move || Body::Array(AVec::small(n, w)))
    }
    /// An Array of the values of stack slots (which keep them rooted meanwhile).
    #[inline]
    pub fn ary_from_slots(&mut self, s: &[crate::slots::Slot]) -> Value {
        if s.len() > crate::avec::INLINE { return self.ary_from_vec(s.iter().map(|x| x.get()).collect()); }
        let k = self.vm().c_array.get();
        self.alloc_with(k, || Body::Array(AVec::from_slots(s)))
    }
    /// The Vec becomes the Array's payload; its Values are roots during the allocation.
    #[inline]
    pub fn ary_from_vec(&mut self, v: Vec<Value>) -> Value {
        self.malloc_increase(v.len() * 8);
        let k = self.vm().c_array.get();
        if v.len() <= crate::avec::INLINE { return self.alloc_with(k, || Body::Array(AVec::from_slice(&v))); }
        // empty first, then the Vec stored field by field: moving a ready Body::Array into the slot
        // is compiled as an unaligned copy from the stack that stalls on its own stores.  Meanwhile
        // the Vec waits in a root (it was unrooted: t/hand matchdata_index_range_1125 under stress).
        let pending = &self.vm().pending_vals;
        let prev = std::mem::replace(&mut *pending.borrow_mut(), v);
        let a = self.alloc_with(k, || Body::Array(AVec::new()));
        let v = std::mem::replace(&mut *pending.borrow_mut(), prev);
        std::mem::forget(std::mem::replace(self.ary_mut(a), AVec::Heap(v)));
        a
    }
    /// A new Array of elements st..e of `slf` (st <= e <= its length).  The result is allocated first and the
    /// elements copied after, so `slf` (a root) is read once no GC point is left.
    #[inline]
    pub fn ary_sub(&mut self, slf: impl crate::args::Rooted, st: usize, e: usize) -> Value {
        let a = if e - st <= crate::avec::INLINE { self.ary_new() } else { self.ary_new_capa(e - st) };
        let s = slf.v(self);
        let (d, o) = self.ary_mut_and(a);
        if let Some(src) = o.ary(s) { d.extend_from_slice(&src[st..e]); }
        a
    }
    #[inline(always)]
    pub fn ary_push(&mut self, a: Value, v: Value) {
        crate::gc::live(a, "ary_push: the Array"); crate::gc::live(v, "ary_push: the element");
        if !self.ary_mut_for(a, v).try_push(v) { self.ary_push_grow(a, v); }
    }
    #[inline(never)]
    fn ary_push_grow(&mut self, a: Value, v: Value) {
        let x = self.ary_mut(a);
        let grow = if x.len() == x.capacity() { x.len() * 8 + 32 } else { 0 };
        x.push(v);
        if grow != 0 { self.malloc_increase(grow); }
    }
    #[inline]
    pub fn ary_len(&self, a: Value) -> usize { self.ary(a).len() }
    /// Element i, nil beyond the end.
    #[inline]
    pub fn ary_get(&self, a: Value, i: usize) -> Value { self.ary(a).get(i).copied().unwrap_or(NIL) }
    /// Append the elements of `src` to `dst`; they may be the same Array.
    pub fn ary_concat(&mut self, dst: Value, src: Value) {
        let (d, others) = self.ary_mut_and(dst);
        match others.ary(src) { Some(s) => d.extend_from_slice(s), None => d.extend_from_within(..) }
    }
    /// Array `v` for writing; FrozenError when frozen.
    #[inline]
    pub fn ary_modify(&mut self, v: Value) -> Result<&mut AVec, Esc> {
        if obj_flags(v) & FL_FROZEN != 0 { return Err(raise_frozen(self, v)); }
        Ok(self.ary_mut(v))
    }
}

/// Implicit conversion to Array (to_ary); None when not convertible.
pub fn check_array(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if is_array(v) { return Ok(Some(v)); }
    if crate::rt::conv_target(v) { return c.park(2, |c, p| { p.set(0, v); check_array_slow(c, &p, false) }); }
    Ok(None)
}
/// p0: v; p1: the #to_ary answer (the messages read both after the calls).
fn check_array_slow(c: &mut Ctx, p: &crate::gc::Park<'_>, strict: bool) -> Result<Option<Value>, Esc> {
    // rb_check_funcall: a method_missing that answers to_ary counts (looked at once one is defined)
    let r = if crate::string::mm_redef() {
        let Some(r) = crate::string::check_funcall(c, p.get(0), crate::symbol::s::to_ary)? else { return Ok(None) };
        r
    } else if respond_to(c, p.get(0), crate::symbol::s::to_ary, true) {
        funcall(c, p.get(0), crate::symbol::s::to_ary, &[], std::ptr::null())?
    } else { return Ok(None) };
    if is_array(r) { return Ok(Some(r)); }
    // rb_convert_type (strict) rejects a nil answer; rb_check_array_type takes it as "not convertible"
    if r == NIL && !strict { return Ok(None); }
    p.set(1, r);
    let k = real_class_of(c, p.get(0));
    let cls = class_path(c, k);
    let k2 = real_class_of(c, p.get(1));
    let cls2 = if r == NIL { "nil".to_string() } else { class_path(c, k2) };
    type_err(c, format!("can't convert {} into Array ({}#to_ary gives {})", cls, cls, cls2))
}
pub fn expect_array(c: &mut Ctx, v: Value) -> RV {
    if is_array(v) { return Ok(v); }
    // v in a slot: #to_ary may collect, and the message reads v afterwards
    c.park(1, |c, p| {
        p.set(0, v);
        let r = if crate::rt::conv_target(p.get(0)) { check_array_slow(c, &p, true)? } else { None };
        match r {
            Some(a) => Ok(a),
            None => { let n = crate::builtins::kernel::class_name_for_err(c, p.get(0)); type_err(c, format!("no implicit conversion of {} into Array", n)) }
        }
    })
}
}
