// Enumerator / Enumerator::Yielder / ArithmeticSequence; Enumerator::Lazy's own methods are in lazy.rs.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::args::Rooted;
use crate::array::*;
use crate::builtins::kernel::*;
use crate::symbol::{intern, s, sym_str};
use crate::value::*;
use crate::vm::*;
use crate::cfa;

#[derive(Clone, Copy)]
pub struct REnum {
    pub recv: Value, pub mid: Sym, pub args: Value, pub size: Value, pub gen: Value,
    pub buf: Value, pub pos: usize, pub fiber: Value,
    pub arith: Option<(Value, Value, Value, bool)>,
    pub lz: u8,       // LZ_* (lazy.rs)
    pub kw: bool,     // the last of args was given as keywords
    pub procs: Value, // a chained Lazy: its stage entries (lazy.rs); recv is the root Lazy
    pub look: Value,  // #peek's lookahead (UNDEF: none)
    pub feed: Value,  // #feed's value (UNDEF: none)
    pub stop: Value,  // the StopIteration of a finished #next iteration (nil: none)
    pub init: bool,   // initialized (allocate leaves it false)
}
impl RData for REnum {
    fn visit(&mut self, m: &mut crate::gc::Visitor) {
        m.visit(&mut self.recv); m.visit(&mut self.args); m.visit(&mut self.size); m.visit(&mut self.gen); m.visit(&mut self.buf); m.visit(&mut self.fiber); m.visit(&mut self.procs);
        m.visit(&mut self.look); m.visit(&mut self.feed); m.visit(&mut self.stop);
        if let Some((a, b, c, _)) = &mut self.arith { m.visit(a); m.visit(b); m.visit(c); }
    }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
pub struct RYielder { pub blk: Value }
impl RData for RYielder {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.blk); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

/// The state of Enumerator `v`, copied out (every field is Copy): nothing is borrowed across the calls that follow.
pub(crate) fn renum(c: &Ctx, v: Value) -> REnum { *c.data::<REnum>(v).expect("an Enumerator") }
pub(crate) fn renum_mut(c: &mut Ctx, v: Value) -> &mut REnum { c.data_mut::<REnum>(v).expect("an Enumerator") }

pub(crate) fn new_enum(c: &mut Ctx, klass: Value, recv: Value, mid: Sym, args: &[Value], size: Value) -> Value {
    new_enum_full(c, klass, recv, mid, args, size, None)
}
/// new_enum (and an ArithmeticSequence's bounds): recv, size and the bounds parked while the args Array is
/// made, the REnum built from them after it.
#[inline(never)]
fn new_enum_full(c: &mut Ctx, klass: Value, recv: Value, mid: Sym, args: &[Value], size: Value, arith: Option<(Value, Value, Value, bool)>) -> Value {
    c.park_low(5, move |c, q| {
        q.set(0, recv); q.set(1, size);
        if let Some((b, e, st, _)) = arith { q.set(2, b); q.set(3, e); q.set(4, st); }
        let kw = kw_arg(c, args).is_some();
        let a = c.ary_new_from(args);
        let arith = arith.map(|(_, _, _, x)| (q.get(2), q.get(3), q.get(4), x));
        c.alloc(klass, Body::Data(Box::new(REnum { recv: q.get(0), mid, args: a, size: q.get(1), gen: NIL, buf: NIL, pos: 0, fiber: NIL, arith, lz: 0, kw, procs: NIL, look: UNDEF, feed: UNDEF, stop: NIL, init: true })))
    })
}

/// rb_enumeratorize_with_size_kw: an enumerator of a Lazy is a Lazy.
fn enum_class_for(c: &Ctx, recv: Value) -> Value {
    if crate::builtins::lazy::is_lazy(c, recv) { c.vm().c_lazy.get() } else { c.vm().c_enumerator.get() }
}
pub fn enum_for(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], size_fn: Value) -> RV {
    let k = enum_class_for(c, recv);
    Ok(new_enum(c, k, recv, mid, args, size_fn))
}
/// An enumerator whose size is the receiver's size.
pub fn enum_for_sized(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value]) -> RV {
    let k = enum_class_for(c, recv);
    Ok(new_enum(c, k, recv, mid, args, TRUE))
}
pub fn arith_seq(c: &mut Ctx, b: Value, e: Value, st: Value, excl: bool, mid: Sym) -> RV {
    let k = c.vm().c_arith_seq.get();
    Ok(new_enum_full(c, k, b, mid, &[], NIL, Some((b, e, st, excl))))
}
/// ArithmeticSequence made by Range#step / Range#%: inspects as "((range).mid(args))".
pub fn arith_seq_from(c: &mut Ctx, range: Value, b: Value, e: Value, st: Value, excl: bool, mid: Sym, args: &[Value]) -> RV {
    let k = c.vm().c_arith_seq.get();
    Ok(new_enum_full(c, k, range, mid, args, NIL, Some((b, e, st, excl))))
}
/// Enumerable#to_a of an ArithmeticSequence whose #each is the builtin: collected without the generic each protocol.
pub fn arith_to_a_direct(c: &mut Ctx, slf: Value) -> Option<RV> {
    if is_arith_seq(c, slf) && !crate::builtins::enum_native::each_overridden(c, slf, e_each) { Some(crate::args::rooted(c, slf, |c, s| collect_all(c, s))) } else { None }
}
pub fn is_arith_seq(c: &Ctx, v: Value) -> bool { c.data::<REnum>(v).map(|e| e.arith.is_some()).unwrap_or(false) }
/// The (begin, end, step, exclude_end) of ArithmeticSequence `seq` now.
fn arith_of(c: &Ctx, seq: impl Rooted) -> (Value, Value, Value, bool) { renum(c, seq.v(c)).arith.unwrap() }
/// An optional Integer bound (nil: none) by #to_int.
fn bound_long(c: &mut Ctx, v: Value) -> Result<Option<i64>, Esc> { if v == NIL { Ok(None) } else { Ok(Some(crate::builtins::numeric_methods::num_to_long(c, v)?)) } }
pub fn arith_seq_slice(c: &mut Ctx, seq: Value, ary: Value) -> RV {
    c.park(2, |c, q| { q.set(0, seq); q.set(1, ary); arith_seq_slice_r(c, q.slot(0), q.slot(1)) })
}
fn arith_seq_slice_r(c: &mut Ctx, seq: &crate::slots::Slot, ary: &crate::slots::Slot) -> RV {
    use crate::builtins::numeric_methods::num_to_long;
    let alen = c.ary_len(ary.get()) as i64;
    let st = arith_of(c, seq).2;
    let step = if st == NIL { 1 } else { num_to_long(c, st)? };
    // the bounds as Integers, in CRuby's order of #to_int calls; a negative step swaps them
    let (beg, end, ex) = if step < 0 {
        let (_, e, _, excl) = arith_of(c, seq);
        let (nb, excl) = if excl && e != NIL { (Some(num_to_long(c, e)?.saturating_add(1)), false) } else { (bound_long(c, e)?, excl) };
        let b = arith_of(c, seq).0;
        (nb, bound_long(c, b)?, b != NIL && excl)
    } else {
        let b = arith_of(c, seq).0;
        let nb = bound_long(c, b)?;
        let (_, e, _, excl) = arith_of(c, seq);
        (nb, bound_long(c, e)?, e != NIL && excl)
    };
    let oor = |c: &mut Ctx| -> RV { let s2 = inspect_str(c, seq.get())?; err(c, c.vm().c_range_error.get(), format!("{} out of range", s2)) };
    // rb_range_component_beg_len
    let mut beg = beg.unwrap_or(0);
    let mut end = end.unwrap_or(-1);
    let strict = step < -1 || step > 1;
    if beg < 0 { beg += alen; if beg < 0 { return if strict { oor(c) } else { Ok(NIL) }; } }
    if end < 0 { end += alen; }
    if !ex { end = end.saturating_add(1); }
    if !strict { if beg > alen { return Ok(NIL); } if end > alen { end = alen; } }
    let mut len = (end - beg).max(0);
    if strict && (beg > alen || len > alen) { return oor(c); }
    // rb_ary_subseq_step
    let alen = c.ary_len(ary.get()) as i64;   // the conversions above may have resized it: CRuby re-reads the length here
    if beg > alen { return Ok(c.ary_new()); }
    if beg < 0 || len < 0 { return Ok(NIL); }
    if alen < len || alen < beg + len { len = alen - beg; }
    let out = c.ary_new();
    if len == 0 { return Ok(out); }
    if step == 0 { return arg_err(c, "slice step cannot be zero"); }
    if step == 1 { for i in beg..beg + len { let x = c.ary_get(ary.get(), i as usize); c.ary_push(out, x); } return Ok(out); }
    let orig_len = len;
    let mut step = step;
    if step > 0 && step >= len { let x = c.ary_get(ary.get(), beg as usize); c.ary_push(out, x); return Ok(out); }
    if step < 0 && step < -len { step = -len; }
    let ustep = step.abs();
    let n = (len + ustep - 1) / ustep;
    let mut j = beg + if step > 0 { 0 } else { orig_len - 1 };
    for _ in 0..n { let x = c.ary_get(ary.get(), j as usize); c.ary_push(out, x); j += step; }
    Ok(out)
}

/// Run the enumerator, feeding each yielded value to blk.
pub fn enum_each_with(c: &mut Ctx, e: Value, blk: Blk) -> RV { crate::args::rooted(c, e, |c, e| enum_each_with_r(c, e, blk)) }
/// enum_each_with on the enumerator's root: its state is read again after each GC point.
pub fn enum_each_with_r(c: &mut Ctx, e: impl Rooted, blk: Blk) -> RV {
    // the callers' Blocks (a cfunc block of collect_all, #take, #next) are on no frame yet: visited from here on
    with_block_held(c, blk, |c| enum_each_with_held(c, e, blk))
}
/// arith_seq_each's `num_idiv(num_minus(e, b), s)` for a non-Float, non-Fixnum step: a step without #div (Complex) raises
/// NoMethodError there before anything is yielded.  The value is dropped; Range#step iterates.
#[cold] #[inline(never)]
fn arith_div_probe(c: &mut Ctx, e: impl Rooted) -> Result<(), Esc> {
    let (b, en_, _, _) = arith_of(c, e);
    let d = funcall(c, en_, intern(b"-"), &[b], std::ptr::null())?;
    crate::args::rooted(c, d, |c, d| {
        let st = arith_of(c, e).2;
        funcall(c, d.get(), intern(b"div"), &[st], std::ptr::null()).map(|_| ())
    })
}
fn enum_each_with_held(c: &mut Ctx, e: impl Rooted, blk: Blk) -> RV {
    let en = renum(c, e.v(c));
    if en.procs != NIL || en.lz & (crate::builtins::lazy::LZ_GEN | crate::builtins::lazy::LZ_UNINIT) != 0 {
        return crate::builtins::lazy::each_with(c, e, en, blk);
    }
    if let Some((b, en_, st, excl)) = en.arith {
        if b.is_fixnum() && en_.is_fixnum() && st.is_fixnum() && crate::rt::redef(crate::rt::R_INT_EQ | crate::rt::R_INT_LT | crate::rt::R_INT_GE | crate::rt::R_INT_COERCE) {
            arith_each_calls(c, b.as_fix(), en_.as_fix(), st.as_fix(), excl, blk)?;
            return Ok(e.v(c));
        }
        if !st.is_fixnum() && en_ != NIL && !is_float(b) && !is_float(en_) && !is_float(st) { arith_div_probe(c, e)?; }
        // the block's Proc first: a caller's stack Block on no frame yet (collect_all) is not visited, so it is
        // copied before anything else can collect; then the Range, parked
        let bp = block_to_proc(c, blk)?;
        return c.park(2, |c, p| {
            p.set(1, bp);
            let (b, en_, _, _) = arith_of(c, e); p.set(0, c.range_new(b, en_, excl));
            let bp = p.get(1);
            let fwd = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| { let bb = c.proc_data(d).blk.clone(); invoke_block_full(c, &bb, args, std::ptr::null(), bb.self_.get(), false, std::ptr::null(), false) }), bp);
            let en = renum(c, e.v(c));
            let (b, en_, st, _) = en.arith.unwrap();
            if en.mid == s::step && !en.recv.is_heap() || (en.mid == s::step && crate::numeric::is_numeric(en.recv)) {
                return funcall(c, b, s::step, &[en_, st], &fwd);
            }
            funcall(c, p.get(0), s::step, &[st], &fwd)
        });
    }
    if en.gen != NIL {
        let p = block_to_proc(c, blk)?;
        let k = c.vm().c_yielder.get();
        let y = c.alloc(k, Body::Data(Box::new(RYielder { blk: p })));
        return call_proc(c, renum(c, e.v(c)).gen, &[y], std::ptr::null());
    }
    if en.recv == NIL && en.mid == s::each && c.ary_len(en.args) == 0 {
        let user = matches!(c.method_entry(class_of(e.v(c)), s::each), Some(me) if !matches!(me.kind, MKind::Cfunc(..)));
        if user { return funcall(c, e.v(c), s::each, &[], blk); }
    }
    // the copies are taken with nothing in between that collects; funcall stages them
    let args = c.ary(en.args).to_vec();
    // as rb_block_call: private methods too, and a keyword hash stays keywords
    let kw = CF_FCALL | if en.kw { CF_KW } else { 0 };
    funcall_flags(c, en.recv, en.mid, &args, blk, kw)
}

/// enumerator.c arith_seq_each on Integers once ==, <, >= or coerce is redefined: the calls it makes.
fn arith_each_calls(c: &mut Ctx, bi: i64, ei: i64, si: i64, x: bool, blk: Blk) -> RV {
    let eq0 = |c: &mut Ctx, v: Value| -> Result<bool, Esc> { Ok(v == Value::fix(0) || (crate::rt::redef(crate::rt::R_INT_EQ) && funcall(c, v, s::eq, &[Value::fix(0)], std::ptr::null())?.truthy())) };
    // the bounds and step are Fixnums, passed as integers (an immediate is rebuilt where it is used, never held across a GC point); q0 the last value, q1 the current one
    if eq0(c, Value::fix(si))? { loop { yield1(c, blk, Value::fix(bi))?; } }
    let d = ei as i128 - bi as i128;
    let si128 = si as i128;
    let len_1 = d / si128 - if d % si128 != 0 && ((d < 0) != (si128 < 0)) { 1 } else { 0 };
    c.park(2, |c, q| {
        q.set(0, c.int_from_i64((bi as i128 + si128 * len_1) as i64));
        if x && (q.get(0) == Value::fix(ei) || (crate::rt::redef(crate::rt::R_INT_EQ) && funcall(c, q.get(0), s::eq, &[Value::fix(ei)], std::ptr::null())?.truthy())) {
            q.set(0, c.int_from_i64((bi as i128 + si128 * (len_1 - 1)) as i64));
        }
        let neg = if crate::rt::redef(crate::rt::R_INT_LT) { funcall(c, Value::fix(si), s::lt, &[Value::fix(0)], std::ptr::null())?.truthy() } else { si < 0 };
        q.set(1, Value::fix(bi));
        loop {
            let (p, r) = if neg { (q.get(1), q.get(0)) } else { (q.get(0), q.get(1)) };
            // NUM_GE: rb_num_coerce_relop asks r.coerce(p), then [0] >= [1]
            let ary = funcall(c, r, s::coerce, &[p], std::ptr::null())?;
            if !is_array(ary) || c.ary_len(ary) != 2 { return type_err(c, "coerce must return [x, y]"); }
            let (p2, q2) = (c.ary_get(ary, 0), c.ary_get(ary, 1));
            if !crate::args::rooted(c, q2, |c, q2| { funcall(c, p2, s::ge, &[q2.get()], std::ptr::null()) })?.truthy() { break; }
            yield1(c, blk, q.get(1))?;
            let cur = q.get(1);
            let nx = if cur.is_fixnum() { c.int_from_i64(cur.as_fix() + si) } else { funcall(c, cur, s::plus, &[Value::fix(si)], std::ptr::null())? };
            q.set(1, nx);
        }
        Ok(NIL)
    })
}

cfa!(e_each, |c, a, blk| {
    let slf = a.recv();
    if !a.is_empty() && is_arith_seq(c, slf.v(c)) { return argc_err(c, a.len(), 0, 0); }   // arith_seq_each takes none
    if !a.is_empty() && crate::builtins::lazy::is_lazy(c, slf.v(c)) {
        // enumerator_each: a dup with the arguments appended, then that is iterated
        let d = crate::builtins::lazy::dup_with_args(c, slf, a)?;
        return if blk.is_null() { Ok(d) } else { enum_each_with(c, d, blk) };
    }
    if blk.is_null() {
        if a.is_empty() { return Ok(slf.v(c)); }
        let en = renum(c, slf.v(c));
        let mut args = c.ary(en.args).to_vec(); args.extend_from_slice(&a.vals(c));
        let k = c.vm().c_enumerator.get();
        return Ok(new_enum(c, k, en.recv, en.mid, &args, NIL));
    }
    if !a.is_empty() {
        let en = renum(c, slf.v(c));
        let mut args = c.ary(en.args).to_vec(); args.extend_from_slice(&a.vals(c));
        return funcall_public(c, en.recv, en.mid, &args, blk);
    }
    let r = enum_each_with_r(c, slf, blk)?;
    Ok(if renum(c, slf.v(c)).arith.is_some() { slf.v(c) } else { r })
});

cfa!(e_with_index, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if blk.is_null() { return enum_for_sized(c, a.recv().v(c), intern(b"with_index"), &a.vals(c)); }
    uninit_chk(c, a.recv().v(c))?;
    // q0 the offset (a converted Bignum, say), q1 the block's Proc
    c.park(2, |c, q| {
        let offv = if a.is_empty() || a.arg(0).v(c) == NIL { Value::fix(0) } else { crate::builtins::numeric_methods::to_integer(c, a.arg(0).v(c))? };
        q.set(0, offv);
        q.set(1, block_to_proc(c, blk)?);
        let data = c.ary_new_from(&[q.get(0), q.get(1)]);
        let b = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| c.park(3, |c, r| {
            // r0 the data [offset, proc], r1 this index, r2 the value: #+ of a Bignum collects
            r.set(0, d); r.set(1, c.ary_get(d, 0));
            r.set(2, match args.len() { 0 => NIL, 1 => args[0], _ => c.ary_new_from(args) });
            let i = r.get(1);
            let next = if i.is_fixnum() && Value::fixable(i.as_fix() + 1) { Value::fix(i.as_fix() + 1) } else { funcall(c, i, s::plus, &[Value::fix(1)], std::ptr::null())? };
            c.ary_mut(r.get(0))[0] = next;
            let p = c.ary_get(r.get(0), 1);
            call_proc(c, p, &[r.get(2), r.get(1)], std::ptr::null())
        })), data);
        enum_each_with_r(c, a.recv(), Blk::of(&b))
    })
});
cfa!(e_each_with_index, |c, a, blk| {
    if blk.is_null() { return enum_for_sized(c, a.recv().v(c), intern(b"each_with_index"), &[]); }
    e_with_index::call(c, a.recv().v(c), &[], blk)
});
cfa!(e_with_object, |c, a, blk| {
    if blk.is_null() { let mid = this_mid(c, intern(b"with_object")); return enum_for_sized(c, a.recv().v(c), mid, &a.vals(c)); }
    uninit_chk(c, a.recv().v(c))?;
    let bp = block_to_proc(c, blk)?;
    let data = c.ary_new_from(&[a.arg(0).v(c), bp]);
    let b = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| call_with_object(c, d, args)), data);
    enum_each_with_r(c, a.recv(), Blk::of(&b))?;
    Ok(a.arg(0).v(c))
});
/// with_object's block: the proc called with the value and the memo (d = [memo, proc]).
fn call_with_object(c: &mut Ctx, d: Value, args: &[Value]) -> RV {
    crate::args::rooted(c, d, |c, d| {
        let v = match args.len() { 0 => NIL, 1 => args[0], _ => c.ary_new_from(args) };
        let (p, memo) = (c.ary_get(d.get(), 1), c.ary_get(d.get(), 0));
        call_proc(c, p, &[v, memo], std::ptr::null())
    })
}
// the result parked: the Block's data is visited only once the Block is on a frame
fn collect_all(c: &mut Ctx, slf: impl Rooted) -> RV {
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        let b = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| {
            if args.len() <= 1 { let v = args.first().copied().unwrap_or(NIL); c.ary_push(d, v); return Ok(NIL); }
            crate::args::rooted(c, d, |c, d| { let v = c.ary_new_from(args); c.ary_push(d.get(), v); Ok(NIL) })
        }), q.get(0));
        enum_each_with_r(c, slf, Blk::of(&b))?;
        Ok(q.get(0))
    })
}
#[cold] #[inline(never)]
fn uninit_err(c: &mut Ctx) -> Esc { arg_err::<()>(c, "uninitialized enumerator").unwrap_err() }
/// Enumerator.allocate without #initialize: ArgumentError, as CRuby's enumerator_ptr.
#[inline]
fn uninit_chk(c: &mut Ctx, e: Value) -> Result<(), Esc> {
    if renum(c, e).lz & crate::builtins::lazy::LZ_UNINIT != 0 { return Err(uninit_err(c)); }
    Ok(())
}
/// ary2sv: the values #next / #peek return for the packed Array vs.
fn ary2sv(c: &mut Ctx, vs: Value, dup: bool) -> Value {
    if !is_array(vs) { return vs; }
    match c.ary_len(vs) { 0 => NIL, 1 => c.ary_get(vs, 0), _ => if dup { let v = c.ary(vs).to_vec(); c.ary_from_vec(v) } else { vs } }
}
cfa!(e_next_values, |c, a, blk| {
    let slf = a.recv();
    uninit_chk(c, slf.v(c))?;
    if obj_flags(slf.v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, slf.v(c))); }
    let l = renum(c, slf.v(c)).look;
    if l != UNDEF { renum_mut(c, slf.raw()).look = UNDEF; return Ok(l); }
    crate::fiber::enum_next_values(c, slf.v(c))
});
cfa!(e_next, |c, a, blk| {
    let slf = a.recv();
    uninit_chk(c, slf.v(c))?;
    if obj_flags(slf.v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, slf.v(c))); }
    if renum(c, slf.v(c)).look != UNDEF { let vs = e_next_values::call(c, slf.v(c), &[], blk)?; return Ok(ary2sv(c, vs, false)); }
    // a plain Array / Range `each`: the value itself, no packed Array (fiber.rs enum_fast_next)
    if let Some(r) = crate::fiber::enum_fast_next(c, slf.v(c)) { return r; }
    let vs = crate::fiber::enum_next_values_fiber(c, slf.v(c))?;
    Ok(ary2sv(c, vs, false))
});
fn set_look(c: &mut Ctx, e: Value, vs: Value) { renum_mut(c, e).look = vs; }
fn peek_values(c: &mut Ctx, slf: impl Rooted) -> RV {
    uninit_chk(c, slf.v(c))?;
    if obj_flags(slf.v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, slf.v(c))); }
    if renum(c, slf.v(c)).look == UNDEF { let vs = crate::fiber::enum_next_values(c, slf.v(c))?; set_look(c, slf.v(c), vs); }
    Ok(renum(c, slf.v(c)).look)
}
cfa!(e_peek_values, |c, a, blk| { let vs = peek_values(c, a.recv())?; let v = c.ary(vs).to_vec(); Ok(c.ary_from_vec(v)) });
cfa!(e_peek, |c, a, blk| { let vs = peek_values(c, a.recv())?; Ok(ary2sv(c, vs, true)) });
cfa!(e_feed, |c, a, blk| {
    let slf = a.recv();
    if obj_flags(slf.v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, slf.v(c))); }
    if renum(c, slf.v(c)).feed != UNDEF { return type_err(c, "feed value already set"); }
    renum_mut(c, slf.raw()).feed = a.arg(0).raw();
    Ok(NIL)
});
cfa!(e_rewind, |c, a, blk| {
    let slf = a.recv();
    uninit_chk(c, slf.v(c))?;
    if obj_flags(slf.v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, slf.v(c))); }
    let r = renum(c, slf.v(c)).recv;
    if crate::rt::check_respond(c, r, intern(b"rewind"))? { let r = renum(c, slf.v(c)).recv; funcall(c, r, intern(b"rewind"), &[], std::ptr::null())?; }
    let en = renum_mut(c, slf.raw());
    en.pos = 0; en.buf = NIL; en.fiber = NIL; en.look = UNDEF; en.feed = UNDEF; en.stop = NIL;
    Ok(slf.v(c))
});
/// rb_frame_this_func: the name the running builtin was called by (an alias's own).
pub(crate) fn this_mid(c: &Ctx, dflt: Sym) -> Sym {
    match c.cur_frame() { Some(f) if c.me_ref(f.me).is_some() => crate::builtins::object::callee_name(c, f.me), _ => dflt }
}
/// Length of an all-Integer arithmetic sequence (bignum ends too), Float::INFINITY for step 0; the bounds read
/// from `seq` at each use (the calls collect).
fn arith_int_len(c: &mut Ctx, seq: impl Rooted) -> RV {
    let z = Value::fix(0);
    let call = |c: &mut Ctx, r: Value, op: &[u8], a: Value| funcall(c, r, intern(op), &[a], std::ptr::null());
    let x = arith_of(c, seq).3;
    let sgn = call(c, arith_of(c, seq).2, b"<=>", z)?.as_fix();
    if sgn == 0 { return Ok(c.float_new(f64::INFINITY)); }
    // q0 the distance, q1 the step's size
    c.park(2, |c, q| {
        if sgn > 0 {
            let (b, e, _, _) = arith_of(c, seq);
            q.set(0, call(c, e, b"-", b)?); q.set(1, arith_of(c, seq).2);
        } else {
            let (b, e, _, _) = arith_of(c, seq);
            q.set(0, call(c, b, b"-", e)?);
            q.set(1, call(c, z, b"-", arith_of(c, seq).2)?);
        }
        if call(c, q.get(0), b"<", z)?.truthy() { return Ok(z); }
        let qv = call(c, q.get(0), b"/", q.get(1))?;
        let n = call(c, qv, b"+", Value::fix(1))?;
        if !x { return Ok(n); }
        crate::args::rooted(c, n, |c, n| {
            if call(c, q.get(0), b"%", q.get(1))? == z { return call(c, n.get(), b"-", Value::fix(1)); }
            Ok(n.get())
        })
    })
}
cfa!(e_size, |c, a, blk| {
    let slf = a.recv();
    let en = renum(c, slf.v(c));
    if en.procs != NIL || en.lz & crate::builtins::lazy::LZ_UNINIT != 0 { return crate::builtins::lazy::size(c, slf); }
    if let Some((b, e, st, x)) = en.arith {
        if b.is_fixnum() && e.is_fixnum() && st.is_fixnum() {
            let (b, e, s2) = (b.as_fix() as i128, e.as_fix() as i128, st.as_fix() as i128);
            if s2 == 0 { return Ok(c.float_new(f64::INFINITY)); }
            let (d, k) = if s2 > 0 { (e - b, s2) } else { (b - e, -s2) };
            let n = if d < 0 { 0 } else { d / k + 1 - if x && d % k == 0 { 1 } else { 0 } };
            return Ok(c.int_from_i128(n.max(0)));
        }
        if e != NIL && is_integer(b) && is_integer(e) && is_integer(st) { return arith_int_len(c, slf); }
        if e == NIL { return Ok(c.float_new(f64::INFINITY)); }
        if is_float(b) || is_float(e) || is_float(st) {
            if let (Some(bf), Some(ef), Some(sf)) = (c.num_to_f64(b), c.num_to_f64(e), c.num_to_f64(st)) {
                let n = float_step_size(bf, ef, sf, x);
                if n.is_infinite() { return Ok(c.float_new(n)); }
                return Ok(crate::builtins::numeric_methods::f64_to_int(c, n));
            }
        }
        if num_obj(c, b) && num_obj(c, e) && num_obj(c, st) { return crate::builtins::numeric_methods::interval_step_size(c, b, e, st, x); }
        let a = collect_all(c, slf)?; return Ok(Value::fix(c.ary_len(a) as i64));
    }
    if en.size == TRUE {
        let r = en.recv;
        if respond_to(c, r, s::size, true) { return funcall(c, r, s::size, &[], std::ptr::null()); }
        return Ok(NIL);
    }
    // rb_check_funcall_kw(e->size, :call, *args)
    if is_proc(en.size) { let p = en.size; let args = c.ary(en.args).to_vec(); return call_proc(c, p, &args, std::ptr::null()); }
    if en.size.is_sym() {
        if let Some(r) = crate::builtins::array_methods::ary_gen_size(c, en.size.as_sym(), en.recv, en.args) { return r; }
        let en = renum(c, slf.v(c));
        if en.size.as_sym() == s::ary_cycle_size { return crate::builtins::array_methods::ary_cycle_size(c, en.recv, en.args); }
    }
    let en = renum(c, slf.v(c));
    if is_integer(en.size) || is_float(en.size) { return Ok(en.size); }
    if en.size != NIL && !en.size.is_sym() {
        if respond_to(c, en.size, s::call, true) { let args = c.ary(en.args).to_vec(); return funcall(c, en.size, s::call, &args, std::ptr::null()); }
        return Ok(en.size);
    }
    if en.lz & crate::builtins::lazy::SIZE_EXACT != 0 { return Ok(NIL); }
    if en.mid == s::loop_ { return Ok(c.float_new(f64::INFINITY)); }
    let (recv, mid) = (en.recv, en.mid);
    if (mid == s::times) && recv.is_fixnum() { return Ok(Value::fix(recv.as_fix().max(0))); }
    if mid == s::times && is_integer(recv) {
        // a Bignum: its own value, 0 below zero
        let neg = funcall(c, recv, intern(b"negative?"), &[], std::ptr::null())?;
        return Ok(if neg == TRUE { Value::fix(0) } else { renum(c, slf.v(c)).recv });
    }
    if crate::object::is_string(recv) {
        match crate::symbol::sym_bytes(mid) {
            b"each_char" | b"each_codepoint" => return Ok(Value::fix(c.str_char_len(recv) as i64)),
            b"each_byte" => return Ok(Value::fix(c.str_len(recv) as i64)),
            b"each_grapheme_cluster" => { let g = funcall(c, recv, intern(b"grapheme_clusters"), &[], std::ptr::null())?; return Ok(Value::fix(c.ary_len(g) as i64)); }
            _ => {}
        }
    }
    if mid == intern(b"each_slice") || mid == intern(b"each_cons") {
        if respond_to(c, recv, s::size, true) {
            let sz = funcall(c, recv, s::size, &[], std::ptr::null())?;
            // sz is parked: the argument's #to_int may collect
            let (sz, k) = c.park(1, |c, q| {
                q.set(0, sz);
                let av = c.ary_get(renum(c, slf.v(c)).args, 0);
                let k = crate::builtins::numeric_methods::num_to_long(c, av)?;
                Ok((q.get(0), k))
            })?;
            if sz.is_fixnum() && k > 0 { let n = sz.as_fix(); return Ok(Value::fix(if mid == intern(b"each_slice") { (n + k - 1) / k } else { (n - k + 1).max(0) })); }
            return Ok(sz);
        }
    }
    if mid == s::upto || mid == s::downto {
        let lim = c.ary_get(en.args, 0);
        if recv.is_fixnum() && lim.is_fixnum() { let n = if mid == s::upto { lim.as_fix() - recv.as_fix() + 1 } else { recv.as_fix() - lim.as_fix() + 1 }; return Ok(Value::fix(n.max(0))); }
    }
    Ok(NIL)
});
/// CRuby's ruby_float_step_size.
pub fn float_step_size(beg: f64, end: f64, unit: f64, excl: bool) -> f64 {
    if unit == 0.0 { return f64::INFINITY; }
    if unit.is_infinite() { return if unit > 0.0 { (beg <= end) as i32 as f64 } else { (beg >= end) as i32 as f64 }; }
    let mut n = (end - beg) / unit;
    let mut err = (beg.abs() + end.abs() + (end - beg).abs()) / unit.abs() * f64::EPSILON;
    if err > 0.5 { err = 0.5; }
    if excl {
        if n <= 0.0 { return 0.0; }
        if n < 1.0 { n = 0.0; } else { n = (n - err).floor(); }
        let d = (n + 1.0) * unit + beg;
        if beg < end { if d < end { n += 1.0; } } else if beg > end && d > end { n += 1.0; }
        return n + 1.0;
    }
    if n < 0.0 { return 0.0; }
    (n + err).floor() + 1.0
}
fn to_s_str(c: &mut Ctx, v: Value) -> Result<String, Esc> {
    let r = to_s_value(c, v)?;
    Ok(String::from_utf8_lossy(c.str_bytes(r)).into_owned())
}
cfa!(e_inspect, |c, a, blk| {
    let slf = a.recv();
    let en = renum(c, slf.v(c));
    if en.procs != NIL || en.lz & crate::builtins::lazy::LZ_ANY != 0 { return crate::builtins::lazy::inspect(c, slf, en); }
    if let Some((b, _, _, x)) = en.arith {
        if is_range(en.recv) {
            let rs = to_s_str(c, en.recv)?;   // arith_seq_inspect: the receiver by to_s (PRIsVALUE)
            let en = renum(c, slf.v(c));
            let n = c.ary_len(en.args);
            let mut a = String::new();
            if n > 0 {
                a.push('(');
                for i in 0..n { if i > 0 { a.push_str(", "); } let x = c.ary_get(renum(c, slf.v(c)).args, i); a.push_str(&inspect_str(c, x)?); }
                a.push(')');
            }
            return Ok(c.str_new(format!("(({}).{}{})", rs, sym_str(en.mid), a).as_bytes()));
        }
        let bs = to_s_str(c, b)?;
        let e = arith_of(c, slf).1;
        let es = if e == NIL { String::new() } else { inspect_str(c, e)? };
        let st = arith_of(c, slf).2;
        let ss = inspect_str(c, st)?;
        let en = renum(c, slf.v(c));
        let b = en.arith.unwrap().0;
        if en.mid == s::step && en.recv == b && !is_range(en.recv) && is_range_origin(slf.v(c)) == false {   // Numeric#step (Integer, Float, Rational, ...)
            // Numeric#step's own arguments, keywords as `k: v`
            let len = c.ary_len(en.args);
            let kw = if en.kw && len > 0 { Some(c.ary_get(en.args, len - 1)).filter(|&h| crate::object::is_hash(h)) } else { None };
            let n = len - kw.is_some() as usize;
            let mut parts = vec![];
            // q0: the arguments, q1: the keywords, read by index (#inspect may move them)
            c.park(2, |c, q| {
                q.set(0, en.args);
                if let Some(h) = kw { q.set(1, h); }
                for i in 0..n { parts.push(inspect_str(c, c.ary_get(q.get(0), i))?); }
                if kw.is_some() {
                    crate::hash::hash_each(c, q.get(1), |c, k, v| { let vs = { let r = to_s_value(c, v)?; String::from_utf8_lossy(c.str_bytes(r)).into_owned() }; parts.push(format!("{}: {}", sym_str(k.as_sym()), vs)); Ok(()) })?;   // arith_seq_inspect prints the keyword values with to_s (nil is empty)
                }
                Ok(())
            })?;
            let a = if parts.is_empty() { String::new() } else { format!("({})", parts.join(", ")) };
            return Ok(c.str_new(format!("({}.step{})", bs, a).as_bytes()));
        }
        return Ok(c.str_new(format!("(({}{}{}).step({}))", bs, if x { "..." } else { ".." }, es, ss).as_bytes()));
    }
    if en.gen != NIL { return Ok(c.str_new(format!("#<Enumerator: #<Enumerator::Generator:{:#018x}>:each>", crate::vm::inspect_addr(en.gen)).as_bytes())); }
    let cls = class_path(c, real_class_of(c, slf.v(c)));
    if !en.init { return Ok(c.str_new(format!("#<{}: uninitialized>", cls).as_bytes())); }
    // inspect_enumerator runs under rb_exec_recursive
    if !rec_enter(c, slf.v(c), s::inspect)? { return Ok(c.str_new(format!("#<{}: ...>", cls).as_bytes())); }
    let r = (|| -> RV {
        let r = inspect_value(c, renum(c, slf.v(c)).recv)?;
        let mut out = format!("#<{}: ", cls).into_bytes();
        out.extend_from_slice(c.str_bytes(r));
        let en = renum(c, slf.v(c));
        out.push(b':');
        out.extend_from_slice(sym_str(en.mid).as_bytes());
        append_args(c, &mut out, en.args)?;
        out.push(b'>');
        Ok(c.str_new(&out))
    })();
    rec_leave(c, slf.v(c), s::inspect);
    r
});
fn is_range_origin(_v: Value) -> bool { false }
/// append_method's argument list: "(a, b, k: v)"; a last non-empty Hash of Symbol keys prints as keywords.
pub(crate) fn append_args(c: &mut Ctx, out: &mut Vec<u8>, args: Value) -> Result<(), Esc> {
    let mut n = c.ary_len(args);
    if n == 0 { return Ok(()); }
    let h = c.ary_get(args, n - 1);
    let kw = is_hash(h) && c.hash_len(h) > 0 && c.hash_pairs(h).iter().all(|(k, _)| k.is_sym());
    if kw { n -= 1; }
    out.push(b'(');
    // q0: the arguments, q1: the keywords, read by index (#inspect may move them)
    c.park(2, |c, q| {
        q.set(0, args);
        if kw { q.set(1, h); }
        for i in 0..n {
            let r = inspect_value(c, c.ary_get(q.get(0), i))?;
            out.extend_from_slice(c.str_bytes(r));
            out.extend_from_slice(b", ");
        }
        if kw {
            crate::hash::hash_each(c, q.get(1), |c, k, v| {
                if !k.is_sym() { return Ok(()); }
                out.extend_from_slice(sym_str(k.as_sym()).as_bytes());
                out.extend_from_slice(b": ");
                let r = to_s_value(c, v)?;
                out.extend_from_slice(c.str_bytes(r));
                out.extend_from_slice(b", ");
                Ok(())
            })?;
        }
        Ok(())
    })?;
    out.truncate(out.len() - 2);
    out.push(b')');
    Ok(())
}
cfa!(e_initialize, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if blk.is_null() { return arg_err(c, "tried to create Proc object without a block"); }
    // q0 the generator Proc, q1 the size, while the size is checked / converted
    c.park(2, |c, q| {
        q.set(0, block_to_proc(c, blk)?);
        let size = a.get(0).map_or(NIL, |x| x.v(c));
        q.set(1, size);
        // rb_to_int unless nil / callable / Infinity
        let keep = size == NIL || is_integer(size) || is_proc(size) || (is_float(size) && c.num_to_f64(size) == Some(f64::INFINITY)) || respond_to(c, size, s::call, true);
        if !keep { let n = crate::builtins::numeric_methods::num_to_long(c, size)?; q.set(1, c.int_from_i64(n)); }
        let slf = a.recv();
        if obj_flags(slf.v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, slf.v(c))); }
        let Some(en) = c.data_mut::<REnum>(slf.raw()) else { return type_err(c, "wrong argument type (expected Enumerator)") };
        en.gen = q.get(0); en.size = q.get(1); en.recv = NIL; en.mid = s::each; en.buf = NIL; en.pos = 0; en.lz = 0; en.procs = NIL; en.init = true;
        Ok(slf.v(c))
    })
});
cfa!(y_s_new, |c, a, blk| {
    if blk.is_null() { return err(c, c.vm().c_local_jump_error.get(), "no block given"); }
    // the Proc is parked across the allocation and stored after it
    c.park(1, |c, q| {
        q.set(0, block_to_proc(c, blk)?);
        let y = c.alloc(a.recv().v(c), Body::Data(Box::new(RYielder { blk: NIL })));
        let p = q.get(0);
        if let Some(d) = c.data_mut::<RYielder>(y) { d.blk = p; }
        Ok(y)
    })
});
cfa!(y_yield, |c, a, _b| { let kw = kw_given(c); y_yield_kw(c, a.recv().v(c), &a.vals(c), kw) });
fn y_yield_kw(c: &mut Ctx, slf: Value, a: &[Value], kw: bool) -> RV {
    // Yielder.allocate has no data: yielder_ptr's "uninitialized yielder"
    let Some(p) = c.data::<RYielder>(slf).map(|y| y.blk) else { return arg_err(c, "uninitialized yielder") };
    let bb = c.proc_data(p).blk.clone();
    invoke_block_full(c, &bb, a, std::ptr::null(), bb.self_.get(), false, std::ptr::null(), kw)
}
cfa!(y_ltlt, |c, a, blk| { y_yield_kw(c, a.recv().v(c), &a.vals(c), false)?; Ok(a.recv().v(c)) });
cfa!(y_to_proc, |c, a, _b| {
    let b = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| y_yield_kw(c, d, args, false)), a.recv().v(c));
    let k = c.vm().c_proc.get();
    let p = c.alloc(k, Body::Proc(Box::new(ProcData { blk: b, is_lambda: true, from_method: NIL })));
    c.proc_data_mut(p).blk.proc_val.set(p);
    Ok(p)
});
cfa!(e_take, |c, a, blk| {
    let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "attempt to take negative size"); }
    if n >= 1 << 60 { return arg_err(c, "array size too big"); }
    if n == 0 { return Ok(c.ary_new()); }
    // q0 the data [out, left, fiber]: its result read from it
    c.park(1, |c, q| {
        let out = c.ary_new();
        let fib = crate::fiber::current(c);
        q.set(0, c.ary_new_from(&[out, Value::fix(n), fib]));
        let b = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| {
            if args.len() > 1 { return crate::args::rooted(c, d, |c, d| { let v = c.ary_new_from(args); take_push(c, d.get(), v) }); }
            take_push(c, d, args.first().copied().unwrap_or(NIL))
        }), q.get(0));
        match enum_each_with_r(c, a.recv(), Blk::of(&b)) {
            Err(e) => { if c.esc == EscKind::Throw && c.esc_tag_v == q.get(0) { c.esc = EscKind::None; return Ok(c.ary_get(q.get(0), 0)); } Err(e) }
            Ok(_) => Ok(c.ary_get(q.get(0), 0)),
        }
    })
});
/// #take's block: v onto the result; CRuby's `--n == 0` then rb_iter_break: from another thread / fiber the break is
/// a LocalJumpError there.
fn take_push(c: &mut Ctx, d: Value, v: Value) -> RV {
    let out = c.ary_get(d, 0);
    c.ary_push(out, v);
    let left = c.ary_get(d, 1).as_fix() - 1;
    c.ary_mut(d)[1] = Value::fix(left);
    if left == 0 {
        if crate::fiber::current(c) != c.ary_get(d, 2) { return Err(crate::rt::raise_local_jump(c, "break from proc-closure", "break", NIL)); }
        c.esc = EscKind::Throw; c.esc_tag_v = d; c.esc_val = c.ary_get(d, 0); return Err(Esc);
    }
    Ok(NIL)
}
cfa!(e_first, |c, a, blk| {
    if !a.is_empty() { return e_take::call(c, a.recv().v(c), &a.vals(c), blk); }
    // first_i: keep the value and break, every time; q0 the data [value, fiber]
    c.park(1, |c, q| {
        let fib = crate::fiber::current(c);
        q.set(0, c.ary_new_from(&[NIL, fib]));
        let b = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| {
            if args.len() > 1 { return crate::args::rooted(c, d, |c, d| { let v = c.ary_new_from(args); first_keep(c, d.get(), v) }); }
            first_keep(c, d, args.first().copied().unwrap_or(NIL))
        }), q.get(0));
        let r = enum_each_with_r(c, a.recv(), Blk::of(&b));
        c.ary_mut(q.get(0))[1] = NIL;
        match r {
            Err(e) => { if c.esc == EscKind::Throw && c.esc_tag_v == q.get(0) { c.esc = EscKind::None; return Ok(c.ary_get(q.get(0), 0)); } Err(e) }
            Ok(_) => Ok(c.ary_get(q.get(0), 0)),
        }
    })
});
fn first_keep(c: &mut Ctx, d: Value, v: Value) -> RV {
    c.ary_mut(d)[0] = v;
    let f = c.ary_get(d, 1);
    // nil: #first has returned (a kept block called late)
    if f == NIL { return Err(crate::rt::raise_local_jump(c, "unexpected break", "break", NIL)); }
    if crate::fiber::current(c) != f { return Err(crate::rt::raise_local_jump(c, "break from proc-closure", "break", NIL)); }
    c.esc = EscKind::Throw; c.esc_tag_v = d; c.esc_val = NIL; Err(Esc)
}
cfa!(arith_begin, |c, a, _b| { Ok(renum(c, a.recv().v(c)).arith.unwrap().0) });
cfa!(arith_end, |c, a, _b| { Ok(renum(c, a.recv().v(c)).arith.unwrap().1) });
cfa!(arith_step, |c, a, _b| { Ok(renum(c, a.recv().v(c)).arith.unwrap().2) });
cfa!(arith_excl, |c, a, _b| { Ok(Value::bool(renum(c, a.recv().v(c)).arith.unwrap().3)) });
cfa!(arith_eq, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if !is_arith_seq(c, o.v(c)) { return Ok(FALSE); }
    use crate::builtins::array_methods::rb_eq;
    if arith_of(c, slf).3 != arith_of(c, o).3 { return Ok(FALSE); }
    // each pair read again: == collects
    if !rb_eq(c, arith_of(c, slf).0, arith_of(c, o).0)? { return Ok(FALSE); }
    if !rb_eq(c, arith_of(c, slf).1, arith_of(c, o).1)? { return Ok(FALSE); }
    Ok(Value::bool(rb_eq(c, arith_of(c, slf).2, arith_of(c, o).2)?))
});
cfa!(arith_hash, |c, a, _b| {
    // the Array is made first and filled from a fresh read of the enumerator
    c.park(1, |c, q| {
        q.set(0, c.ary_new_from(&[NIL, NIL, NIL, NIL]));
        let (b, e, st, x) = renum(c, a.recv().v(c)).arith.unwrap();
        let m = c.ary_mut(q.get(0));
        m[0] = Value::bool(x); m[1] = b; m[2] = e; m[3] = st;
        funcall(c, q.get(0), intern(b"hash"), &[], std::ptr::null())
    })
});
cfa!(arith_last, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let slf = a.recv();
    if arith_of(c, slf).1 == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the last element of endless arithmetic sequence"); }
    // all-Integer: counted back from the end, not enumerated
    let (bg, e, st, _) = arith_of(c, slf);
    // an infinite Float end / begin: CRuby's (end - begin).div(step) is a FloatDomainError; enumerating it never ends
    if (is_float(bg) || is_float(e)) && num_obj(c, bg) && num_obj(c, e) && num_obj(c, st) {
        let mut f = [0.0f64; 3];
        for (i, v) in [bg, e, st].into_iter().enumerate() {
            f[i] = if let Some(x) = c.num_to_f64(v) { x } else if crate::builtins::rational::is_rational(c, v) { crate::builtins::rational::rat_to_f(c, v) } else { 0.0 };
        }
        let q = (f[1] - f[0]) / f[2];
        if q.is_infinite() { return err(c, c.vm().c_float_domain_error.get(), if q > 0.0 { "Infinity" } else { "-Infinity" }); }
    }
    let all_int = is_integer(bg) && is_integer(e) && is_integer(st);
    if (all_int || (num_obj(c, bg) && num_obj(c, e) && num_obj(c, st) && (a.is_empty() || is_float(bg) || is_float(e) || is_float(st)))) && a.len() <= 1 {
        // q0 the length, q1 the index, q2 the result, q3 the count
        let r = c.park(4, |c, q| {
            let len = if all_int { arith_int_len(c, slf)? } else { let (b2, e2, s2, x2) = arith_of(c, slf); crate::builtins::numeric_methods::interval_step_size(c, b2, e2, s2, x2)? };
            q.set(0, len);
            if !is_integer(q.get(0)) { return Ok(None); }
            let (z, one) = (Value::fix(0), Value::fix(1));
            let call = |c: &mut Ctx, r: Value, op: &[u8], a: Value| funcall(c, r, intern(op), &[a], std::ptr::null());
            let pos = call(c, q.get(0), b">", z)?.truthy();
            let lastv = |c: &mut Ctx, idx: Value| -> RV { let m = call(c, idx, b"*", arith_of(c, slf).2)?; call(c, arith_of(c, slf).0, b"+", m) };
            if a.is_empty() {
                if !pos { return Ok(Some(NIL)); }
                q.set(1, call(c, q.get(0), b"-", one)?);
                return Ok(Some(lastv(c, q.get(1))?));
            }
            let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
            if n < 0 { return arg_err(c, "negative array size"); }
            q.set(3, c.int_from_i64(n));
            if !call(c, q.get(0), b">", q.get(3))?.truthy() { q.set(3, q.get(0)); }
            let cntv = q.get(3);
            if !cntv.is_fixnum() || cntv.as_fix() >= 1 << 60 { return arg_err(c, "array size too big"); }
            let cnt = cntv.as_fix();
            if cnt > 1 << 31 { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
            q.set(2, c.ary_new());
            q.set(1, call(c, q.get(0), b"-", q.get(3))?);
            for _ in 0..cnt { let v = lastv(c, q.get(1))?; c.ary_push(q.get(2), v); q.set(1, call(c, q.get(1), b"+", one)?); }
            Ok(Some(q.get(2)))
        })?;
        if let Some(r) = r { return Ok(r); }
    }
    let all = collect_all(c, slf)?;
    funcall(c, all, intern(b"last"), &a.vals(c), blk)
});
cfa!(arith_first, |c, a, b| {
    a.check_argc(c, 0, 1)?;
    if !a.is_empty() && is_arith_seq(c, a.recv().v(c)) { if let Some(r) = arith_take_nan(c, a.recv().v(c), a.arg(0).v(c))? { return Ok(r); } }
    e_first::call(c, a.recv().v(c), &a.vals(c), b)
});
/// arith_seq_take on Floats with a NaN length: n values `i*step+begin` (NaN), where iterating (Range#step) yields none.
#[cold] #[inline(never)]
fn arith_take_nan(c: &mut Ctx, seq: Value, num: Value) -> Result<Option<Value>, Esc> {
    let (b, e, st, x) = renum(c, seq).arith.unwrap();
    if !(is_float(b) || is_float(e) || is_float(st)) { return Ok(None); }
    let (Some(beg), Some(unit)) = (c.num_to_f64(b), c.num_to_f64(st)) else { return Ok(None) };
    let end = if e == NIL { if unit < 0.0 { f64::NEG_INFINITY } else { f64::INFINITY } } else { let Some(v) = c.num_to_f64(e) else { return Ok(None) }; v };
    if !crate::builtins::numeric_methods::float_step_size(beg, end, unit, x).is_nan() { return Ok(None); }
    let n = crate::builtins::numeric_methods::num_to_long(c, num)?;
    if n < 0 { return arg_err(c, "attempt to take negative size"); }
    let out = c.ary_new();
    crate::args::rooted(c, out, |c, out| {
        for i in 0..n { let d = i as f64 * unit + beg; let v = c.float_new(d); c.ary_push(out.get(), v); }
        Ok(Some(out.get()))
    })
}

#[cold] #[inline(never)]
fn arith_nodup(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> { type_err(c, format!("allocator undefined for {}", class_path(c, klass))) }
pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if let Some(&e) = c.data::<REnum>(v) {
        // enumerator_init_copy
        if crate::builtins::inherits(c, obj_klass(v), c.vm().c_arith_seq.get()) { return arith_nodup(c, obj_klass(v)); }
        if e.lz & crate::builtins::lazy::LZ_UNINIT != 0 { return Err(uninit_err(c)); }
        if crate::fiber::enum_fiber_live(c, v) { return type_err(c, "can't copy execution context"); }
        let lz = if e.procs != NIL { e.lz | crate::builtins::lazy::LZ_DUP } else { e.lz };
        // the copy's fields are read again after the allocation: `e` is stale once it moved something
        let n = c.park(1, |c, p| {
            p.set(0, v);
            let n = c.alloc(obj_klass(p.get(0)), Body::Data(Box::new(REnum { buf: NIL, pos: 0, fiber: NIL, lz, look: UNDEF, feed: UNDEF, stop: NIL, ..e })));
            let e2 = *c.data::<REnum>(p.get(0)).expect("an Enumerator");
            *renum_mut(c, n) = REnum { buf: NIL, pos: 0, fiber: NIL, lz, look: UNDEF, feed: UNDEF, stop: NIL, ..e2 };
            Ok(n)
        })?;
        return Ok(Some(n));
    }
    Ok(None)
}
/// Enumerator::Product#initialize: the subclass keeps its own state, so it is no longer "uninitialized".
pub fn mark_inited(c: &mut Ctx, v: Value) {
    if c.data::<REnum>(v).is_some() { let e = renum_mut(c, v); e.lz &= !crate::builtins::lazy::LZ_UNINIT; }
}
pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    if crate::builtins::inherits(c, klass, c.vm().c_enumerator.get()) {
        if crate::builtins::inherits(c, klass, c.vm().c_arith_seq.get()) { return type_err(c, format!("allocator undefined for {}", class_path(c, klass))); }
        let chain = crate::builtins::inherits(c, klass, c.vm().c_chain.get());   // before the allocation: klass is not read after it
        let e = new_enum(c, klass, NIL, s::each, &[], NIL);
        renum_mut(c, e).init = false;
        if !chain { renum_mut(c, e).lz = crate::builtins::lazy::LZ_UNINIT; }   // Chain has its own state, set by Chain.new
        return Ok(Some(e));
    }
    Ok(None)
}

/// The classes `init` defines, for the Vm.
pub struct Classes { pub enumerator: Value, pub yielder: Value, pub generator: Value, pub lazy: Value, pub chain: Value, pub arith_seq: Value }
/// `e` is Enumerator, already marked as having no allocator (its subclasses inherit that).
pub fn init(c: &mut Ctx, e: Value, object: Value, enumerable: Value) -> Classes {
    include_module(c, e, enumerable);
    let k = Classes { enumerator: e, yielder: define_class_under(c, e, "Yielder", object), generator: define_class_under(c, e, "Generator", object),
                      lazy: define_class_under(c, e, "Lazy", e), chain: define_class_under(c, e, "Chain", e), arith_seq: define_class_under(c, e, "ArithmeticSequence", e) };
    define_private_cfunc(c, e, "initialize", e_initialize, -1);
    for k in [e, k.generator, k.chain] { define_private_cfunc(c, k, "initialize_copy", crate::builtins::object::k_init_copy, 1); }
    define_cfunc(c, e, "each", e_each, -1);
    define_cfunc(c, e, "with_index", e_with_index, -1);
    define_cfunc(c, e, "each_with_index", e_each_with_index, 0);
    define_cfunc(c, e, "with_object", e_with_object, 1);
    define_cfunc(c, e, "each_with_object", e_with_object, 1);
    define_cfunc(c, e, "next", e_next, 0);
    define_cfunc(c, e, "peek", e_peek, 0);
    define_cfunc(c, e, "next_values", e_next_values, 0);
    define_cfunc(c, e, "peek_values", e_peek_values, 0);
    define_cfunc(c, e, "feed", e_feed, 1);
    define_cfunc(c, e, "rewind", e_rewind, 0);
    define_cfunc(c, e, "size", e_size, 0);
    define_cfunc(c, e, "inspect", e_inspect, 0);
    let y = k.yielder;
    define_singleton_cfunc(c, y, "new", y_s_new, 0);
    define_cfunc(c, y, "yield", y_yield, -1);
    define_cfunc(c, y, "<<", y_ltlt, 1);
    define_cfunc(c, y, "to_proc", y_to_proc, 0);
    let a = k.arith_seq;
    define_cfunc(c, a, "begin", arith_begin, 0);
    define_cfunc(c, a, "end", arith_end, 0);
    define_cfunc(c, a, "step", arith_step, 0);
    define_cfunc(c, a, "exclude_end?", arith_excl, 0);
    define_cfunc(c, a, "==", arith_eq, 1);
    define_cfunc(c, a, "===", arith_eq, 1);
    define_cfunc(c, a, "eql?", arith_eq, 1);
    define_cfunc(c, a, "hash", arith_hash, 0);
    define_cfunc(c, a, "last", arith_last, -1);
    define_cfunc(c, a, "first", arith_first, -1);
    // CRuby: each / inspect / size are ArithmeticSequence's own; to_a / entries are Enumerable's
    define_cfunc(c, a, "each", e_each, -1);
    define_cfunc(c, a, "inspect", e_inspect, 0);
    define_cfunc(c, a, "size", e_size, 0);
    let sa = singleton_class(c, a);
    crate::builtins::object::undef_method(c, sa, intern(b"new")).expect("ArithmeticSequence.new");
    k
}
fn num_obj(c: &Ctx, v: Value) -> bool { crate::numeric::is_numeric(v) || (v.is_heap() && is_kind_of(c, v, c.vm().c_numeric.get())) }
