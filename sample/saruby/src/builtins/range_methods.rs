// Range, on the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::array::*;
use crate::args::Rooted;
use crate::builtins::kernel::*;
use crate::range::*;
use crate::string::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;
use crate::cfa;

/// RANGE_FL_INIT (a bit of the exception-only FL_PRIVATE_CALL); a range with an end is initialized too
const FL_RANGE_INIT: u32 = crate::object::FL_PRIVATE_CALL;
cfa!(r_initialize, |c, a, blk| {
    let slf = a.recv();
    a.check_argc(c, 2, 3)?;
    // range_modify
    check_frozen(c, slf.v(c))?;
    let (b0, e0, _) = c.range(slf.v(c));
    if obj_flags(slf.v(c)) & FL_RANGE_INIT != 0 || b0 != NIL || e0 != NIL {
        let e = make_name_error(c, c.vm().c_name_error.get(), "'initialize' called twice", Value::sym(s::initialize), slf.v(c))?;
        return Err(raise_exc(c, e));
    }
    range_check(c, a.arg(0).v(c), a.arg(1).v(c))?;
    c.range_set(slf.v(c), a.arg(0).v(c), a.arg(1).v(c), a.len() > 2 && a.arg(2).v(c).truthy());
    obj_set_flags(slf.v(c), FL_RANGE_INIT);
    // range.c: RBASIC_CLASS == rb_cRange; instance_eval's own (still empty) singleton class counts as Range
    let k = obj_klass(slf.v(c));
    let kd = c.class(k);
    if k == c.vm().c_range.get() || (kd.is_singleton && kd.superclass == c.vm().c_range.get() && kd.mtbl.is_empty() && kd.includes.is_empty() && kd.prepends.is_empty() && kd.consts.is_empty()) { obj_set_flags(slf.v(c), FL_FROZEN); }
    Ok(NIL)
});
cfa!(r_begin, |c, a, blk| Ok(c.range_parts(a.recv().v(c)).0));
cfa!(r_end, |c, a, blk| Ok(c.range_parts(a.recv().v(c)).1));
cfa!(r_excl, |c, a, blk| Ok(Value::bool(c.range_parts(a.recv().v(c)).2)));
fn int_end(c: &mut Ctx, e: Value) -> Result<Option<i64>, Esc> {
    if e.is_fixnum() { return Ok(Some(e.as_fix())); }
    if is_float(e) { let f = float_val(e); if f.is_infinite() && f > 0.0 { return Ok(None); } return Ok(Some(f.floor() as i64)); }
    if e == NIL { return Ok(None); }
    Ok(Some(crate::builtins::numeric_methods::num_to_long(c, e)?))
}
// the receiver is read from its root after every GC point
fn range_each_r(c: &mut Ctx, slf: impl Rooted, mut f: impl FnMut(&mut Ctx, Value) -> Result<bool, Esc>) -> Result<(), Esc> {
    let (b, e, excl) = c.range_parts(slf.v(c));
    // Integer..Float is range.c's generic path: rb_check_string_type(beg), then <=> and succ per element
    let generic = is_float(e) && crate::rt::redef(crate::rt::R_INT_CMP | crate::rt::R_INT_SUCC | crate::rt::R_IMM_CONV);
    if b.is_fixnum() && !generic && (e.is_fixnum() || e == NIL || is_float(e)) {
        let mut i = b.as_fix();
        let last = int_end(c, e)?;
        let excl = excl && e.is_fixnum() || (is_float(e) && excl && float_val(e).fract() == 0.0);
        loop {
            if let Some(l) = last { if if excl { i >= l } else { i > l } { break; } }
            let v = if Value::fixable(i) { Value::fix(i) } else { c.int_from_i64(i) };   // an endless walk passes 2**62
            if !f(c, v)? { break; }
            i += 1;
        }
        return Ok(());
    }
    if b.is_sym() && e.is_sym() {
        // Symbol ranges iterate like their String forms (String#upto)
        let (bb, eb) = (crate::symbol::sym_bytes(b.as_sym()).to_vec(), crate::symbol::sym_bytes(e.as_sym()).to_vec());
        if bb.len() == 1 && eb.len() == 1 && bb[0] < 0x80 && eb[0] < 0x80 {
            let (lo, hi) = (bb[0], if excl { eb[0] as i32 - 1 } else { eb[0] as i32 });
            let mut ch = lo as i32;
            while ch <= hi { if !f(c, Value::sym(intern(&[ch as u8])))? { break; } ch += 1; }
            return Ok(());
        }
        // the two Strings and the collected Array parked (made one after another)
        return c.park(3, |c, q| {
            q.set(0, c.str_new(&bb));
            q.set(1, c.str_new(&eb));
            q.set(2, c.ary_new());
            let collect = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| { c.ary_push(d, args[0]); Ok(NIL) }), q.get(2));
            let ev = if excl { TRUE } else { FALSE };
            funcall(c, q.get(0), s::upto, &[q.get(1), ev], &collect)?;
            for i in 0..c.ary_len(q.get(2)) { let v = Value::sym(intern(c.str_bytes(c.ary_get(q.get(2), i)))); if !f(c, v)? { break; } }
            Ok(())
        });
    }
    if is_string(b) && (is_string(e) || e == NIL) {
        if e == NIL {
            let mut cur = c.str_bytes(b).to_vec();
            loop { let s2 = c.str_new(&cur); if !f(c, s2)? { return Ok(()); } cur = succ_bytes(&cur); }
        }
        let (bb, eb) = (c.str_bytes(b).to_vec(), c.str_bytes(e).to_vec());
        if bb.len() == 1 && eb.len() == 1 && bb[0] < 0x80 && eb[0] < 0x80 {
            let (lo, hi) = (bb[0] as i32, if excl { eb[0] as i32 - 1 } else { eb[0] as i32 });
            let mut ch = lo;
            while ch <= hi { let b1 = c.range_parts(slf.v(c)).0; let s1 = c.str_new_like(b1, vec![ch as u8]); if !f(c, s1)? { break; } ch += 1; }
            return Ok(());
        }
        return c.park(1, |c, q| {
            q.set(0, c.ary_new());
            let collect = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| { c.ary_push(d, args[0]); Ok(NIL) }), q.get(0));
            let ev = if excl { TRUE } else { FALSE };
            let (b, e, _) = c.range_parts(slf.v(c));
            funcall(c, b, s::upto, &[e, ev], &collect)?;
            for i in 0..c.ary_len(q.get(0)) { let v = c.ary_get(q.get(0), i); if !f(c, v)? { break; } }
            Ok(())
        });
    }
    if generic && respond_to(c, b, s::to_str, true) {
        let b = c.range_parts(slf.v(c)).0;
        let tmp = funcall(c, b, s::to_str, &[], Blk::NONE)?;
        if is_string(tmp) {
            return c.park(2, |c, q| {
                q.set(0, tmp);
                q.set(1, c.ary_new());
                let collect = Block::cfunc(c, |c, a, _b, _o| a.with_vals(c, |c, d, args| { c.ary_push(d, args[0]); Ok(NIL) }), q.get(1));
                let ev = if excl { TRUE } else { FALSE };
                let e = c.range_parts(slf.v(c)).1;
                funcall(c, q.get(0), s::upto, &[e, ev], &collect)?;
                for i in 0..c.ary_len(q.get(1)) { let v = c.ary_get(q.get(1), i); if !f(c, v)? { break; } }
                Ok(())
            });
        }
    }
    let (b, e, _) = c.range_parts(slf.v(c));
    if b == NIL || is_float(b) { return type_err(c, format!("can't iterate from {}", class_path(c, real_class_of(c, b)))); }
    if !respond_to(c, b, s::succ, true) { return type_err(c, format!("can't iterate from {}", class_path(c, real_class_of(c, b)))); }
    let _ = e;
    // range_each_func: no #succ past the end
    c.park(1, |c, q| {
        q.set(0, c.range_parts(slf.v(c)).0);
        loop {
            let mut last = false;
            let e = c.range_parts(slf.v(c)).1;
            if e != NIL {
                let v = r_less(c, q.get(0), e)?;
                if v > 0 || (excl && v == 0) { break; }
                last = v == 0;
            }
            if !f(c, q.get(0))? || last { break; }
            let n = funcall(c, q.get(0), s::succ, &[], std::ptr::null())?;
            q.set(0, n);
        }
        Ok(())
    })
}
pub fn range_each(c: &mut Ctx, slf: Value, f: impl FnMut(&mut Ctx, Value) -> Result<bool, Esc>) -> Result<(), Esc> {
    crate::args::rooted(c, slf, |c, r| range_each_r(c, r, f))
}
// Range#each is identified by its entry (vm.ids.r_each.get()), not by function pointer
/// The loop of Range#each over fixnums, yielding through `y` (inline_iter.rs); None: other bounds.
#[inline(always)]
/// Range#each over fixnums; the receiver's root `slf` (a baked site's staged slot) read again for the result.
pub fn r_each_loop(c: &mut Ctx, slf: impl Rooted, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> Option<RV> {
    let (b, e, excl) = c.range_parts(slf.v(c));
    if !b.is_fixnum() || !e.is_fixnum() { return None; }
    let mut i = b.as_fix(); let l = e.as_fix();
    let l = if excl { l - 1 } else { l };
    while i <= l { if let Err(e) = y(c, &[Value::fix(i)]) { return Some(Err(e)); } i += 1; }
    Some(Ok(slf.v(c)))
}
cfa!(r_each, |c, a, blk| {
    let slf = a.recv();
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, slf.v(c), s::each, &a.vals(c)); }
    let mut bl = BlockLoop::new(c, blk, 1);
    if let Some(r) = r_each_loop(c, slf, &mut |c, y| bl.step(c, y)) { return r; }
    range_each_r(c, slf, |c, v| { yield1(c, blk, v)?; Ok(true) })?;
    Ok(slf.v(c))
});
fn cant_iterate<T>(c: &mut Ctx, v: Value) -> Result<T, Esc> { type_err(c, format!("can't iterate from {}", class_path(c, real_class_of(c, v)))) }
fn discrete(c: &mut Ctx, v: Value) -> bool { v.is_fixnum() || respond_to(c, v, s::succ, false) }
fn is_numeric_obj(c: &Ctx, v: Value) -> bool { crate::numeric::is_numeric(v) || (v.is_heap() && is_kind_of(c, v, c.vm().c_numeric.get())) }
/// range_reverse_size
fn reverse_size(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV { a.with_vals(c, |c, slf, _a| {
    let (b, e, x) = c.range_parts(slf);
    if e == NIL { return cant_iterate(c, e); }
    if is_integer(b) { if is_numeric_obj(c, e) { return crate::builtins::numeric_methods::interval_step_size(c, b, e, Value::fix(1), x); } return cant_iterate(c, e); }
    if b == NIL { if is_integer(e) { return Ok(c.float_new(f64::INFINITY)); } return cant_iterate(c, e); }
    if !discrete(c, b) { return cant_iterate(c, e); }
    Ok(NIL)
}) }
cfa!(r_reverse_each, |c, a, blk| {
    let slf = a.recv();
    if blk.is_null() { let sz = crate::builtins::numeric_methods::size_proc(c, reverse_size, slf.v(c)); return crate::builtins::enumerator::enum_for(c, slf.v(c), intern(b"reverse_each"), &a.vals(c), sz); }
    let (b, e, excl) = c.range_parts(slf.v(c));
    if e.is_fixnum() && (b.is_fixnum() || b == NIL) {
        let mut i = if excl { e.as_fix() - 1 } else { e.as_fix() };
        loop { if b != NIL && i < b.as_fix() { break; } yield1(c, blk, Value::fix(i))?; i -= 1; }
        return Ok(slf.v(c));
    }
    if e == NIL { return type_err(c, format!("can't iterate from {}", class_path(c, real_class_of(c, e)))); }
    if is_integer(e) && (is_integer(b) || b == NIL) {
        // bignum bounds: count down as range.c does, without building the array
        use crate::bignum::BigInt;
        let one = BigInt::from_i64(1);
        let mut cur = c.to_big(e);
        if excl { cur = cur.sub(&one); }
        let lo = if b == NIL { None } else { Some(c.to_big(b)) };
        loop {
            if let Some(l) = &lo { if cur.cmp(l) == std::cmp::Ordering::Less { break; } }
            let v = c.big_to_value(cur.clone());
            yield1(c, blk, v)?;
            cur = cur.sub(&one);
        }
        return Ok(slf.v(c));
    }
    c.park(1, |c, p| {
        p.set(0, r_to_a::call(c, slf.v(c), &[], Blk::NONE)?);
        let n = c.ary_len(p.get(0));
        for i in (0..n).rev() { let v = c.ary_get(p.get(0), i); yield1(c, blk, v)?; }
        Ok(())
    })?;
    Ok(slf.v(c))
});
cfa!(r_to_a, |c, a, blk| {
    let slf = a.recv();
    let (_, e, _) = c.range_parts(slf.v(c));
    if e == NIL { return err(c, c.vm().c_range_error.get(), "cannot convert endless range to an array"); }
    // range_to_a is Enumerable#to_a: a redefined or subclass #each is called
    if (obj_klass(slf.v(c)) != c.vm().c_range.get() || crate::rt::redef(crate::rt::R_RANGE_EACH)) && crate::builtins::enum_native::each_overridden(c, slf.v(c), r_each) {
        return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "to_a", &a.vals(c), blk);
    }
    // the result parked: range_each allocates (Bignum / String steps)
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        range_each_r(c, slf, |c, v| { c.ary_push(q.get(0), v); Ok(true) })?;
        Ok(q.get(0))
    })
});
// range_size
cfa!(r_size, |c, a, blk| {
    let (b, e, excl) = c.range_parts(a.recv().v(c));
    if b.is_fixnum() && e.is_fixnum() { let n = e.as_fix() - b.as_fix() + if excl { 0 } else { 1 }; return Ok(Value::fix(n.max(0))); }
    if is_integer(b) {
        if is_numeric_obj(c, e) { return crate::builtins::numeric_methods::interval_step_size(c, b, e, Value::fix(1), excl); }
        if e == NIL { return Ok(c.float_new(f64::INFINITY)); }
    }
    if !discrete(c, b) { return cant_iterate(c, b); }
    Ok(NIL)
});
cfa!(r_count, |c, a, blk| {
    let slf = a.recv();
    if a.is_empty() && blk.is_null() {
        let (b, e, _) = c.range_parts(slf.v(c));
        if e == NIL || (b == NIL && e != NIL) { return Ok(c.float_new(f64::INFINITY)); }
        if is_integer(b) { return r_size::call(c, slf.v(c), &[], blk); }
    }
    crate::builtins::enum_native::call_enumerable(c, slf.v(c), "count", &a.vals(c), blk)   // range_count: rb_call_super
});
/// range.c r_less: <=> as -1/0/1, or i64::MAX when incomparable (nil).
fn r_less(c: &mut Ctx, a: Value, b: Value) -> Result<i64, Esc> {
    if a.is_fixnum() && b.is_fixnum() && !crate::rt::redef(crate::rt::R_INT_CMP) { return Ok(a.as_fix().cmp(&b.as_fix()) as i64); }
    c.park(2, |c, p| {
        p.set(0, a); p.set(1, b);
        let r = funcall(c, p.get(0), s::cmp, &[p.get(1)], std::ptr::null())?;
        if r == NIL { return Ok(i64::MAX); }
        crate::builtins::array_methods::cmp_result(c, r, p.get(0), p.get(1))
    })
}
/// range.c r_cover_p.
fn cover_in(c: &mut Ctx, b: Value, e: Value, excl: bool, v: Value) -> Result<bool, Esc> {
    // Fixnum / nil only: no call, so nothing to park
    if (b == NIL || b.is_fixnum()) && (e == NIL || e.is_fixnum()) && v.is_fixnum() && !crate::rt::redef(crate::rt::R_INT_CMP) {
        let x = v.as_fix();
        return Ok((b == NIL || b.as_fix() <= x) && (e == NIL || if excl { x < e.as_fix() } else { x <= e.as_fix() }));
    }
    c.park(3, |c, p| {
        p.set(0, b); p.set(1, e); p.set(2, v);
        if b == NIL || r_less(c, p.get(0), p.get(2))? <= 0 {
            if e == NIL || r_less(c, p.get(2), p.get(1))? <= -(excl as i64) { return Ok(true); }
        }
        Ok(false)
    })
}
fn cover(c: &mut Ctx, slf: Value, v: Value) -> Result<bool, Esc> {
    let (b, e, excl) = c.range_parts(slf);
    cover_in(c, b, e, excl, v)
}
/// range.c linear_object_p: Numeric or Time.
fn linear(c: &Ctx, v: Value) -> bool { crate::numeric::is_numeric(v) || (v.is_heap() && (is_kind_of(c, v, c.vm().c_numeric.get()) || is_kind_of(c, v, c.vm().c_time.get()))) }
cfa!(r_include, |c, a, blk| {
    let (slf, v) = (a.recv(), a.arg(0));
    a.check_argc(c, 1, 1)?;
    let (b, e, excl) = c.range_parts(slf.v(c));
    let cond = b.is_fixnum() || e.is_fixnum() || linear(c, b) || linear(c, e)
        || crate::builtins::random::check_to_int(c, b)?.is_some()
        || { let e = c.range_parts(slf.v(c)).1; crate::builtins::random::check_to_int(c, e)?.is_some() };
    if cond {
        let (b, e, excl) = c.range_parts(slf.v(c));
        return Ok(Value::bool(cover_in(c, b, e, excl, v.v(c))?));
    }
    let (b, e, _) = c.range_parts(slf.v(c));
    if is_string(b) && is_string(e) {
        // rb_str_include_range_p
        if v.v(c) == NIL { return Ok(FALSE); }
        let r = c.park(1, |c, p| {
            let sv = if is_string(v.v(c)) { v.v(c) } else if v.v(c).is_heap() && respond_to(c, v.v(c), s::to_str, true) { expect_str(c, v.v(c))? } else { return Ok(false) };
            p.set(0, sv);
            let (b, e, _) = c.range_parts(slf.v(c));
            let (bb, eb, vb) = (c.str_bytes(b).to_vec(), c.str_bytes(e).to_vec(), c.str_bytes(p.get(0)).to_vec());
            if bb.len() == 1 && eb.len() == 1 {
                if vb.len() != 1 { return Ok(false); }
                let (x, y, z) = (bb[0], eb[0], vb[0]);
                if x.is_ascii() && y.is_ascii() && z.is_ascii() { return Ok(x <= y && ((x <= z && z < y) || (!excl && z == y))); }
            }
            let mut found = false;
            range_each_r(c, slf, |c, x| { if crate::builtins::array_methods::rb_eq(c, x, p.get(0))? { found = true; return Ok(false); } Ok(true) })?;
            Ok(found)
        })?;
        return Ok(Value::bool(r));
    }
    if b == NIL && e == NIL && linear(c, v.v(c)) { return Ok(TRUE); }
    if b == NIL || e == NIL { return type_err(c, "cannot determine inclusion in beginless/endless ranges"); }
    // Enumerable#include?
    let mut found = false;
    range_each_r(c, slf, |c, x| { if crate::builtins::array_methods::rb_eq(c, x, v.v(c))? { found = true; return Ok(false); } Ok(true) })?;
    Ok(Value::bool(found))
});
/// range.c r_cover_range_p.
fn cover_range(c: &mut Ctx, slf: impl Rooted, val: impl Rooted) -> Result<bool, Esc> {
    let rd = |c: &Ctx| { let (b, e, x) = c.range_parts(slf.v(c)); let (vb, ve, vx) = c.range_parts(val.v(c)); (b, e, x, vb, ve, vx) };
    let (b, e, _, vb, ve, vx) = rd(c);
    if e != NIL && ve == NIL { return Ok(false); }
    if b != NIL && vb == NIL { return Ok(false); }
    if vb != NIL && ve != NIL && r_less(c, vb, ve)? > (if vx { -1 } else { 0 }) { return Ok(false); }
    let (b, e, excl, vb, _, _) = rd(c);
    if vb != NIL && !cover_in(c, b, e, excl, vb)? { return Ok(false); }
    let (_, e, _, _, ve, _) = rd(c);
    let cmp_end = if ve != NIL && e != NIL {
        let r = funcall(c, e, s::cmp, &[ve], std::ptr::null())?;
        if r == NIL { return Ok(false); }
        c.park(1, |c, p| {
            p.set(0, r);
            let (_, e, _, _, ve, _) = rd(c);
            crate::builtins::array_methods::cmp_result(c, p.get(0), e, ve)
        })?
    } else { r_less(c, e, ve)? };
    if excl == vx { return Ok(cmp_end >= 0); }
    if excl { return Ok(cmp_end > 0); }
    if cmp_end >= 0 { return Ok(true); }
    // val.max, a TypeError counting as "no max"
    let m = match funcall(c, val.v(c), intern(b"max"), &[], std::ptr::null()) {
        Ok(m) => m,
        Err(err) => {
            if c.esc == EscKind::Raise && is_kind_of(c, c.esc_val, c.vm().c_type_error.get()) { c.esc = EscKind::None; NIL } else { return Err(err); }
        }
    };
    if m == NIL { return Ok(false); }
    c.park(1, |c, p| {
        p.set(0, m);
        let e = c.range_parts(slf.v(c)).1;
        Ok(r_less(c, e, p.get(0))? >= 0)
    })
}
cfa!(r_cover, |c, a, blk| {
    a.check_argc(c, 1, 1)?;
    if is_range(a.arg(0).v(c)) { return Ok(Value::bool(cover_range(c, a.recv(), a.arg(0))?)); }
    Ok(Value::bool(cover(c, a.recv().v(c), a.arg(0).v(c))?))
});
cfa!(r_eqq, |c, a, blk| Ok(Value::bool(cover(c, a.recv().v(c), a.arg(0).v(c))?)));
cfa!(r_eq, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if !is_range(o.v(c)) { return Ok(FALSE); }
    let (b1, _, x1) = c.range_parts(slf.v(c)); let (b2, _, x2) = c.range_parts(o.v(c));
    if x1 != x2 || !crate::builtins::array_methods::rb_eq(c, b1, b2)? { return Ok(FALSE); }
    let e1 = c.range_parts(slf.v(c)).1; let e2 = c.range_parts(o.v(c)).1;
    Ok(Value::bool(crate::builtins::array_methods::rb_eq(c, e1, e2)?))
});
cfa!(r_eql, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if !is_range(o.v(c)) { return Ok(FALSE); }
    let (b1, _, x1) = c.range_parts(slf.v(c)); let (b2, _, x2) = c.range_parts(o.v(c));
    if x1 != x2 || !crate::hash::key_eql(c, b1, b2)? { return Ok(FALSE); }
    let e1 = c.range_parts(slf.v(c)).1; let e2 = c.range_parts(o.v(c)).1;
    Ok(Value::bool(crate::hash::key_eql(c, e1, e2)?))
});
cfa!(r_hash, |c, a, blk| {
    let slf = a.recv();
    let b = c.range_parts(slf.v(c)).0;
    let hb = crate::hash::key_hash(c, b)?;
    let e = c.range_parts(slf.v(c)).1;
    let he = crate::hash::key_hash(c, e)?;
    let x = c.range_parts(slf.v(c)).2;
    let h = crate::astrust::hash_merge(crate::astrust::hash_merge(hb, he), (x as u64) << 24);
    Ok(Value::fix((h >> 2) as i64))
});
/// range_to_s / inspect_range: the encodings follow the parts (rb_str_dup + rb_str_append).
fn range_to_s(c: &mut Ctx, slf: impl Rooted, insp: bool) -> RV {
    let (b, e, x) = c.range_parts(slf.v(c));
    let f = |c: &mut Ctx, v: Value| -> RV { if insp { crate::builtins::kernel::inspect_value(c, v) } else { crate::rt::srb_tostr(c, v) } };
    let acc = if !insp || b != NIL || e == NIL { let s = f(c, b)?; c.str_dup(s) } else { c.str_new_enc(b"", ENC_BINARY) };
    obj_set_klass(acc, c.vm().c_string.get());
    c.rstring_mut(acc).b.extend_from_slice(if x { b"..." } else { b".." });
    if insp && b != NIL && e == NIL { return Ok(acc); }
    // the first part parked while the second is converted
    c.park(1, |c, p| { p.set(0, acc); let e = c.range_parts(slf.v(c)).1; let s = f(c, e)?; crate::string::str_append_str(c, p.get(0), s)?; Ok(p.get(0)) })
}
cfa!(r_to_s, |c, a, blk| range_to_s(c, a.recv(), false));
cfa!(r_inspect, |c, a, blk| range_to_s(c, a.recv(), true));
cfa!(r_first, |c, a, blk| { if a.len() > 1 { return argc_err(c, a.len(), 1, 1); }
    let slf = a.recv();
    let (b, _, _) = c.range_parts(slf.v(c));
    if b == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the first element of beginless range"); }
    if a.is_empty() { return Ok(b); }
    let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative array size (or size too big)"); }
    if n >= 1 << 60 { return arg_err(c, "array size too big"); }
    // CRuby allocates the n-slot Array first; a size no heap can hold fails there (not by walking the Range)
    if n > 1 << 31 { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    c.park(1, |c, p| {
        p.set(0, c.ary_new());
        if n == 0 { return Ok(p.get(0)); }
        range_each_r(c, slf, |c, v| { c.ary_push(p.get(0), v); Ok((c.ary_len(p.get(0)) as i64) < n) })?;
        Ok(p.get(0))
    })
});
cfa!(r_last, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let slf = a.recv();
    let (b, e, x) = c.range_parts(slf.v(c));
    if e == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the last element of endless range"); }
    if a.is_empty() {
        return Ok(e);
    }
    // rb_int_range_last: counted back from the end, never materialized
    let each_user = (obj_klass(slf.v(c)) != c.vm().c_range.get() || crate::rt::redef(crate::rt::R_RANGE_EACH)) && crate::builtins::enum_native::each_overridden(c, slf.v(c), r_each);
    if a.len() == 1 && is_integer(b) && is_integer(e) && !each_user {
        // 0 last, 1 len, 2 count, 3 cur, 4 out
        return c.park(5, |c, p| {
            let (zero, one) = (Value::fix(0), Value::fix(1));
            let (_, e, x) = c.range_parts(slf.v(c));
            p.set(0, if x { funcall(c, e, s::minus, &[one], std::ptr::null())? } else { e });
            let b = c.range_parts(slf.v(c)).0;
            let span = funcall(c, p.get(0), s::minus, &[b], std::ptr::null())?;
            p.set(1, funcall(c, span, s::plus, &[one], std::ptr::null())?);
            if !funcall(c, p.get(1), intern(b">"), &[zero], std::ptr::null())?.truthy() { return Ok(c.ary_new()); }
            let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
            if n < 0 { return arg_err(c, "negative array size"); }
            let nv = c.int_from_i64(n);
            p.set(2, nv);
            let bigger = funcall(c, p.get(1), intern(b">"), &[p.get(2)], std::ptr::null())?.truthy();
            if !bigger { p.set(2, p.get(1)); }
            let cntv = p.get(2);
            if !cntv.is_fixnum() || cntv.as_fix() >= 1 << 60 { return arg_err(c, "array size too big"); }
            let cnt = cntv.as_fix();
            if cnt > 1 << 31 { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
            let back = funcall(c, p.get(2), s::minus, &[one], std::ptr::null())?;
            p.set(3, funcall(c, p.get(0), s::minus, &[back], std::ptr::null())?);
            p.set(4, c.ary_new());
            for _ in 0..cnt { c.ary_push(p.get(4), p.get(3)); let nx = funcall(c, p.get(3), s::plus, &[one], std::ptr::null())?; p.set(3, nx); }
            Ok(p.get(4))
        });
    }
    let arr = r_to_a::call(c, slf.v(c), &[], Blk::NONE)?;
    let _ = (b, x);
    funcall(c, arr, intern(b"last"), &a.vals(c), std::ptr::null())
});
cfa!(r_min, |c, a, blk| {
    let slf = a.recv();
    let (b, e, x) = c.range_parts(slf.v(c));
    if b == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the minimum of beginless range"); }
    if !blk.is_null() || !a.is_empty() {
        if a.len() > 1 && !blk.is_null() { return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "min", &a.vals(c), blk); }   // rb_call_super
        a.check_argc(c, 0, 1)?;
        if let Some(n) = a.get(0) { if n.v(c) != NIL { let nn = crate::builtins::numeric_methods::num_to_long(c, n.v(c))?; if nn < 0 { return arg_err(c, "negative array size (or size too big)"); } if nn >= 1 << 60 { return arg_err(c, "array size too big"); } } }
        if blk.is_null() { return r_first::call(c, slf.v(c), &a.vals(c), blk); }
        let e = c.range_parts(slf.v(c)).1;
        if e == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the minimum of endless range with custom comparison method"); }
        return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "min", &a.vals(c), blk);
    }
    if e == NIL { return Ok(b); }
    let r = funcall(c, b, s::cmp, &[e], std::ptr::null())?;
    if r == NIL || r.as_fix() > 0 || (x && r.as_fix() == 0) { return Ok(NIL); }
    Ok(c.range_parts(slf.v(c)).0)
});
cfa!(r_max, |c, a, blk| {
    let slf = a.recv();
    let (b, e, x) = c.range_parts(slf.v(c));
    if e == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the maximum of endless range"); }
    if !blk.is_null() || !a.is_empty() {
        if a.len() > 1 && !blk.is_null() { return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "max", &a.vals(c), blk); }   // rb_call_super
        a.check_argc(c, 0, 1)?;
        if let Some(n) = a.get(0) { if n.v(c) != NIL { let nn = crate::builtins::numeric_methods::num_to_long(c, n.v(c))?; if nn < 0 { return arg_err(c, "negative array size (or size too big)"); } if nn >= 1 << 60 { return arg_err(c, "array size too big"); } if nn > 1 << 31 && blk.is_null() { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); } } }
        let (b, e, x) = c.range_parts(slf.v(c));
        if blk.is_null() && e.is_fixnum() && (b == NIL || b.is_fixnum()) {
            let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
            let out = c.ary_new();
            let mut i = if x { e.as_fix() - 1 } else { e.as_fix() };
            while (c.ary_len(out) as i64) < n && (b == NIL || i >= b.as_fix()) { c.ary_push(out, Value::fix(i)); i -= 1; }
            return Ok(out);
        }
        // a Bignum end: counted down from it, not iterated up to it
        if blk.is_null() && is_integer(e) && (b == NIL || is_integer(b)) {
            let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
            // 0 out, 1 i
            return c.park(2, |c, p| {
                p.set(0, c.ary_new());
                let one = Value::fix(1);
                let (_, e, x) = c.range_parts(slf.v(c));
                p.set(1, if x { funcall(c, e, s::minus, &[one], std::ptr::null())? } else { e });
                while (c.ary_len(p.get(0)) as i64) < n {
                    let b = c.range_parts(slf.v(c)).0;
                    if b != NIL && !funcall(c, p.get(1), intern(b">="), &[b], std::ptr::null())?.truthy() { break; }
                    c.ary_push(p.get(0), p.get(1));
                    let nx = funcall(c, p.get(1), s::minus, &[one], std::ptr::null())?;
                    p.set(1, nx);
                }
                Ok(p.get(0))
            });
        }
        if b == NIL && !blk.is_null() { return err(c, c.vm().c_range_error.get(), "cannot get the maximum of beginless range with custom comparison method"); }
        if b == NIL { return type_err(c, "can't iterate from NilClass"); }
        return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "max", &a.vals(c), blk);
    }
    // range_max: an exclusive non-numeric range is iterated
    if x && !crate::numeric::is_numeric(e) {
        if b == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the maximum of beginless range with custom comparison method"); }
        return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "max", &a.vals(c), blk);
    }
    let r = if b == NIL { -1 } else { let r = funcall(c, b, s::cmp, &[e], std::ptr::null())?; if r == NIL { return Ok(NIL); } r.as_fix() };
    if r > 0 { return Ok(NIL); }
    let (b, e, x) = c.range_parts(slf.v(c));
    if x {
        if !is_integer(e) { return type_err(c, "cannot exclude non Integer end value"); }
        if r == 0 { return Ok(NIL); }
        if b != NIL && !is_integer(b) { return type_err(c, "cannot exclude end value with non Integer begin value"); }
        if e.is_fixnum() { return Ok(Value::fix(e.as_fix() - 1)); }
        return funcall(c, e, s::minus, &[Value::fix(1)], std::ptr::null());
    }
    Ok(e)
});
cfa!(r_minmax, |c, a, blk| {
    let slf = a.recv();
    if !blk.is_null() {
        let (b, e, _) = c.range_parts(slf.v(c));
        if b == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the minimum of beginless range"); }
        if e == NIL { return err(c, c.vm().c_range_error.get(), "cannot get the maximum of endless range"); }
        return crate::builtins::enum_native::call_enumerable(c, slf.v(c), "minmax", &a.vals(c), blk);
    }
    c.park(1, |c, p| {
        p.set(0, r_min::call(c, slf.v(c), &[], Blk::NONE)?);
        let hi = r_max::call(c, slf.v(c), &[], Blk::NONE)?;
        Ok(c.ary_new_from(&[p.get(0), hi]))
    })
});
cfa!(r_sum, |c, a, blk| {
    let slf = a.recv();
    let (b, e, x) = c.range_parts(slf.v(c));
    // the initial value, read at its use (an allocation precedes it)
    let init = |c: &Ctx| if a.is_empty() { Value::fix(0) } else { a.arg(0).v(c) };
    if blk.is_null() && b.is_fixnum() && e.is_fixnum() {
        let lo = b.as_fix() as i128; let hi = (if x { e.as_fix() - 1 } else { e.as_fix() }) as i128;
        if hi < lo { return Ok(init(c)); }
        let s2 = (lo + hi) * (hi - lo + 1) / 2;
        return c.park(1, |c, p| {
            p.set(0, c.int_from_i128(s2));
            let init = init(c);
            // int_range_sum: rb_int_plus, no call of a redefined Integer#+
            if is_integer(init) { return crate::builtins::numeric_methods::int_plus::call(c, init, &[p.get(0)], Blk::NONE); }
            funcall(c, init, s::plus, &[p.get(0)], std::ptr::null())
        });
    }
    if blk.is_null() && is_integer(b) && is_integer(e) {
        // int_range_sum with a bignum end: (hi - lo + 1) * (hi + lo) / 2
        use crate::bignum::BigInt;
        let (lo, mut hi) = (c.to_big(b), c.to_big(e));
        if x { hi = hi.sub(&BigInt::from_i64(1)); }
        if hi.cmp(&lo) == std::cmp::Ordering::Less { return Ok(init(c)); }
        let s2 = hi.sub(&lo).add(&BigInt::from_i64(1)).mul(&hi.add(&lo)).divmod(&BigInt::from_i64(2)).0;
        return c.park(1, |c, p| {
            p.set(0, c.big_to_value(s2));
            let init = init(c);
            if is_integer(init) { return crate::builtins::numeric_methods::int_plus::call(c, init, &[p.get(0)], Blk::NONE); }
            funcall(c, init, s::plus, &[p.get(0)], std::ptr::null())
        });
    }
    let arr = r_to_a::call(c, slf.v(c), &[], Blk::NONE)?;
    crate::builtins::array_methods::a_sum::call(c, arr, &a.vals(c), blk)
});
// range_step of range.c (3.4+): numeric ranges step either way, others need a step that moves toward the end.
cfa!(r_step, |c, a, blk| {
    let slf = a.recv();
    let rd = |c: &Ctx| c.range_parts(slf.v(c));
    // the step (1 when absent), read at its use
    let stv = |c: &Ctx| match a.get(0) { Some(v) => v.v(c), None => Value::fix(1) };
    let (b, e, _) = rd(c);
    let numk = c.vm().c_numeric.get();
    let isnum = |c: &Ctx, v: Value| v.is_fixnum() || v.is_flonum() || (v.is_heap() && is_kind_of(c, v, numk));
    let (b_num, e_num) = (isnum(c, b), isnum(c, e));
    let str_b = is_string(b);
    // rb_check_string_type(b): a numeric begin that answers to_str is asked too
    if b_num && crate::rt::conv_target(b) && respond_to(c, b, s::to_str, true) { funcall(c, b, s::to_str, &[], std::ptr::null())?; }
    a.check_argc(c, 0, 1)?;
    let (b, e, _) = rd(c);
    if a.is_empty() && !(b_num || str_b || b.is_sym() || (b == NIL && e_num)) { return arg_err(c, "step is required for non-numeric ranges"); }
    let st_num = isnum(c, stv(c));
    if st_num && b_num && funcall(c, stv(c), s::eq, &[Value::fix(0)], std::ptr::null())?.truthy() { return arg_err(c, "step can't be 0"); }
    let (b, e, x) = rd(c);
    if blk.is_null() {
        if st_num && ((b_num && (e == NIL || e_num)) || (b == NIL && e_num)) {
            return crate::builtins::enumerator::arith_seq_from(c, slf.v(c), b, e, stv(c), x, mid_of(&a.vals(c)), &a.vals(c));
        }
        if b == NIL { return arg_err(c, "#step for non-numeric beginless ranges is meaningless"); }
        return crate::builtins::enumerator::enum_for(c, slf.v(c), mid_of(&a.vals(c)), &a.vals(c), NIL);
    }
    if b == NIL { return arg_err(c, "#step iteration for beginless ranges is meaningless"); }
    if b.is_fixnum() && e == NIL && stv(c).is_fixnum() {
        return c.park(1, |c, p| -> RV {
            p.set(0, b);
            loop { yield1(c, blk, p.get(0))?; let n = funcall(c, p.get(0), s::plus, &[stv(c)], std::ptr::null())?; p.set(0, n); }
        });
    }
    if b.is_fixnum() && e.is_fixnum() && stv(c).is_fixnum() {
        let (mut i, unit) = (b.as_fix() as i128, stv(c).as_fix() as i128);
        let end = e.as_fix() as i128;
        if unit < 0 {
            let end = if x { end } else { end - 1 };
            while i > end { yield1(c, blk, Value::fix(i as i64))?; i += unit; }
        } else {
            let end = if x { end } else { end + 1 };
            while i < end { yield1(c, blk, Value::fix(i as i64))?; i += unit; }
        }
        return Ok(slf.v(c));
    }
    if b_num && st_num && (is_float(b) || is_float(e) || is_float(stv(c))) {
        // rb_num2dbl: a Rational / other Numeric goes through to_f
        let beg = match c.num_to_f64(b) { Some(v) => v, None => crate::builtins::numeric_methods::to_f(c, b)? };
        let unit = match c.num_to_f64(stv(c)) { Some(v) => v, None => crate::builtins::numeric_methods::to_f(c, stv(c))? };
        let e = rd(c).1;   // the end again: to_f above may have moved it
        let end = if e == NIL { if unit < 0.0 { f64::NEG_INFINITY } else { f64::INFINITY } } else { match c.num_to_f64(e) { Some(v) => v, None => crate::builtins::numeric_methods::to_f(c, e)? } };
        let n = crate::builtins::numeric_methods::float_step_size(beg, end, unit, x);
        if unit.is_infinite() { if n != 0.0 { let v = c.float_new(beg); yield1(c, blk, v)?; } }
        else {
            let mut i = 0.0;
            while i < n {
                let mut d = i * unit + beg;
                if if unit >= 0.0 { end < d } else { d < end } { d = end; }
                let v = c.float_new(d); yield1(c, blk, v)?;
                i += 1.0;
            }
        }
        return Ok(slf.v(c));
    }
    if (str_b || b.is_sym()) && stv(c).is_fixnum() {
        // step_i: every k-th; a k below 1 yields the first only
        let k = stv(c).as_fix();
        let mut idx = 0;
        range_each_r(c, slf, |c, v| { if idx == 0 || (k > 0 && idx % k == 0) { yield1(c, blk, v)?; } idx += 1; Ok(true) })?;
        return Ok(slf.v(c));
    }
    // 0 the current value, 1 the next one
    c.park(2, |c, p| -> RV {
        p.set(0, b);
        if e == NIL { loop { yield1(c, blk, p.get(0))?; let n = funcall(c, p.get(0), s::plus, &[stv(c)], std::ptr::null())?; p.set(0, n); } }
        if b_num && st_num && r_less(c, stv(c), Value::fix(0))? < 0 {
            // backwards, as ArithmeticSequence
            loop {
                let e = rd(c).1;
                let r = r_less(c, e, p.get(0))?;
                if x { if r >= 0 { break; } } else if r > 0 { break; }
                yield1(c, blk, p.get(0))?;
                if r == 0 { break; }
                let n = funcall(c, p.get(0), s::plus, &[stv(c)], std::ptr::null())?; p.set(0, n);
            }
            return Ok(slf.v(c));
        }
        let (b, e, _) = rd(c);
        let dir = r_less(c, b, e)?;
        if dir == 0 { if !x { yield1(c, blk, p.get(0))?; } return Ok(slf.v(c)); }
        let b = rd(c).0;
        let next = funcall(c, b, s::plus, &[stv(c)], std::ptr::null())?;
        p.set(1, next);
        let b = rd(c).0;
        if dir == r_less(c, b, p.get(1))? {
            loop {
                let e = rd(c).1;
                let r = r_less(c, p.get(0), e)?;
                if x { if r != dir { break; } } else if r != dir && r != 0 { break; }
                yield1(c, blk, p.get(0))?;
                if r == 0 { break; }
                let n = funcall(c, p.get(0), s::plus, &[stv(c)], std::ptr::null())?; p.set(0, n);
            }
        }
        Ok(slf.v(c))
    })
});

thread_local!(static PCT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
fn mid_of(_a: &[Value]) -> crate::value::Sym { if PCT.with(|p| p.get()) { intern(b"%") } else { s::step } }
cfa!(r_pct, |c, a, blk| { PCT.with(|p| p.set(true)); let r = r_step::call(c, a.recv().v(c), &a.vals(c), blk); PCT.with(|p| p.set(false)); r });
// Range#bsearch after CRuby range.c (same probe order: BSEARCH / bsearch_integer_range / doubling for endless).
// The probed value is in `val`, the last value answering true in `satisfied` (slots of the caller's park).
enum Probe { Found, Smaller(bool) }
fn bs_check(c: &mut Ctx, blk: Blk, val: &crate::slots::Slot, satisfied: &crate::slots::Slot) -> Result<Probe, Esc> {
    let v = yield1(c, blk, val.get())?;
    if v.is_fixnum() {
        if v.as_fix() == 0 { return Ok(Probe::Found); }
        return Ok(Probe::Smaller(v.as_fix() < 0));
    }
    if v == TRUE { satisfied.set(val.get()); return Ok(Probe::Smaller(true)); }
    if v.falsy() { return Ok(Probe::Smaller(false)); }
    if crate::numeric::is_numeric(v) {
        return c.park(1, |c, q| {
            q.set(0, v);
            let z = funcall(c, q.get(0), s::cmp, &[Value::fix(0)], std::ptr::null())?;
            let n = crate::builtins::array_methods::cmp_result(c, z, q.get(0), Value::fix(0))?;
            if n == 0 { return Ok(Probe::Found); }
            Ok(Probe::Smaller(n < 0))
        });
    }
    type_err(c, format!("wrong argument type {} (must be numeric, true, false or nil)", class_name_for_err(c, v)))
}
fn bs_i64(c: &mut Ctx, blk: Blk, mut low: i64, mut high: i64, excl: bool, conv: &dyn Fn(&mut Ctx, i64) -> Value) -> RV {
    if !excl { high += 1; }
    low -= 1;
    // 0 the probe, 1 satisfied
    c.park(2, |c, p| {
        while low + 1 < high {
            let mid = if (high < 0) == (low < 0) { low + (high - low) / 2 } else { (low + high) / 2 };
            let probe = conv(c, mid);
            p.set(0, probe);
            match bs_check(c, blk, p.slot(0), p.slot(1))? {
                Probe::Found => return Ok(p.get(0)),
                Probe::Smaller(true) => high = mid,
                Probe::Smaller(false) => low = mid,
            }
        }
        Ok(p.get(1))
    })
}
fn bs_int_range(c: &mut Ctx, blk: Blk, beg: Value, end: Value, excl: bool) -> RV {
    if beg.is_fixnum() && end.is_fixnum() && end.as_fix() < i64::MAX / 4 && beg.as_fix() > i64::MIN / 4 {
        return bs_i64(c, blk, beg.as_fix(), end.as_fix(), excl, &|_c, i| Value::fix(i));
    }
    // 0 beg, 1 end, 2 low, 3 high, 4 satisfied, 5 mid
    c.park(6, |c, p| {
        p.set(0, beg); p.set(1, end);
        let one = Value::fix(1);
        let low = funcall(c, p.get(0), s::minus, &[one], std::ptr::null())?;
        p.set(2, low);
        let high = if excl { p.get(1) } else { funcall(c, p.get(1), s::plus, &[one], std::ptr::null())? };
        p.set(3, high);
        loop {
            let l1 = funcall(c, p.get(2), s::plus, &[one], std::ptr::null())?;
            if !funcall(c, l1, s::lt, &[p.get(3)], std::ptr::null())?.truthy() { break; }
            let sum = funcall(c, p.get(2), s::plus, &[p.get(3)], std::ptr::null())?;
            let mid = funcall(c, sum, intern(b"div"), &[Value::fix(2)], std::ptr::null())?;
            p.set(5, mid);
            match bs_check(c, blk, p.slot(5), p.slot(4))? {
                Probe::Found => return Ok(p.get(5)),
                Probe::Smaller(true) => p.set(3, p.get(5)),
                Probe::Smaller(false) => p.set(2, p.get(5)),
            }
        }
        Ok(p.get(4))
    })
}
fn dbl_as_i64(d: f64) -> i64 { let i = d.abs().to_bits() as i64; if d < 0.0 { -i } else { i } }
fn i64_as_dbl(c: &mut Ctx, i: i64) -> Value { if i < 0 { c.float_new(-f64::from_bits((-i) as u64)) } else { c.float_new(f64::from_bits(i as u64)) } }
cfa!(r_bsearch, |c, a, blk| {
    let slf = a.recv();
    let (b, e, x) = c.range_parts(slf.v(c));
    if blk.is_null() {
        // RETURN_ENUMERATOR only for the searchable kinds
        let ok = is_float(b) || is_float(e) || (is_integer(b) && (is_integer(e) || e == NIL)) || (b == NIL && is_integer(e));
        if !ok { return type_err(c, format!("can't do binary search for {}", class_path(c, real_class_of(c, b)))); }
        return crate::builtins::enumerator::enum_for(c, slf.v(c), intern(b"bsearch"), &a.vals(c), NIL);
    }
    if b.is_fixnum() && e.is_fixnum() { return bs_int_range(c, blk, b, e, x); }
    if is_float(b) || is_float(e) {
        let tof = |c: &mut Ctx, v: Value, dflt: f64| -> Result<f64, Esc> {
            if v == NIL { return Ok(dflt); }
            if let Some(f) = c.num_to_f64(v) { return Ok(f); }
            let r = funcall(c, v, intern(b"to_f"), &[], std::ptr::null())?;
            Ok(c.num_to_f64(r).unwrap_or(0.0))
        };
        let lo = tof(c, b, f64::NEG_INFINITY)?;
        let e = c.range_parts(slf.v(c)).1;
        let hi = tof(c, e, f64::INFINITY)?;
        return bs_i64(c, blk, dbl_as_i64(lo), dbl_as_i64(hi), x, &i64_as_dbl);
    }
    if is_integer(b) && is_integer(e) { return bs_int_range(c, blk, b, e, x); }
    if is_integer(b) && e == NIL {
        // 0 diff, 1 mid, 2 satisfied
        return c.park(3, |c, p| {
            p.set(0, Value::fix(1));
            loop {
                let b = c.range_parts(slf.v(c)).0;
                let mid = funcall(c, b, s::plus, &[p.get(0)], std::ptr::null())?;
                p.set(1, mid);
                match bs_check(c, blk, p.slot(1), p.slot(2))? {
                    Probe::Found => return Ok(p.get(1)),
                    Probe::Smaller(true) => { let b = c.range_parts(slf.v(c)).0; return bs_int_range(c, blk, b, p.get(1), false); }
                    Probe::Smaller(false) => {}
                }
                let d = funcall(c, p.get(0), s::mul, &[Value::fix(2)], std::ptr::null())?;
                p.set(0, d);
            }
        });
    }
    if b == NIL && is_integer(e) {
        return c.park(3, |c, p| {
            p.set(0, Value::fix(-1));
            loop {
                let e = c.range_parts(slf.v(c)).1;
                let mid = funcall(c, e, s::plus, &[p.get(0)], std::ptr::null())?;
                p.set(1, mid);
                match bs_check(c, blk, p.slot(1), p.slot(2))? {
                    Probe::Found => return Ok(p.get(1)),
                    Probe::Smaller(false) => { let (_, e, x) = c.range_parts(slf.v(c)); return bs_int_range(c, blk, p.get(1), e, x); }
                    Probe::Smaller(true) => {}
                }
                let d = funcall(c, p.get(0), s::mul, &[Value::fix(2)], std::ptr::null())?;
                p.set(0, d);
            }
        });
    }
    type_err(c, format!("can't do binary search for {}", class_name_for_err(c, b)))
});
cfa!(r_overlap, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if !is_range(o.v(c)) { return type_err(c, format!("wrong argument type {} (expected Range)", class_name_for_err(c, o.v(c)))); }
    let rs = |c: &Ctx| c.range_parts(slf.v(c)); let ro = |c: &Ctx| c.range_parts(o.v(c));
    let lt = |c: &mut Ctx, p: Value, q: Value, excl: bool| -> Result<bool, Esc> { if p == NIL || q == NIL { return Ok(true); } let r = funcall(c, p, s::cmp, &[q], std::ptr::null())?; Ok(r.is_fixnum() && (r.as_fix() < 0 || (!excl && r.as_fix() == 0))) };
    let empty = |c: &mut Ctx, b: Value, e: Value, x: bool| -> Result<bool, Esc> { if b == NIL || e == NIL { return Ok(false); } let r = funcall(c, b, s::cmp, &[e], std::ptr::null())?; Ok(!r.is_fixnum() || r.as_fix() > 0 || (x && r.as_fix() == 0)) };
    let (b1, e1, x1) = rs(c);
    if empty(c, b1, e1, x1)? { return Ok(FALSE); }
    let (b2, e2, x2) = ro(c);
    if empty(c, b2, e2, x2)? { return Ok(FALSE); }
    // range.c: begins that are not comparable never overlap
    if b1 != NIL && b2 != NIL && funcall(c, b1, s::cmp, &[b2], std::ptr::null())? == NIL { return Ok(FALSE); }
    let ((_, e1, x1), (b2, _, _)) = (rs(c), ro(c));
    if !lt(c, b2, e1, x1)? { return Ok(FALSE); }
    let ((b1, _, _), (_, e2, x2)) = (rs(c), ro(c));
    Ok(Value::bool(lt(c, b1, e2, x2)?))
});

// range.c: an endless range has no set; Enumerable#to_set(klass, *args) of 4.0 warns
cfa!(r_to_set, |c, a, blk| {
    let slf = a.recv();
    if c.range_parts(slf.v(c)).1 == NIL { return err(c, c.vm().c_range_error.get(), "cannot convert endless range to a set"); }
    crate::builtins::enum_native::call_enumerable(c, slf.v(c), "to_set", &a.vals(c), blk)
});
/// Defines the methods of Range `k`; the entry of Range#each, for `vm.ids`.
pub fn init(c: &mut Ctx, k: Value) -> *const MethodEntry {
    let k = crate::args::Fixed::class(k);   // Range never moves
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, k.v(c), n, f, a);
    define_private_cfunc(c, k.v(c), "initialize", r_initialize, -1);
    d(c, "begin", r_begin, 0); d(c, "first", r_first, -1); d(c, "end", r_end, 0); d(c, "last", r_last, -1); d(c, "exclude_end?", r_excl, 0);
    d(c, "each", r_each, 0);
    let each = search_method(c, k.v(c), s::each);
    d(c, "reverse_each", r_reverse_each, 0); d(c, "to_a", r_to_a, 0); d(c, "entries", r_to_a, 0); d(c, "size", r_size, 0); d(c, "count", r_count, -1);
    d(c, "include?", r_include, 1); d(c, "member?", r_include, 1); d(c, "cover?", r_cover, 1); d(c, "===", r_eqq, 1); d(c, "==", r_eq, 1); d(c, "eql?", r_eql, 1);
    d(c, "hash", r_hash, 0); d(c, "to_s", r_to_s, 0); d(c, "inspect", r_inspect, 0); d(c, "min", r_min, -1); d(c, "minmax", r_minmax, 0); d(c, "max", r_max, -1);
    d(c, "step", r_step, -1); d(c, "%", r_pct, 1); d(c, "bsearch", r_bsearch, 0); d(c, "overlap?", r_overlap, 1); d(c, "to_set", r_to_set, -1);
    each
}
