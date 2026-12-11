// Array methods (the hot Enumerable ones natively; the rest come from prelude.rb).
// Heap access goes through the context (heap.rs, docs/safe_heap.md): a payload borrow cannot
// be held across a call that takes `c`, so loops over `slf` re-read its length every step.
#![forbid(unsafe_code)]
use crate::args::Rooted;
use crate::cfa;
use crate::array::*;
use crate::builtins::kernel::*;
use crate::builtins::numeric_methods::{num_to_int32, num_to_long};
use crate::hash::*;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::string::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;

/// Must an Enumerable method of slf go through its #each (a subclass's or a redefined Array#each)?
#[inline]
pub(crate) fn ary_each_redef(c: &Ctx, slf: Value) -> bool {
    (obj_klass(slf) != c.vm().c_array.get() || crate::rt::redef(crate::rt::R_ARY_EACH)) && crate::builtins::enum_native::each_overridden(c, slf, a_each)
}
/// rb_warn("given block not used") for a method given both an argument and a block.
fn warn_unused_block(c: &mut Ctx, a: &[Value], blk: Blk) -> Result<(), Esc> {
    if !a.is_empty() && !blk.is_null() { gvar_warn(c, "given block not used", false)?; }
    Ok(())
}
fn enum_or<F: FnOnce(&mut Ctx) -> RV>(c: &mut Ctx, slf: Value, mid: &str, a: &[Value], blk: Blk, f: F) -> RV {
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, slf, intern(mid.as_bytes()), a); }
    f(c)
}

/// RETURN_ENUMERATOR without a size function.
fn enum_unsized<F: FnOnce(&mut Ctx) -> RV>(c: &mut Ctx, slf: Value, mid: &str, a: &[Value], blk: Blk, f: F) -> RV {
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, slf, intern(mid.as_bytes()), a, NIL); }
    f(c)
}

/// Ruby equality (==) with rb_equal's fast paths (identity, then the unredefined builtins).
pub fn rb_eq(c: &mut Ctx, a: Value, b: Value) -> Result<bool, Esc> {
    if let Some(r) = eq_quick(c, a, b) { return Ok(r); }
    let r = funcall(c, a, s::eq, &[b], std::ptr::null())?;
    Ok(r.truthy())
}
/// rb_eq's answers that need no call (None: #== must be called).  `&Ctx`: it cannot reach a GC point, so a loop
/// over elements may keep its roots' values in locals across it (docs/gc_moving_1c.md 3.2).
#[inline(always)]
pub fn eq_quick(c: &Ctx, a: Value, b: Value) -> Option<bool> {
    use crate::rt::*;
    if a == b { return Some(!(a.is_flonum() && a.flonum_val().is_nan())); }
    if a.is_fixnum() {
        if (b.is_fixnum() || b.is_sym() || b == NIL || b == TRUE || b == FALSE) && !redef(R_INT_EQ) { return Some(false); }
    } else if a.is_sym() || a == NIL || a == TRUE || a == FALSE {
        if !redef(R_IMM_EQ) { return Some(false); }
    } else if is_string(a) && is_string(b) && obj_klass(a) == c.vm().c_string.get() && !redef(R_STR_EQ) { return Some(c.str_eq(a, b)); }
    None
}

/// <=> returning an Ordering (raises ArgumentError when incomparable): CRuby's OPTIMIZED_CMP.
pub fn rb_cmp(c: &mut Ctx, a: Value, b: Value) -> Result<std::cmp::Ordering, Esc> {
    use crate::rt::*;
    use std::cmp::Ordering;
    let r = redef_word();
    if a.is_fixnum() && b.is_fixnum() && r & R_INT_CMP == 0 { return Ok(a.as_fix().cmp(&b.as_fix())); }
    if is_string(a) && is_string(b) && r & R_STR_CMP == 0 { return Ok(c.str_cmp(a, b)); }
    if a.is_flonum() && b.is_flonum() && r & R_FLO_CMP == 0 { if let Some(o) = a.flonum_val().partial_cmp(&b.flonum_val()) { return Ok(o); } }
    // a and b are read again for cmp_result's messages (the call may collect)
    let to_ord = |x: i64| if x < 0 { Ordering::Less } else if x > 0 { Ordering::Greater } else { Ordering::Equal };
    c.park(2, |c, p| {
        p.set(0, a); p.set(1, b);
        let r = funcall(c, p.get(0), s::cmp, &[p.get(1)], std::ptr::null())?;
        cmp_result(c, r, p.get(0), p.get(1)).map(to_ord)
    })
}
/// `a <=> b` through a block, as an integer (rb_cmpint): a and b are re-read for the messages.
pub fn yield_cmp(c: &mut Ctx, blk: Blk, a: Value, b: Value) -> Result<i64, Esc> {
    c.park(2, |c, p| {
        p.set(0, a); p.set(1, b);
        let r = yield_block(c, blk, &[a, b])?;
        cmp_result(c, r, p.get(0), p.get(1))
    })
}
/// rb_cmpint.  r, a, b are parked on the slow path: it calls and formats after its first GC point.
pub fn cmp_result(c: &mut Ctx, r: Value, a: Value, b: Value) -> Result<i64, Esc> {
    if r.is_fixnum() { return Ok(r.as_fix().signum()); }
    if is_bignum(r) { return Ok(if c.big(r).neg { -1 } else { 1 }); }
    c.park(3, |c, p| {
        p.set(0, r); p.set(1, a); p.set(2, b);
        if r == NIL {
            let k = real_class_of(c, p.get(1));
            let an = class_path(c, k);
            let bn = if p.get(2).is_heap() && !is_float(p.get(2)) { let k = real_class_of(c, p.get(2)); class_path(c, k) } else { inspect_str(c, p.get(2))? };
            return arg_err(c, format!("comparison of {} with {} failed: comparator returned nil", an, bn));
        }
        let z = funcall(c, p.get(0), s::gt, &[Value::fix(0)], std::ptr::null())?;
        if z.truthy() { return Ok(1); }
        let z = funcall(c, p.get(0), s::lt, &[Value::fix(0)], std::ptr::null())?;
        Ok(if z.truthy() { -1 } else { 0 })
    })
}

/// glibc msort (CRuby sorts through qsort_r): top-down merge, left wins unless cmp(l, r) > 0,
/// so inconsistent comparators see the same call sequence as CRuby.
pub fn sort_values(c: &mut Ctx, v: &mut Vec<Value>, cmp: &mut dyn FnMut(&mut Ctx, Value, Value) -> Result<std::cmp::Ordering, Esc>) -> Result<(), Esc> {
    type Cmp<'a> = &'a mut dyn FnMut(&mut Ctx, Value, Value) -> Result<std::cmp::Ordering, Esc>;
    // elements in buf[lo..hi), scratch at buf[t + lo..]; buf is re-read after every comparison (a GC point)
    fn msort(c: &mut Ctx, p: &crate::gc::Park<'_>, lo: usize, hi: usize, t: usize, cmp: Cmp<'_>) -> Result<(), Esc> {
        let n = hi - lo;
        if n <= 1 { return Ok(()); }
        let mid = lo + n / 2;
        msort(c, p, lo, mid, t, cmp)?;
        msort(c, p, mid, hi, t, cmp)?;
        let (mut i, mut j, mut k) = (lo, mid, t + lo);
        while i < mid && j < hi {
            let (x, y) = { let b = c.ary(p.get(0)); (b[i], b[j]) };
            let le = crate::gc::eval(c, |c| cmp(c, x, y))? != std::cmp::Ordering::Greater;
            let b = c.ary_mut(p.get(0));
            if le { b[k] = b[i]; i += 1; } else { b[k] = b[j]; j += 1; }
            k += 1;
        }
        let b = c.ary_mut(p.get(0));
        while i < mid { b[k] = b[i]; i += 1; k += 1; }
        // the rest of the right run is already in place
        b.copy_within(t + lo..k, lo);
        Ok(())
    }
    let n = v.len();
    if n < 2 { return Ok(()); }
    // the values sit in a parked Array, not in `v`: a Vec is no root (docs/gc_moving.md 2.4)
    c.park(1, |c, p| {
        let mut buf = Vec::with_capacity(2 * n);
        buf.extend_from_slice(v);
        buf.extend_from_slice(v);
        let a = c.ary_from_vec(buf);
        p.set(0, a);
        crate::gc::precise(c, |c| msort(c, &p, 0, n, n, cmp))?;
        v.copy_from_slice(&c.ary(p.get(0))[..n]);
        Ok(())
    })
}

/// sort_array on a Vec handed over (no caller-side binding is read after the GC points inside).
pub fn sorted_vec(c: &mut Ctx, mut v: Vec<Value>, blk: Blk) -> Result<Vec<Value>, Esc> { sort_array(c, &mut v, blk)?; Ok(v) }
/// The order of 0..n by `cmp` on indices (sort_values over Fixnums: immediates never move, so the Vec needs no root).
pub fn sort_idx(c: &mut Ctx, n: usize, cmp: &mut dyn FnMut(&mut Ctx, usize, usize) -> Result<std::cmp::Ordering, Esc>) -> Result<Vec<usize>, Esc> {
    fn go(c: &mut Ctx, mut v: Vec<Value>, cmp: &mut dyn FnMut(&mut Ctx, Value, Value) -> Result<std::cmp::Ordering, Esc>) -> Result<Vec<usize>, Esc> {
        sort_values(c, &mut v, cmp)?;
        Ok(v.iter().map(|x| x.as_fix() as usize).collect())
    }
    go(c, (0..n).map(|i| Value::fix(i as i64)).collect(), &mut |c, x, y| cmp(c, x.as_fix() as usize, y.as_fix() as usize))
}
pub fn sort_array(c: &mut Ctx, v: &mut Vec<Value>, blk: Blk) -> Result<(), Esc> {
    if blk.is_null() {
        use crate::rt::*;
        let r = redef_word();
        if r & R_INT_CMP == 0 && v.iter().all(|x| x.is_fixnum()) { v.sort_by_key(|x| x.as_fix()); return Ok(()); }
        // one pass: all Strings, and whether all share one encoding (rb_str_cmp's encoding tie-break never applies then)
        let e0 = match v.first() { Some(&x) if is_string(x) => c.str_enc(x), _ => 0xff };
        let mut same = true;
        if r & R_STR_CMP == 0 && v.iter().all(|&x| is_string(x) && { same &= c.str_enc(x) == e0; true }) {
            if same { v.sort_by(|a, b| c.str_bytes(*a).cmp(c.str_bytes(*b))); } else { v.sort_by(|a, b| c.str_cmp(*a, *b)); }
            return Ok(());
        }
        if r & R_FLO_CMP == 0 && v.iter().all(|x| x.is_flonum() && !x.flonum_val().is_nan()) { v.sort_by(|a, b| a.flonum_val().partial_cmp(&b.flonum_val()).unwrap()); return Ok(()); }
        sort_values(c, v, &mut |c, a, b| rb_cmp(c, a, b))
    } else {
        sort_values(c, v, &mut |c, a, b| { yield_cmp(c, blk, a, b).map(|x| x.cmp(&0)) })
    }
}

/// CRuby's ARY_MAX_SIZE.
const ARY_MAX: i64 = i64::MAX / 8;
fn alloc_check(c: &mut Ctx, n: i64) -> Result<(), Esc> {
    if n > ARY_MAX { return arg_err(c, "argument too big"); }
    if n > 1 << 31 { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    Ok(())
}
fn norm_index(i: i64, n: usize) -> Option<usize> {
    let i = if i < 0 { i + n as i64 } else { i };
    if i < 0 { None } else { Some(i as usize) }
}

pub fn ary_aref(c: &mut Ctx, slf: Value, a: &[Value]) -> RV {
    check_argc(c, a, 1, 2)?;
    if a.len() == 1 && a[0].is_fixnum() { return Ok(ary_entry(c, slf, a[0].as_fix())); }
    // off the hot path: the conversions below run Ruby code, so the Array and the arguments are read from slots
    c.park(3, |c, p| { p.set(0, slf); p.set(1, a[0]); if a.len() == 2 { p.set(2, a[1]); } ary_aref_slow(c, p, a.len()) })
}
fn ary_aref_slow(c: &mut Ctx, p: crate::gc::Park<'_>, argc: usize) -> RV {
    let n = c.ary_len(p.get(0));
    if argc == 2 {
        let st = num_to_long(c, p.get(1))?; let l = num_to_long(c, p.get(2))?; let n = c.ary_len(p.get(0));
        let st = if st < 0 { st + n as i64 } else { st };
        if st < 0 || st as usize > n || l < 0 { return Ok(NIL); }
        let e = (st as usize + l as usize).min(n);
        return Ok(c.ary_from_vec(c.ary(p.get(0))[st as usize..e].to_vec()));
    }
    let x = p.get(1);
    if x.is_fixnum() { return Ok(ary_entry(c, p.get(0), x.as_fix())); }
    if is_range(x) {
        return match crate::range::range_beg_len(c, x, n as i64, 0)? {
            Some((st, l)) => { let n = c.ary_len(p.get(0)) as i64; if st > n { return Ok(c.ary_new()); } Ok(c.ary_from_vec(c.ary(p.get(0))[st as usize..(st + l).min(n) as usize].to_vec())) }
            None => Ok(NIL),
        };
    }
    if crate::builtins::enumerator::is_arith_seq(c, x) { return crate::builtins::enumerator::arith_seq_slice(c, x, p.get(0)); }
    let i = num_to_long(c, p.get(1))?;
    Ok(ary_entry(c, p.get(0), i))
}

/// Array#[] of an Integer index (also the operator node's).
#[inline]
pub fn ary_entry(c: &Ctx, slf: Value, i: i64) -> Value {
    let v = c.ary(slf);
    // a negative i is out of range as usize: from the end, off the common path
    match v.get(i as usize) { Some(&x) => x, None => ary_entry_neg(v, i) }
}
fn ary_entry_neg(v: &[Value], i: i64) -> Value {
    if i >= 0 { return NIL; }
    v.get(i.wrapping_add(v.len() as i64) as usize).copied().unwrap_or(NIL)
}

/// Array#[]= of an Integer index inside the Array of a non-frozen one; false: ary_store.
#[inline]
pub fn ary_set_in(c: &mut Ctx, slf: Value, i: i64, v: Value) -> bool {
    if obj_flags(slf) & FL_FROZEN != 0 { return false; }
    match c.ary_mut_for(slf, v).get_mut(i as usize) { Some(x) => { *x = v; true } None => false }
}

/// Array#[]= of an Integer index (also the operator node's, which raises without a frame of its own, as CRuby).
pub fn ary_store(c: &mut Ctx, slf: Value, i: i64, val: Value) -> RV {
    if ary_set_in(c, slf, i, val) { return Ok(val); }
    let n = c.ary_len(slf);
    let i2 = if i < 0 { i + n as i64 } else { i };
    if i2 < 0 { return err(c, c.vm().c_index_error.get(), format!("index {} too small for array; minimum: {}", i, -(n as i64))); }
    if i2 >= ARY_MAX { return err(c, c.vm().c_index_error.get(), format!("index {} too big", i)); }
    c.ary_modify(slf)?;   // CRuby: the index errors come before the frozen check
    if i2 > n as i64 { alloc_check(c, i2 + 1)?; }
    let i2 = i2 as usize;
    let v = c.ary_mut(slf);
    if i2 >= v.len() { v.resize(i2 + 1, NIL); }
    v[i2] = val;
    Ok(val)
}

cfa!(a_s_new, |c, a, blk| crate::builtins::object::c_new::call(c, a.recv().v(c), &a.vals(c), blk));
cfa!(a_initialize, |c, a, blk| {
    a.check_argc(c, 0, 2)?;
    let v = c.ary_modify(a.recv().v(c))?; v.clear();
    if a.is_empty() {
        if !blk.is_null() && c.vm().verbose.get() == TRUE { gvar_warn(c, "given block not used", false)?; }
        return Ok(a.recv().v(c));
    }
    if a.len() == 1 && is_array(a.arg(0).v(c)) { let src = c.ary(a.arg(0).v(c)).to_vec(); *c.ary_mut(a.recv().v(c)) = src.into(); return Ok(a.recv().v(c)); }
    if a.len() == 1 && !a.arg(0).v(c).is_fixnum() { if let Some(arr) = check_array(c, a.arg(0).v(c))? { let src = c.ary(arr).to_vec(); *c.ary_mut(a.recv().v(c)) = src.into(); return Ok(a.recv().v(c)); } }
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative array size"); }
    if n > 1 << 32 { return arg_err(c, "array size too big"); }
    if !blk.is_null() {
        if a.len() == 2 { gvar_warn(c, "block supersedes default value argument", false)?; }
        for i in 0..n { let x = yield1(c, blk, Value::fix(i))?; c.ary_push(a.recv().v(c), x); }
    } else {
        let fillv = if a.len() > 1 { a.arg(1).v(c) } else { NIL };
        *c.ary_mut(a.recv().v(c)) = vec![fillv; n as usize].into();
    }
    Ok(a.recv().v(c))
});
cfa!(a_s_aref, |c, a, blk| { let v = c.ary_new_from(&a.vals(c)); obj_set_klass(v, a.recv().v(c)); Ok(v) });
/// Array#[] of (start, length) / Range of Integers (nil ends) without Ruby code: no argument copy, no parking, and the
/// result is built in place.  None: the general path.
#[inline]
fn aref_fast(c: &mut Ctx, a: crate::args::Args<'_>) -> Option<Value> {
    let n = c.ary_len(a.recv().v(c)) as i64;
    let (st, l) = match a.len() {
        2 => {
            let (s, l) = (a.arg(0).v(c), a.arg(1).v(c));
            if !(s.is_fixnum() && l.is_fixnum()) { return None; }
            let (s, l) = (s.as_fix(), l.as_fix());
            let s = if s < 0 { s + n } else { s };
            if s < 0 || s > n || l < 0 { return Some(NIL); }
            (s, l)
        }
        1 => {
            if !is_range(a.arg(0).v(c)) { return None; }
            let (b, e, excl) = c.range_parts(a.arg(0).v(c));
            if !((b.is_fixnum() || b == NIL) && (e.is_fixnum() || e == NIL)) { return None; }
            let mut beg = if b == NIL { 0 } else { b.as_fix() };
            let mut end = if e == NIL { n } else { e.as_fix() };
            let excl = excl || e == NIL;
            if beg < 0 { beg += n; if beg < 0 { return Some(NIL); } }
            if end < 0 { end += n; }
            if !excl { end = end.saturating_add(1); }
            if beg > n { return Some(NIL); }
            (beg, end.min(n).saturating_sub(beg).max(0))
        }
        _ => return None,
    };
    let e = (st as usize).saturating_add(l as usize).min(n as usize);
    Some(c.ary_sub(a.recv(), st as usize, e))
}
cfa!(a_aref, |c, a, blk| { if let Some(v) = aref_fast(c, a) { return Ok(v); } ary_aref(c, a.recv().v(c), &a.vals(c)) });
cfa!(a_aset, |c, a, blk| {
    a.check_argc(c, 2, 3)?;
    c.ary_modify(a.recv().v(c))?;
    let n = c.ary_len(a.recv().v(c));
    let (st, l, val) = if a.len() == 3 {
        let st = num_to_long(c, a.arg(0).v(c))?; let l = num_to_long(c, a.arg(1).v(c))?; let n = c.ary_len(a.recv().v(c));
        if l < 0 { return err(c, c.vm().c_index_error.get(), format!("negative length ({})", l)); }
        let st2 = if st < 0 { st + n as i64 } else { st };
        if st2 < 0 { return err(c, c.vm().c_index_error.get(), format!("index {} too small for array; minimum: {}", st, -(n as i64))); }
        (st2 as usize, l as usize, a.arg(2).v(c))
    } else if is_range(a.arg(0).v(c)) {
        match crate::range::range_beg_len(c, a.arg(0).v(c), n as i64, 1)? { Some((st, l)) => (st as usize, l as usize, a.arg(1).v(c)), None => return Ok(a.arg(1).v(c)) }
    } else {
        let i = num_to_long(c, a.arg(0).v(c))?;
        return ary_store(c, a.recv().v(c), i, a.arg(1).v(c));
    };
    if st as i64 >= ARY_MAX { return err(c, c.vm().c_index_error.get(), format!("index {} too big", st)); }
    if st > c.ary_len(a.recv().v(c)) { alloc_check(c, st as i64 + 1)?; }
    // a.arg(st, l).v(c) = an Array of l elements inside a: in place (no Vec, a stays inline)
    if is_array(val) && l <= 16 && c.ary_len(val) == l && st + l <= c.ary_len(a.recv().v(c)) {
        let mut buf = [NIL; 16];
        buf[..l].copy_from_slice(c.ary(val));
        c.ary_mut(a.recv().v(c))[st..st + l].copy_from_slice(&buf[..l]);
        return Ok(val);
    }
    // rb_ary_to_ary: #to_ary (rb_check_array_type), else the value itself
    // (the value is the last argument: read again from its slot, #to_ary / respond_to? ran Ruby code)
    let repl: Vec<Value> = match crate::array::check_array(c, val)? { Some(x) => c.ary(x).to_vec(), None => vec![a.arg(a.len() - 1).v(c)] };
    let v = c.ary_mut(a.recv().v(c));
    if st > v.len() { v.resize(st, NIL); }
    let e = (st + l).min(v.len());
    v.splice(st..e, repl);
    Ok(val)
});
cfa!(a_at, |c, a, blk| { let i = num_to_long(c, a.arg(0).v(c))?; Ok(norm_index(i, c.ary_len(a.recv().v(c))).and_then(|i| c.ary(a.recv().v(c)).get(i).copied()).unwrap_or(NIL)) });
cfa!(a_fetch, |c, a, blk| {
    a.check_argc(c, 1, 2)?;
    if !blk.is_null() && a.len() == 2 { gvar_warn(c, "block supersedes default value argument", false)?; }
    let i = num_to_long(c, a.arg(0).v(c))?;
    match norm_index(i, c.ary_len(a.recv().v(c))).and_then(|i| c.ary(a.recv().v(c)).get(i).copied()) {
        Some(v) => Ok(v),
        None => {
            if !blk.is_null() { return yield1(c, blk, a.arg(0).v(c)); }
            if a.len() > 1 { return Ok(a.arg(1).v(c)); }
            let n = c.ary_len(a.recv().v(c)) as i64;
            err(c, c.vm().c_index_error.get(), format!("index {} outside of array bounds: {}...{}", i, -n, n))
        }
    }
});
cfa!(#[inline] a_first, |c, a, blk| {
    if a.is_empty() { return Ok(c.ary_get(a.recv().v(c), 0)); }
    a.check_argc(c, 0, 1)?;
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative array size"); }
    Ok(c.ary_from_vec(c.ary(a.recv().v(c)).iter().take(n as usize).copied().collect()))
});
cfa!(#[inline] a_last, |c, a, blk| {
    let l = c.ary_len(a.recv().v(c));
    if a.is_empty() { return Ok(if l == 0 { NIL } else { c.ary_get(a.recv().v(c), l - 1) }); }
    a.check_argc(c, 0, 1)?;
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative array size"); }
    let n = (n as usize).min(l);
    Ok(c.ary_from_vec(c.ary(a.recv().v(c))[l - n..].to_vec()))
});
// the growth out of line: a baked site runs this cfunc itself (inline_builtin.rs)
cfa!(#[inline] a_push, |c, a, blk| { let v = c.ary_modify(a.recv().v(c))?; if a.len() == 1 { if !v.try_push(a.arg(0).raw()) { push_grow(v, a.arg(0).raw()); } } else { for s in a.slots() { v.push(s.get()); } } Ok(a.recv().v(c)) });
#[inline(never)]
fn push_grow(v: &mut crate::avec::AVec, x: Value) { v.push(x) }
cfa!(#[cfg_attr(feature = "gc-copy-gen", inline(always))] #[cfg_attr(not(feature = "gc-copy-gen"), inline)] a_ltlt, |c, a, blk| {
    // copy_gen: the frozen test without ary_modify's borrow, so one write barrier (ary_push's), not two
    #[cfg(feature = "gc-copy-gen")]
    if obj_flags(a.recv().v(c)) & FL_FROZEN != 0 { return Err(raise_frozen(c, a.recv().v(c))); }
    #[cfg(not(feature = "gc-copy-gen"))]
    c.ary_modify(a.recv().v(c))?;
    c.ary_push(a.recv().v(c), a.arg(0).v(c));
    Ok(a.recv().v(c))
});
cfa!(a_pop, |c, a, blk| {
    let v = c.ary_modify(a.recv().v(c))?;
    if a.is_empty() { return Ok(v.pop().unwrap_or(NIL)); }
    a.check_argc(c, 0, 1)?;
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative array size"); }
    let v = c.ary_mut(a.recv().v(c)); let k = (n as usize).min(v.len());
    let tail = v.split_off(v.len() - k);
    Ok(c.ary_from_vec(tail))
});
cfa!(a_shift, |c, a, blk| {
    let v = c.ary_modify(a.recv().v(c))?;
    if a.is_empty() { return Ok(if v.is_empty() { NIL } else { v.remove(0) }); }
    a.check_argc(c, 0, 1)?;
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative array size"); }
    let v = c.ary_mut(a.recv().v(c)); let k = (n as usize).min(v.len());
    let head: Vec<Value> = v.drain(..k).collect();
    Ok(c.ary_from_vec(head))
});
cfa!(a_unshift, |c, a, blk| { let v = c.ary_modify(a.recv().v(c))?; v.splice(0..0, a.slots().iter().map(crate::slots::Slot::get)); Ok(a.recv().v(c)) });
cfa!(a_insert, |c, a, blk| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    c.ary_modify(a.recv().v(c))?;
    let i = num_to_long(c, a.arg(0).v(c))?;
    // self from its slot at each use: #to_int ran
    if a.len() == 1 { return Ok(a.recv().v(c)); }
    let v = c.ary_modify(a.recv().v(c))?;
    let n = v.len() as i64;
    let pos = if i < 0 { i + n + 1 } else { i };
    if pos < 0 { return err(c, c.vm().c_index_error.get(), format!("index {} too small for array; minimum: -{}", i, n + 1)); }
    if pos >= ARY_MAX { return err(c, c.vm().c_index_error.get(), format!("index {} too big", pos)); }
    if pos > n { alloc_check(c, pos + 1)?; }
    let pos = pos as usize;
    let v = c.ary_mut(a.recv().v(c));
    if pos > v.len() { v.resize(pos, NIL); }
    v.splice(pos..pos, a.slots()[1..].iter().map(crate::slots::Slot::get));
    Ok(a.recv().v(c))
});
cfa!(#[inline] a_length, |c, a, blk| Ok(Value::fix(c.ary_len(a.recv().v(c)) as i64)));
cfa!(#[inline] a_empty, |c, a, blk| Ok(Value::bool(c.ary_len(a.recv().v(c)) == 0)));
// The loops of Array's iterators, yielding through `y`: the builtin's block, or at a baked site the block's
// entry compiled in (inline_iter.rs).  The Array is read again at every step (the block may change it).
/// Array#each
#[inline(always)]
pub fn a_each_loop(c: &mut Ctx, slf: impl Rooted, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> RV {
    let mut i = 0;
    while let Some(&x) = c.ary(slf.v(c)).get(i) { y(c, &[x])?; i += 1; }
    Ok(slf.v(c))
}
/// Array#map; the result is kept in `st` (a slot of the caller's: the block may collect)
#[inline(always)]
pub fn a_map_loop(c: &mut Ctx, slf: impl Rooted, st: &Slot, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> RV {
    st.set(c.ary_new_capa(c.ary_len(slf.v(c))));
    let mut i = 0;
    while let Some(&x) = c.ary(slf.v(c)).get(i) { let r = y(c, &[x])?; c.ary_push(st.get(), r); i += 1; }
    Ok(st.get())
}
/// Array#select (keep: true) / #reject (false); the result is kept in `st`
#[inline(always)]
pub fn a_select_loop(c: &mut Ctx, slf: impl Rooted, keep: bool, st: &Slot, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> RV {
    st.set(c.ary_new());
    let mut i = 0;
    while let Some(&x) = c.ary(slf.v(c)).get(i) {
        // reject keeps x: in a slot of the step's frame?  no: read it again by index after the block (it may have moved)
        if y(c, &[x])?.truthy() == keep {
            // as CRuby: select reads the element again after the block (rb_ary_elt), nil if it is gone
            let v = c.ary(slf.v(c)).get(i).copied().unwrap_or(if keep { NIL } else { x });
            c.ary_push(st.get(), v);
        }
        i += 1;
    }
    Ok(st.get())
}
/// Array#each_with_index
#[inline(always)]
pub fn a_each_wi_loop(c: &mut Ctx, slf: impl Rooted, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> RV {
    let mut i = 0;
    while let Some(&x) = c.ary(slf.v(c)).get(i) { y(c, &[x, Value::fix(i as i64)])?; i += 1; }
    Ok(slf.v(c))
}
/// Array#inject with a block over the receiver's root; the accumulator in `st` (a baked site's slot: no park here).
#[inline(always)]
pub fn a_inject_loop(c: &mut Ctx, slf: impl Rooted, a: &[Value], st: &Slot, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> Option<RV> {
    if a.len() > 1 { return None; }
    let mut i = match a.first() { Some(&v) => { st.set(v); 0 } None => match c.ary(slf.v(c)).first() { Some(&x) => { st.set(x); 1 } None => return Some(Ok(NIL)) } };
    while let Some(&x) = c.ary(slf.v(c)).get(i) { match y(c, &[st.get(), x]) { Ok(v) => st.set(v), Err(e) => return Some(Err(e)) } i += 1; }
    Some(Ok(st.get()))
}
cfa!(a_each, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, a.recv().v(c), s::each, &a.vals(c)); }
    let mut bl = BlockLoop::new(c, blk, 1);
    a_each_loop(c, a.recv(), &mut |c, v| bl.step(c, v))
});
cfa!(a_each_index, |c, a, blk| enum_or(c, a.recv().v(c), "each_index", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); let mut i = 0; while i < c.ary_len(a.recv().v(c)) { bl.step(c, &[Value::fix(i as i64)])?; i += 1; } Ok(a.recv().v(c)) }));
cfa!(a_each_with_index, |c, a, blk| enum_or(c, a.recv().v(c), "each_with_index", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 2); a_each_wi_loop(c, a.recv(), &mut |c, v| bl.step(c, v)) }));
cfa!(a_reverse_each, |c, a, blk| enum_or(c, a.recv().v(c), "reverse_each", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); let mut i = c.ary_len(a.recv().v(c)); while i > 0 { i -= 1; if i >= c.ary_len(a.recv().v(c)) { i = c.ary_len(a.recv().v(c)); continue; } let x = c.ary_get(a.recv().v(c), i); bl.step(c, &[x])?; } Ok(a.recv().v(c)) }));
cfa!(a_map, |c, a, blk| enum_or(c, a.recv().v(c), "map", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); crate::gc::result_slot(c, |c, st| a_map_loop(c, a.recv(), st, &mut |c, v| bl.step(c, v))) }));
cfa!(a_map_b, |c, a, blk| enum_or(c, a.recv().v(c), "map!", &a.vals(c), blk, |c| {
    c.ary_modify(a.recv().v(c))?;
    let mut bl = BlockLoop::new(c, blk, 1);
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) { let y = bl.step(c, &[x])?; let av = c.ary_modify(a.recv().v(c))?; if i >= av.len() { av.resize(i + 1, NIL); } av[i] = y; i += 1; }
    Ok(a.recv().v(c))
}));
cfa!(a_select, |c, a, blk| enum_or(c, a.recv().v(c), "select", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); crate::gc::result_slot(c, |c, st| a_select_loop(c, a.recv(), true, st, &mut |c, v| bl.step(c, v))) }));
cfa!(a_reject, |c, a, blk| enum_or(c, a.recv().v(c), "reject", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); crate::gc::result_slot(c, |c, st| a_select_loop(c, a.recv(), false, st, &mut |c, v| bl.step(c, v))) }));
// Precise (docs/gc_moving.md 2.2): park p0 = self; q0 = the kept elements (an Array, not a Vec), q1 = the one tested.
fn filter_in_place(c: &mut Ctx, slf: Value, blk: Blk, keep_truthy: bool) -> Result<bool, Esc> {
    c.ary_modify(slf)?;
    c.precise_cfunc(slf, &[], |c, p| c.park(2, |c, q| {
        let keep = c.ary_new();
        q.set(0, keep);
        let (mut i, mut changed) = (0, false);
        let r: Result<(), Esc> = (|| {
            while let Some(&x) = c.ary(p.get(0)).get(i) {
                q.set(1, x);
                let t = crate::gc::eval(c, |c| yield1(c, blk, x))?.truthy();
                if t == keep_truthy { c.ary_push(q.get(0), q.get(1)); } else { changed = true; }
                i += 1;
            }
            Ok(())
        })();
        let (slf, keep) = (p.get(0), q.get(0));
        if r.is_err() { let n = c.ary_len(slf); for j in i.min(n)..n { let x = c.ary_get(slf, j); c.ary_push(keep, x); } }
        let v = c.ary(keep).to_vec();
        // nothing removed: CRuby does not touch (or re-check) the Array
        if changed || r.is_err() { *c.ary_modify(slf)? = v.into(); }
        r.map(|_| changed)
    }))
}
cfa!(a_select_b, |c, a, blk| enum_or(c, a.recv().v(c), "select!", &a.vals(c), blk, |c| { let ch = filter_in_place(c, a.recv().v(c), blk, true)?; Ok(if ch { a.recv().v(c) } else { NIL }) }));
cfa!(a_keep_if, |c, a, blk| enum_or(c, a.recv().v(c), "keep_if", &a.vals(c), blk, |c| { filter_in_place(c, a.recv().v(c), blk, true)?; Ok(a.recv().v(c)) }));
cfa!(a_reject_b, |c, a, blk| enum_or(c, a.recv().v(c), "reject!", &a.vals(c), blk, |c| { let ch = filter_in_place(c, a.recv().v(c), blk, false)?; Ok(if ch { a.recv().v(c) } else { NIL }) }));
cfa!(a_delete_if, |c, a, blk| enum_or(c, a.recv().v(c), "delete_if", &a.vals(c), blk, |c| { filter_in_place(c, a.recv().v(c), blk, false)?; Ok(a.recv().v(c)) }));
/// The `offset:` keyword of #index / #rindex (Feature #17056) as an Integer; an unknown key raises.
#[inline(never)]
fn offset_kw(c: &mut Ctx, kw: Option<Value>) -> Result<Option<i64>, Esc> {
    let Some(h) = kw else { return Ok(None) };
    c.park(2, |c, p| {
        p.set(0, h);
        p.set(1, NIL);
        let key = Value::sym(intern(b"offset"));
        let (mut unknown, mut found) = (vec![], false);
        let mut i = 0;
        while let Some((k, v)) = c.hash_entry_at(p.get(0), i) {
            i += 1;
            if k == UNDEF { continue; }
            if k == key { p.set(1, v); found = true; } else { unknown.push(inspect_str(c, k)?); }
        }
        if !unknown.is_empty() { return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", "))); }
        if !found { return Ok(None); }
        Ok(Some(crate::builtins::numeric_methods::num_to_long(c, p.get(1))?))
    })
}
cfa!(a_index, |c, a, blk| index_impl(c, a, blk, b"index"));
cfa!(a_find_index, |c, a, blk| index_impl(c, a, blk, b"find_index"));
// `name` is the called method's, for the Enumerator's inspect
fn index_impl(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk, name: &'static [u8]) -> RV {
    let (pos, kw) = a.kw_split(c);
    if pos.is_empty() && blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(name), &a.vals(c), NIL); }
    pos.check_argc(c, 0, 1)?;
    let off = offset_kw(c, kw.map(|k| k.v(c)))?;
    warn_unused_block(c, &pos.vals(c), blk)?;
    let mut i = 0;
    if let Some(n) = off {
        let n = if n < 0 { n + c.ary_len(a.recv().v(c)) as i64 } else { n };
        if n < 0 { return Ok(NIL); }
        i = n as usize;
    }
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let hit = if pos.is_empty() { yield1(c, blk, x)?.truthy() } else { rb_eq(c, x, pos.arg(0).v(c))? };
        if hit { return Ok(Value::fix(i as i64)); }
        i += 1;
    }
    Ok(NIL)
}
cfa!(a_rindex, |c, a, blk| {
    let (pos, kw) = a.kw_split(c);
    if pos.is_empty() && blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"rindex"), &a.vals(c), NIL); }
    pos.check_argc(c, 0, 1)?;
    let off = offset_kw(c, kw.map(|k| k.v(c)))?;
    warn_unused_block(c, &pos.vals(c), blk)?;
    let mut i = c.ary_len(a.recv().v(c));
    if let Some(n) = off {
        let n = if n < 0 { n + i as i64 } else { n };
        if n < 0 { return Ok(NIL); }
        i = i.min(n as usize + 1);
    }
    while i > 0 {
        i -= 1;
        if i >= c.ary_len(a.recv().v(c)) { continue; }
        let x = c.ary_get(a.recv().v(c), i);
        let hit = if pos.is_empty() { yield1(c, blk, x)?.truthy() } else { rb_eq(c, x, pos.arg(0).v(c))? };
        if hit { return Ok(Value::fix(i as i64)); }
    }
    Ok(NIL)
});
cfa!(a_include, |c, a, blk| {
    let (slf, t) = (a.recv(), a.arg(0));
    let mut i = 0;
    // a fixnum element answers Integer#== without a call (a different fixnum: false)
    let fix = t.v(c).is_fixnum() && !crate::rt::redef(crate::rt::R_INT_EQ);
    // a String needle: String elements of another length are unequal without String#==
    let sfix = is_string(t.v(c)) && !crate::rt::redef(crate::rt::R_STR_EQ);
    loop {
        // one read of the roots per stretch without a GC point: the scan below calls nothing
        let (s, t) = (slf.read(c), t.read(c));
        let x = loop {
            let Some(&x) = c.ary(s.v()).get(i) else { return Ok(FALSE) };
            if x == t.v() { return Ok(TRUE); }
            if sfix && is_string(x) && obj_klass(x) == c.vm().c_string.get() {
                if c.str_len(x) == c.str_len(t.v()) && c.str_eq(x, t.v()) { return Ok(TRUE); }
            } else if !(fix && x.is_fixnum()) { break x; }
            i += 1;
        };
        if rb_eq(c, x, t.v())? { return Ok(TRUE); }
        i += 1;
    }
});
// rb_ary_delete: the kept elements are compacted inside the receiver (a Vec of them was no root).
// Precise: p = self and the item; q0 = the last deleted element, q1 = the element being compared.
cfa!(a_delete, |c, a, blk| c.precise_cfunc(a.recv().v(c), &a.first_n(1).vals(c), |c, p| c.park(2, |c, q| {
    q.set(0, UNDEF);
    let (mut i1, mut i2) = (0, 0);
    while let Some(&e) = c.ary(p.get(0)).get(i1) {
        q.set(1, e);
        i1 += 1;
        if crate::gc::eval(c, |c| rb_eq(c, e, p.get(1)))? { q.set(0, q.get(1)); continue; }
        if i1 - 1 != i2 { c.ary_modify(p.get(0))?[i2] = q.get(1); }
        i2 += 1;
    }
    if c.ary_len(p.get(0)) == i2 { return if blk.is_null() { Ok(NIL) } else { crate::gc::eval(c, |c| yield1(c, blk, p.get(1))) }; }
    c.ary_modify(p.get(0))?.truncate(i2);
    Ok(q.get(0))
})));
cfa!(a_delete_at, |c, a, blk| {
    let i = num_to_long(c, a.arg(0).v(c))?;
    // CRuby returns nil for an index out of range before the frozen check
    let n = c.ary_len(a.recv().v(c));
    match norm_index(i, n) { Some(i) if i < n => Ok(c.ary_modify(a.recv().v(c))?.remove(i)), _ => Ok(NIL) }
});
cfa!(a_compact, |c, a, blk| Ok(c.ary_from_vec(c.ary(a.recv().v(c)).iter().copied().filter(|x| *x != NIL).collect())));
cfa!(a_compact_b, |c, a, blk| { let v = c.ary_modify(a.recv().v(c))?; let n = v.len(); v.retain(|x| *x != NIL); Ok(if v.len() == n { NIL } else { a.recv().v(c) }) });
/// q0: the path, a Ruby Array [self, ..., the Array being flattened] (the recursion check compares identities,
/// which a move keeps); q1: the result; q2: the element across #to_ary.  A fresh #to_ary result is on the path.
fn flatten_into(c: &mut Ctx, depth: i64, q: &crate::gc::Park<'_>) -> Result<bool, Esc> {
    let mut changed = false;
    let lvl = c.ary_len(q.get(0)) - 1;
    let n = c.ary_len(c.ary_get(q.get(0), lvl));
    for i in 0..n {
        let x = c.ary_get(c.ary_get(q.get(0), lvl), i);
        q.set(2, x);
        let sub = if depth != 0 { if is_array(x) { Some(x) } else if crate::rt::conv_target(x) && !is_hash(x) && !is_string(x) { crate::gc::eval(c, |c| check_array(c, x))? } else { None } } else { None };
        match sub {
            Some(arr) => {
                if depth < 0 && c.ary(q.get(0)).contains(&arr) { return arg_err(c, "tried to flatten recursive array"); }
                c.ary_push(q.get(0), arr);
                flatten_into(c, depth - 1, q)?;
                let p = q.get(0);
                let l = c.ary_len(p);
                c.ary_mut(p).truncate(l - 1);
                changed = true;
            }
            None => c.ary_push(q.get(1), q.get(2)),
        }
    }
    Ok(changed)
}
/// Flatten self (re-read from the path's root after the flattening runs #to_ary).
fn flatten_run(c: &mut Ctx, slf: Value, depth: i64, bang: bool) -> RV {
    c.park(3, |c, q| {
        let path = c.ary_new_from(&[slf]);
        q.set(0, path);
        let out = c.ary_new();
        q.set(1, out);
        let ch = flatten_into(c, depth, &q)?;
        if !bang { return Ok(q.get(1)); }
        let s = c.ary_get(q.get(0), 0);
        *c.ary_mut(s) = c.ary(q.get(1)).to_vec().into();
        Ok(if ch { s } else { NIL })
    })
}
cfa!(a_flatten, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let depth = if a.is_empty() || a.arg(0).v(c) == NIL { -1 } else { num_to_int32(c, a.arg(0).v(c))? };
    flatten_run(c, a.recv().v(c), depth as i64, false)
});
cfa!(a_flatten_b, |c, a, blk| { a.check_argc(c, 0, 1)?;
    c.ary_modify(a.recv().v(c))?;
    let depth = if a.is_empty() || a.arg(0).v(c) == NIL { -1 } else { num_to_int32(c, a.arg(0).v(c))? };
    flatten_run(c, a.recv().v(c), depth as i64, true)
});
// Precise: park p0 = self; q0 = the seen Hash, q1 = the result Array, q2 = the element.
fn uniq_ary(c: &mut Ctx, slf: Value, blk: Blk) -> RV {
    c.precise_cfunc(slf, &[], |c, p| c.park(3, |c, q| {
        let seen = c.hash_new();
        q.set(0, seen);
        let out = c.ary_new();
        q.set(1, out);
        let mut i = 0;
        while let Some(&x) = c.ary(p.get(0)).get(i) {
            q.set(2, x);
            let k = if blk.is_null() { x } else { crate::gc::eval(c, |c| yield1(c, blk, x))? };
            if crate::gc::eval(c, |c| hash_add_new(c, q.get(0), k, TRUE))? { c.ary_push(q.get(1), q.get(2)); }
            i += 1;
        }
        Ok(q.get(1))
    }))
}
cfa!(a_uniq, |c, a, blk| uniq_ary(c, a.recv().v(c), blk));
cfa!(a_uniq_b, |c, a, blk| { c.ary_modify(a.recv().v(c))?; let r = uniq_ary(c, a.recv().v(c), blk)?; let v = c.ary(r).to_vec(); let ch = v.len() != c.ary_len(a.recv().v(c)); *c.ary_modify(a.recv().v(c))? = v.into(); Ok(if ch { a.recv().v(c) } else { NIL }) });
// sort_values roots the values while comparators run; `v` is written back after the last GC point
cfa!(a_sort, |c, a, blk| { let v = sorted_vec(c, c.ary(a.recv().v(c)).to_vec(), blk)?; Ok(c.ary_from_vec(v)) });
cfa!(a_sort_b, |c, a, blk| c.precise_cfunc(a.recv().v(c), &[], |c, p| {
    c.ary_modify(p.get(0))?;
    let v = if blk.is_null() { sorted_vec(c, c.ary(p.get(0)).to_vec(), blk)? } else { sorted_vec_frozen_checked(c, c.ary(p.get(0)).to_vec(), blk, p.slot(0))? };
    *c.ary_modify(p.get(0))? = v.into();
    Ok(p.get(0))
}));
/// sort! with a block: CRuby re-checks the frozen flag after each comparison (sort_returned); `slf` is re-read from its slot
fn sorted_vec_frozen_checked(c: &mut Ctx, mut v: Vec<Value>, blk: Blk, slf: impl crate::args::Rooted + Copy) -> Result<Vec<Value>, Esc> {
    sort_values(c, &mut v, &mut |c, a, b| {
        let r = yield_cmp(c, blk, a, b).map(|x| x.cmp(&0));
        if is_frozen(slf.v(c)) { return Err(frozen_during_sort(c)); }
        r
    })?;
    Ok(v)
}
#[cold] #[inline(never)]
fn frozen_during_sort(c: &mut Ctx) -> Esc { raise_msg(c, c.vm().c_frozen_error.get(), "array frozen during sort") }
cfa!(a_sort_by_b, |c, a, blk| enum_or(c, a.recv().v(c), "sort_by!", &a.vals(c), blk, |c| {
    c.ary_modify(a.recv().v(c))?;
    let r = funcall(c, a.recv().v(c), s::sort_by, &[], blk)?;
    *c.ary_mut(a.recv().v(c)) = c.ary(r).to_vec().into();
    Ok(a.recv().v(c))
}));
cfa!(a_reverse, |c, a, blk| { let mut v = c.ary(a.recv().v(c)).to_vec(); v.reverse(); Ok(c.ary_from_vec(v)) });
cfa!(a_reverse_b, |c, a, blk| { c.ary_modify(a.recv().v(c))?.reverse(); Ok(a.recv().v(c)) });
cfa!(a_rotate, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let k = if a.is_empty() { 1 } else { num_to_long(c, a.arg(0).v(c))? };
    let mut v = c.ary(a.recv().v(c)).to_vec();
    if !v.is_empty() { let n = v.len() as i64; let r = ((k % n) + n) % n; v.rotate_left(r as usize); }
    Ok(c.ary_from_vec(v))
});
cfa!(a_rotate_b, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let k = if a.is_empty() { 1 } else { num_to_long(c, a.arg(0).v(c))? };
    let v = c.ary_modify(a.recv().v(c))?;
    if !v.is_empty() { let n = v.len() as i64; let r = ((k % n) + n) % n; v.rotate_left(r as usize); }
    Ok(a.recv().v(c))
});
/// rb_check_string_type: a String, the result of #to_str, or None (to_str gave nil / is not there).
fn check_string_type(c: &mut Ctx, x: Value) -> Result<Option<Value>, Esc> {
    if is_string(x) { return Ok(Some(x)); }
    if !crate::rt::conv_target(x) { return Ok(None); }
    // x parked: #to_str may collect and the error message reads x again
    let r = c.park(1, |c, p| {
        p.set(0, x);
        let r = if crate::string::mm_redef() { crate::string::check_funcall(c, x, s::to_str)? }
            else if respond_to(c, x, s::to_str, true) { Some(funcall(c, x, s::to_str, &[], std::ptr::null())?) } else { None };
        match r {
            None => Ok(NIL),
            Some(r) if r == NIL => Ok(NIL),
            Some(r) if is_string(r) => Ok(r),
            Some(r) => { let x = p.get(0); let cls = class_path(c, real_class_of(c, x)); type_err(c, format!("can't convert {} into String ({}#to_str gives {})", cls, cls, class_path(c, real_class_of(c, r)))) }
        }
    })?;
    Ok(if r == NIL { None } else { Some(r) })
}
/// ary_join_1_str: append, the first String also gives its encoding.
fn join_str(c: &mut Ctx, out: &Slot, x: Value, first: &mut bool) -> Result<(), Esc> {
    let e = c.str_enc(x);
    crate::string::str_append_str(c, out.get(), x)?;
    if *first { c.rstring_mut(out.get()).set_enc(e); *first = false; }
    Ok(())
}
// The join helpers take slots (the receiver, the Array being joined, the separator, the result, a nested Array):
// every element conversion may collect (docs/gc_moving_1c.md 3.2).
fn join_ary(c: &mut Ctx, obj: &Slot, ary: &Slot, sep: &Slot, out: &Slot, val: &Slot, first: &mut bool) -> Result<(), Esc> {
    if val.get() == ary.get() { return arg_err(c, "recursive array join"); }
    *first = false;
    if !rec_enter(c, obj.get(), s::join)? { return arg_err(c, "recursive array join"); }
    let r = join_1(c, obj, val, sep, 0, out, first);
    rec_leave(c, obj.get(), s::join);
    r
}
/// ary_join_1: from element i on, converting non-Strings.
fn join_1(c: &mut Ctx, obj: &Slot, ary: &Slot, sep: &Slot, mut i: usize, out: &Slot, first: &mut bool) -> Result<(), Esc> {
    while i < c.ary_len(ary.get()) {
        if i > 0 && sep.get() != NIL { crate::string::str_append_str(c, out.get(), sep.get())?; }
        let x = c.ary_get(ary.get(), i);
        if is_string(x) { join_str(c, out, x, first)?; }
        else {
            // the element (and what it converts to) in slots: the conversions run Ruby code
            c.park(2, |c, q| {
                q.set(0, x);
                if is_array(x) { return join_ary(c, q.slot(0), ary, sep, out, q.slot(0), first); }
                if let Some(t) = check_string_type(c, x)? { return join_str(c, out, t, first); }
                if let Some(t) = if crate::rt::conv_target(q.get(0)) { check_array(c, q.get(0))? } else { None } { q.set(1, t); return join_ary(c, obj, ary, sep, out, q.slot(1), first); }
                let t = crate::rt::srb_tostr(c, q.get(0))?;
                join_str(c, out, t, first)
            })?;
        }
        i += 1;
    }
    Ok(())
}
/// rb_ary_join: the leading Strings as they are, the rest by join_1.
pub fn ary_join_value(c: &mut Ctx, ary: Value, sep: Value) -> RV {
    if c.ary_len(ary) == 0 { if sep != NIL { expect_str(c, sep)?; } return Ok(c.str_new_enc(b"", ENC_ASCII)); }
    // slot 0: the result, 1: sep (#to_str's), 2: the Array.  #to_str of sep and of the elements runs Ruby code
    c.park(3, |c, p| {
        p.set(2, ary); p.set(1, sep);
        if sep != NIL { let s2 = expect_str(c, sep)?; p.set(1, s2); }
        p.set(0, c.str_new_enc(b"", ENC_ASCII));
        let mut i = 0;
        while i < c.ary_len(p.get(2)) {
            let x = c.ary_get(p.get(2), i);
            // a non-String ends the run (its #to_str is still asked once here, as before)
            if !is_string(x) { check_string_type(c, x)?; break; }
            i += 1;
        }
        let max = i.min(c.ary_len(p.get(2)));
        // ary_join_0
        if max > 0 { let e = c.str_enc(c.ary_get(p.get(2), 0)); c.rstring_mut(p.get(0)).set_enc(e); }
        let mut j = 0;
        while j < max {
            let x = c.ary_get(p.get(2), j);
            if !is_string(x) { break; }
            if j > 0 && p.get(1) != NIL { crate::string::str_append_str(c, p.get(0), p.get(1))?; }
            crate::string::str_append_str(c, p.get(0), c.ary_get(p.get(2), j))?;
            j += 1;
        }
        if j < c.ary_len(p.get(2)) { let mut first = j == 0; join_1(c, p.slot(2), p.slot(2), p.slot(1), j, p.slot(0), &mut first)?; }
        Ok(p.get(0))
    })
}
cfa!(a_join, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    let sep = if a.is_empty() || a.arg(0).v(c) == NIL {
        let s2 = gvar_get(c, intern(b"$,"))?;
        // the warning may collect: $,'s value parked across it
        if s2 != NIL { c.park(1, |c, p| { p.set(0, s2); warn_deprecated(c, "$, is set to non-nil value")?; Ok(p.get(0)) })? } else { s2 }
    } else { a.arg(0).v(c) };
    ary_join_value(c, a.recv().v(c), sep)
});
cfa!(a_to_a, |c, a, blk| if obj_klass(a.recv().v(c)) == c.vm().c_array.get() { Ok(a.recv().v(c)) } else { Ok(c.ary_from_vec(c.ary(a.recv().v(c)).to_vec())) });
cfa!(a_to_ary, |c, a, blk| Ok(a.recv().v(c)));
cfa!(a_entries, |c, a, blk| Ok(c.ary_from_vec(c.ary(a.recv().v(c)).to_vec())));
cfa!(a_to_h, |c, a, blk| {
    // the result and the current pair parked (the block's result is held by nothing else)
    c.park(2, |c, q| {
    q.set(0, c.hash_new());
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let pair = if blk.is_null() { x } else { yield1(c, blk, x)? };
        q.set(1, pair);
        let p = match check_array(c, pair)? { Some(p) => p, None => { let k = real_class_of(c, q.get(1)); return type_err(c, format!("wrong element type {} at {} (expected array)", class_path(c, k), i)) } };
        q.set(1, p);
        if c.ary_len(p) != 2 { return arg_err(c, format!("wrong array length at {} (expected 2, was {})", i, c.ary_len(p))); }
        hash_aset(c, q.get(0), c.ary_get(p, 0), c.ary_get(p, 1))?;
        i += 1;
    }
    Ok(q.get(0))
    })
});
pub fn ary_inspect(c: &mut Ctx, slf: impl Rooted) -> RV {
    if c.ary_len(slf.v(c)) == 0 { return Ok(c.str_new_enc(b"[]", ENC_ASCII)); }
    if !rec_enter(c, slf.v(c), s::inspect)? { return Ok(c.str_new_enc(b"[...]", ENC_ASCII)); }
    // the result parked: each element's inspect may collect
    let r = c.park(1, |c, p| {
        p.set(0, c.str_new_enc(b"[", ENC_BINARY));
        let mut i = 0;
        loop {
            let s = slf.read(c);
            if i >= c.ary_len(s.v()) { break; }
            let s2 = inspect_value(c, c.ary_get(s.v(), i))?;
            let out = p.get(0);
            if i > 0 { c.rstring_mut(out).b.extend_from_slice(b", "); }
            else { let e = c.str_enc(s2); c.rstring_mut(out).set_enc(e); }
            crate::string::str_append_str(c, out, s2)?;
            i += 1;
        }
        c.rstring_mut(p.get(0)).b.extend_from_slice(b"]");
        Ok(p.get(0))
    });
    rec_leave(c, slf.v(c), s::inspect);
    r
}
cfa!(a_inspect, |c, a, blk| ary_inspect(c, a.recv()));
cfa!(a_eq, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    {
        // Locals: good until the first call that takes the context mutably
        let (s, o) = (slf.read(c), o.read(c));
        if s.v() == o.v() { return Ok(TRUE); }
        if is_array(o.v()) && c.ary_len(s.v()) != c.ary_len(o.v()) { return Ok(FALSE); }
    }
    if !is_array(o.v(c)) {
        if crate::builtins::kernel::rb_respond_to(c, o.v(c), s::to_ary)? { let r = funcall(c, o.v(c), s::eq, &[slf.v(c)], std::ptr::null())?; return Ok(Value::bool(r.truthy())); }
        return Ok(FALSE);
    }
    // No guard active: the quick pairs have no effect, so the guard is entered at the first pair that needs a call
    let mut start = 0;
    if rec_idle(s::eq) {
        let (sl, ol) = (slf.v(c), o.v(c));
        let n = c.ary_len(sl).min(c.ary_len(ol));
        while start < n {
            match eq_quick(c, c.ary_get(sl, start), c.ary_get(ol, start)) { Some(true) => start += 1, Some(false) => return Ok(FALSE), None => break }
        }
        if start == n { return Ok(Value::bool(c.ary_len(sl) == c.ary_len(ol))); }
    }
    if !rec_enter(c, slf.v(c), s::eq)? { return Ok(TRUE); }
    let mut i = start;
    let r: Result<bool, Esc> = (|| {
        loop {
            // one read of the roots per stretch without a GC point: eq_quick cannot collect
            let (s, o) = (slf.read(c), o.read(c));
            let (x, y) = loop {
                if i >= c.ary_len(s.v()).min(c.ary_len(o.v())) { return Ok(c.ary_len(s.v()) == c.ary_len(o.v())); }
                let (x, y) = (c.ary_get(s.v(), i), c.ary_get(o.v(), i));
                match eq_quick(c, x, y) { Some(true) => i += 1, Some(false) => return Ok(false), None => break (x, y) }
            };
            if !funcall(c, x, s::eq, &[y], std::ptr::null())?.truthy() { return Ok(false); }
            i += 1;
        }
    })();
    rec_leave(c, slf.v(c), s::eq);
    Ok(Value::bool(r?))
});
cfa!(a_eql, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    {
        let (s, o) = (slf.read(c), o.read(c));
        if s.v() == o.v() { return Ok(TRUE); }
        if !is_array(o.v()) || c.ary_len(s.v()) != c.ary_len(o.v()) { return Ok(FALSE); }
    }
    // No guard active: the quick pairs have no effect, so the guard is entered at the first pair that needs a call
    let mut start = 0;
    if rec_idle(s::eql_p) {
        let (sl, ol) = (slf.v(c), o.v(c));
        let n = c.ary_len(sl).min(c.ary_len(ol));
        while start < n {
            match eql_quick(c, c.ary_get(sl, start), c.ary_get(ol, start)) { Some(true) => start += 1, Some(false) => return Ok(FALSE), None => break }
        }
        if start == n { return Ok(Value::bool(c.ary_len(sl) == c.ary_len(ol))); }
    }
    if !rec_enter(c, slf.v(c), s::eql_p)? { return Ok(TRUE); }
    let mut i = start;
    let r: Result<bool, Esc> = (|| {
        loop {
            let (s, o) = (slf.read(c), o.read(c));
            let (x, y) = loop {
                if i >= c.ary_len(s.v()).min(c.ary_len(o.v())) { return Ok(c.ary_len(s.v()) == c.ary_len(o.v())); }
                let (x, y) = (c.ary_get(s.v(), i), c.ary_get(o.v(), i));
                match eql_quick(c, x, y) { Some(true) => i += 1, Some(false) => return Ok(false), None => break (x, y) }
            };
            if !funcall(c, x, s::eql_p, &[y], std::ptr::null())?.truthy() { return Ok(false); }
            i += 1;
        }
    })();
    rec_leave(c, slf.v(c), s::eql_p);
    Ok(Value::bool(r?))
});
cfa!(a_hash, |c, a, blk| { let h = ary_hash(c, a.recv().v(c))?; Ok(Value::fix((h >> 2) as i64)) });
/// `a <=> b` for fixnum / flonum / plain String pairs whose <=> is the builtin (None: call it).  No GC point.
#[inline(always)]
fn cmp_quick(c: &Ctx, a: Value, b: Value) -> Option<Value> {
    use crate::rt::*;
    let r = redef_word();
    let ord = |o: std::cmp::Ordering| Value::fix(o as i64);
    if a.is_fixnum() {
        if r & R_INT_CMP != 0 { return None; }
        if b.is_fixnum() { return Some(ord(a.as_fix().cmp(&b.as_fix()))); }
        // a fixnum within 2^53 converts to f64 exactly
        if b.is_flonum() && a.as_fix().unsigned_abs() < (1 << 53) { return Some((a.as_fix() as f64).partial_cmp(&b.flonum_val()).map(ord).unwrap_or(NIL)); }
        None
    } else if a.is_flonum() {
        if r & R_FLO_CMP != 0 { return None; }
        let x = a.flonum_val();
        if b.is_flonum() { return Some(x.partial_cmp(&b.flonum_val()).map(ord).unwrap_or(NIL)); }
        if b.is_fixnum() && b.as_fix().unsigned_abs() < (1 << 53) { return Some(x.partial_cmp(&(b.as_fix() as f64)).map(ord).unwrap_or(NIL)); }
        None
    } else if a.is_sym() {
        if r & R_SYM_CMP != 0 || !b.is_sym() { return None; }
        Some(ord(crate::symbol::sym_bytes(a.as_sym()).cmp(crate::symbol::sym_bytes(b.as_sym()))))
    } else if is_string(a) && is_string(b) && r & R_STR_CMP == 0 && obj_klass(a) == c.vm().c_string.get() && obj_klass(b) == c.vm().c_string.get() {
        Some(ord(c.str_cmp(a, b)))
    } else { None }
}
cfa!(a_cmp, |c, a, blk| {
    let o = if is_array(a.arg(0).v(c)) { a.arg(0).v(c) } else if a.arg(0).v(c).is_heap() { match check_array(c, a.arg(0).v(c))? { Some(o) => o, None => return Ok(NIL) } } else { return Ok(NIL) };
    if a.recv().v(c) == o { return Ok(Value::fix(0)); }
    // No guard active: the quick pairs have no effect, so the guard is entered at the first element that needs a call
    // (the same state as entering it first).  `start`: the elements before it compared equal.
    let mut start = 0;
    if rec_idle(s::cmp) {
        let (xs, ys) = (c.ary(a.recv().v(c)), c.ary(o));
        let n = xs.len().min(ys.len());
        let int_ok = crate::rt::redef_word() & crate::rt::R_INT_CMP == 0;
        while start < n {
            let (x, y) = (xs[start], ys[start]);
            if int_ok && x.is_fixnum() && y.is_fixnum() {
                if x != y { return Ok(Value::fix(x.as_fix().cmp(&y.as_fix()) as i64)); }
                start += 1;
                continue;
            }
            match cmp_quick(c, x, y) {
                Some(r) if r == Value::fix(0) => start += 1,
                Some(r) => return Ok(r),
                None => break,
            }
        }
        if start == n { return Ok(Value::fix((xs.len() as i64 - ys.len() as i64).signum())); }
    }
    // the other Array in a slot: the element comparisons run Ruby code
    crate::gc::result_slot(c, |c, p| {
        p.set(o);
        // recursive_cmp under rb_exec_recursive_paired: a recursive pair compares by length
        if rec_enter(c, a.recv().v(c), s::cmp)? {
            let r = (|| -> RV {
                let mut i = start;
                while i < c.ary_len(a.recv().v(c)) && i < c.ary_len(crate::gc::kept(p, o)) {
                    let (x, y) = (c.ary_get(a.recv().v(c), i), c.ary_get(crate::gc::kept(p, o), i));
                    let r = match cmp_quick(c, x, y) { Some(r) => r, None => funcall(c, x, s::cmp, &[y], std::ptr::null())? };
                    if r != Value::fix(0) { return Ok(r); }
                    i += 1;
                }
                Ok(UNDEF)
            })();
            rec_leave(c, a.recv().v(c), s::cmp);
            let r = r?;
            if r != UNDEF { return Ok(r); }
        }
        Ok(Value::fix((c.ary_len(a.recv().v(c)) as i64 - c.ary_len(crate::gc::kept(p, o)) as i64).signum()))
    })
});
cfa!(a_plus, |c, a, blk| { let o = expect_array(c, a.arg(0).v(c))?; let mut v = c.ary(a.recv().v(c)).to_vec(); v.extend_from_slice(c.ary(o)); Ok(c.ary_from_vec(v)) });
/// rb_eql: identity, opt_equality_specialized (unless == is redefined), then #eql?.
pub fn rb_eql(c: &mut Ctx, a: Value, b: Value) -> Result<bool, Esc> {
    if let Some(r) = eql_quick(c, a, b) { return Ok(r); }
    Ok(funcall(c, a, s::eql_p, &[b], std::ptr::null())?.truthy())
}
/// rb_eql's answers that need no call (None: #eql? must be called).  `&Ctx`: no GC point.
#[inline(always)]
pub fn eql_quick(c: &Ctx, a: Value, b: Value) -> Option<bool> {
    use crate::rt::{redef, R_INT_EQ, R_FLO_EQ, R_IMM_EQ, R_STR_EQ};
    if a == b { return Some(true); }
    if a.is_fixnum() && b.is_fixnum() && !redef(R_INT_EQ) { return Some(false); }
    if a.is_flonum() && b.is_flonum() && !redef(R_FLO_EQ) { return Some(false); }
    if a.is_sym() && b.is_sym() && !redef(R_IMM_EQ) { return Some(false); }
    if a.is_heap() {
        let k = obj_klass(a);
        if k == c.vm().c_float.get() && is_float(b) && !redef(R_FLO_EQ) { return Some(float_val(a) == float_val(b)); }
        if k == c.vm().c_string.get() && is_string(b) && !redef(R_STR_EQ) { return Some(c.str_eq(a, b)); }
    }
    None
}
/// rb_ary_includes_by_eql
// the Array and x parked while #eql? runs; the caller's copies are stale afterwards
fn includes_by_eql(c: &mut Ctx, ary: Value, x: Value) -> Result<bool, Esc> {
    c.park(2, |c, q| {
        q.set(0, ary); q.set(1, x);
        let mut i = 0;
        while i < c.ary_len(q.get(0)) { let e = c.ary_get(q.get(0), i); if rb_eql(c, q.get(1), e)? { return Ok(true); } i += 1; }
        Ok(false)
    })
}
// array.c's set operations: arrays up to SMALL_ARRAY_LEN are scanned with rb_eql, longer ones hashed
const SMALL_ARRAY_LEN: usize = 16;
// the Hash parked while the elements' #hash / #eql? run (o is the caller's)
fn ary_set_hash(c: &mut Ctx, o: Value) -> RV {
    c.park(2, |c, q| {
        q.set(1, o);
        q.set(0, c.hash_new());
        let mut i = 0;
        while i < c.ary_len(q.get(1)) { let x = c.ary_get(q.get(1), i); hash_add_new(c, q.get(0), x, x)?; i += 1; }
        Ok(q.get(0))
    })
}
// Array#- / #& / #intersect?: the converted argument, the result and the Hash parked (#to_ary, #hash and #eql? run)
cfa!(a_minus, |c, a, blk| c.park(3, |c, q| {
    let o = expect_array(c, a.arg(0).v(c))?;
    q.set(0, o);
    if c.ary_len(o) == 0 { return Ok(c.ary_from_vec(c.ary(a.recv().v(c)).to_vec())); }
    q.set(1, c.ary_new());
    let small = c.ary_len(a.recv().v(c)) <= SMALL_ARRAY_LEN || c.ary_len(q.get(0)) <= SMALL_ARRAY_LEN;
    if !small { let h = ary_set_hash(c, q.get(0))?; q.set(2, h); }
    // the element is read again by its index after #eql? / #hash ran
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let has = if small { includes_by_eql(c, q.get(0), x)? } else { hash_lookup(c, q.get(2), x)?.is_some() };
        if !has { if let Some(&x) = c.ary(a.recv().v(c)).get(i) { c.ary_push(q.get(1), x); } }
        i += 1;
    }
    Ok(q.get(1))
}));
// rb_ary_difference_multi
// Precise: p = self and the arguments, each replaced by its Array or its Hash; q0 = the result, q1 = the element.
cfa!(a_difference, |c, a, blk| c.precise_cfunc(a.recv().v(c), &a.vals(c), |c, p| c.park(2, |c, q| {
    let len = c.ary_len(p.get(0));
    let mut hashed = Vec::with_capacity(a.len());
    for j in 1..=a.len() {
        let o = crate::gc::eval(c, |c| expect_array(c, p.get(j)))?;
        p.set(j, o);
        let h = len > SMALL_ARRAY_LEN && c.ary_len(o) > SMALL_ARRAY_LEN;
        if h { let s = crate::gc::eval(c, |c| ary_set_hash(c, p.get(j)))?; p.set(j, s); }
        hashed.push(h);
    }
    let out = c.ary_new();
    q.set(0, out);
    let mut i = 0;
    'el: while let Some(&x) = c.ary(p.get(0)).get(i) {
        i += 1;
        q.set(1, x);
        for (j, &h) in hashed.iter().enumerate() {
            let (o, x) = (p.get(j + 1), q.get(1));
            let has = crate::gc::eval(c, |c| if h { Ok(hash_lookup(c, o, x)?.is_some()) } else { includes_by_eql(c, o, x) })?;
            if has { continue 'el; }
        }
        c.ary_push(q.get(0), q.get(1));
    }
    Ok(q.get(0))
})));
cfa!(a_mul, |c, a, blk| {
    if is_string(a.arg(0).v(c)) { return a_join::call(c, a.recv().v(c), &a.vals(c), blk); }
    if a.arg(0).v(c).is_heap() && !a.arg(0).v(c).is_fixnum() { if let Some(sv) = check_string_type(c, a.arg(0).v(c))? { return ary_join_value(c, a.recv().v(c), sv); } }
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative argument"); }
    let l = c.ary_len(a.recv().v(c)) as i64;
    if l > 0 { match l.checked_mul(n) { Some(t) => alloc_check(c, t)?, None => return arg_err(c, "argument too big") } }
    let v = c.ary(a.recv().v(c));
    Ok(c.ary_from_vec(v.iter().copied().cycle().take(v.len() * n as usize).collect()))
});
cfa!(a_and, |c, a, blk| c.park(3, |c, q| {
    let o = expect_array(c, a.arg(0).v(c))?;
    q.set(0, o);
    q.set(1, c.ary_new());
    if c.ary_len(a.recv().v(c)) == 0 || c.ary_len(q.get(0)) == 0 { return Ok(q.get(1)); }
    let small = c.ary_len(a.recv().v(c)) <= SMALL_ARRAY_LEN && c.ary_len(q.get(0)) <= SMALL_ARRAY_LEN;
    if !small { let h = ary_set_hash(c, q.get(0))?; q.set(2, h); }
    // the element is read again by its index after #eql? / #hash ran
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let take = if small {
            includes_by_eql(c, q.get(0), x)? && { let Some(&x) = c.ary(a.recv().v(c)).get(i) else { break }; !includes_by_eql(c, q.get(1), x)? }
        } else { hash_delete(c, q.get(2), x)?.is_some() };
        if take { if let Some(&x) = c.ary(a.recv().v(c)).get(i) { c.ary_push(q.get(1), x); } }
        i += 1;
    }
    Ok(q.get(1))
}));
// the running result parked across each a_and
cfa!(a_intersection, |c, a, blk| c.park(1, |c, q| { q.set(0, c.ary_from_vec(c.ary(a.recv().v(c)).to_vec())); for i in 0..a.len() { let r = a_and::call(c, q.get(0), &[a.arg(i).v(c)], blk)?; q.set(0, r); } Ok(q.get(0)) }));
cfa!(a_intersect_p, |c, a, blk| c.park(2, |c, q| {
    let o = expect_array(c, a.arg(0).v(c))?;
    q.set(0, o);
    if c.ary_len(a.recv().v(c)) == 0 || c.ary_len(o) == 0 { return Ok(FALSE); }
    if c.ary_len(a.recv().v(c)) <= SMALL_ARRAY_LEN && c.ary_len(o) <= SMALL_ARRAY_LEN {
        let mut i = 0;
        while let Some(&x) = c.ary(a.recv().v(c)).get(i) { i += 1; if includes_by_eql(c, q.get(0), x)? { return Ok(TRUE); } }
        return Ok(FALSE);
    }
    // the longer one is scanned, the shorter hashed: both read from their slots at each use
    let self_long = c.ary_len(a.recv().v(c)) > c.ary_len(q.get(0));
    let h = ary_set_hash(c, if self_long { q.get(0) } else { a.recv().v(c) })?;
    q.set(1, h);
    let mut i = 0;
    while let Some(&x) = c.ary(if self_long { a.recv().v(c) } else { q.get(0) }).get(i) { i += 1; if hash_lookup(c, q.get(1), x)?.is_some() { return Ok(TRUE); } }
    Ok(FALSE)
}));
/// rb_ary_union: append the elements of `ary` not yet in `out` (rb_eql scan)
fn union_scan(c: &mut Ctx, out: Value, ary: Value) -> Result<(), Esc> {
    c.park(2, |c, q| {
        q.set(0, out); q.set(1, ary);
        let mut i = 0;
        while let Some(&x) = c.ary(q.get(1)).get(i) {
            if !includes_by_eql(c, q.get(0), x)? { if let Some(&x) = c.ary(q.get(1)).get(i) { c.ary_push(q.get(0), x); } }
            i += 1;
        }
        Ok(())
    })
}
cfa!(a_or, |c, a, blk| a_union::call(c, a.recv().v(c), &a.first_n(1).vals(c), blk));
// Precise: p = self and the arguments, each replaced by its Array; q0 = the result.
cfa!(a_union, |c, a, blk| c.precise_cfunc(a.recv().v(c), &a.vals(c), |c, p| c.park(1, |c, q| {
    let mut sum = c.ary_len(p.get(0));
    for j in 1..=a.len() { let o = crate::gc::eval(c, |c| expect_array(c, p.get(j)))?; p.set(j, o); sum += c.ary_len(o); }
    if sum <= SMALL_ARRAY_LEN {
        let out = c.ary_new();
        q.set(0, out);
        for j in 0..=a.len() { crate::gc::eval(c, |c| union_scan(c, q.get(0), p.get(j)))?; }
        return Ok(q.get(0));
    }
    // no GC point between the copies and the allocation (ary_from_vec roots its Vec)
    let mut v = c.ary(p.get(0)).to_vec();
    for j in 1..=a.len() { v.extend_from_slice(c.ary(p.get(j))); }
    let all = c.ary_from_vec(v);
    crate::gc::eval(c, |c| a_uniq::call(c, all, &[], Blk::NONE))
})));
// Precise: p = self and the arguments.  Two or more are converted into a hidden Array first
// (rb_ary_concat_multi): a #to_ary result is referenced only by it while the next one runs.
cfa!(a_concat, |c, a, blk| {
    c.ary_modify(a.recv().v(c))?;
    c.precise_cfunc(a.recv().v(c), &a.vals(c), |c, p| match a.len() {
        0 => Ok(p.get(0)),
        1 => { let o = crate::gc::eval(c, |c| expect_array(c, p.get(1)))?; c.ary_concat(p.get(0), o); Ok(p.get(0)) }
        n => c.park(1, |c, q| {
            let add = c.ary_new();
            q.set(0, add);
            for j in 1..=n { let o = crate::gc::eval(c, |c| expect_array(c, p.get(j)))?; c.ary_concat(q.get(0), o); }
            c.ary_concat(p.get(0), q.get(0));
            Ok(p.get(0))
        }),
    })
});
cfa!(a_clear, |c, a, blk| { c.ary_modify(a.recv().v(c))?.clear(); Ok(a.recv().v(c)) });
cfa!(a_replace, |c, a, blk| {
    c.ary_modify(a.recv().v(c))?;   // CRuby checks frozen before converting the argument
    let o = expect_array(c, a.arg(0).v(c))?;
    let (dst, others) = c.ary_mut_and(a.recv().v(c));
    if let Some(src) = others.ary(o) { dst.clear(); dst.extend_from_slice(src); }
    Ok(a.recv().v(c))
});
cfa!(a_fill, |c, a, blk| {
    // the arguments are read from their slots at each use: to_int runs Ruby code
    let off = if blk.is_null() { a.check_argc(c, 1, 3)?; 1 } else { a.check_argc(c, 0, 2)?; 0 };
    let rlen = a.len() - off;
    let n = c.ary_len(a.recv().v(c)) as i64;
    let range = if rlen == 1 && is_range(a.arg(off).v(c)) { Some(crate::range::range_beg_len(c, a.arg(off).v(c), n, 1)?) } else { None };
    let (st, l) = match range {
        Some(Some((s2, l))) => (s2, l),
        Some(None) => { c.ary_modify(a.recv().v(c))?; return Ok(a.recv().v(c)); }
        None if rlen == 0 => (0, n),
        None => {
            let s2 = if a.arg(off).v(c) == NIL { 0 } else { num_to_long(c, a.arg(off).v(c))? };
            let s2 = if s2 < 0 { (s2 + n).max(0) } else { s2 };
            let l = if rlen > 1 && a.arg(off + 1).v(c) != NIL { num_to_long(c, a.arg(off + 1).v(c))? } else { n - s2 };
            (s2, l)
        }
    };
    c.ary_modify(a.recv().v(c))?;
    if l < 0 { return Ok(a.recv().v(c)); }
    if st >= ARY_MAX || l > ARY_MAX - st { return arg_err(c, "argument too big"); }
    let e = st + l;
    if e > n { alloc_check(c, e)?; c.ary_mut(a.recv().v(c)).resize(e as usize, NIL); }
    for i in st..e {
        let v = if blk.is_null() { a.arg(0).v(c) } else { yield1(c, blk, Value::fix(i))? };
        // CRuby re-checks frozen after each block call and stops once the array is shorter than i
        let arr = if blk.is_null() { c.ary_mut(a.recv().v(c)) } else { c.ary_modify(a.recv().v(c))? };
        if i as usize >= arr.len() { if blk.is_null() { arr.resize(i as usize + 1, NIL); } else { break; } }
        arr[i as usize] = v;
    }
    Ok(a.recv().v(c))
});
cfa!(a_slice_b, |c, a, blk| { a.check_argc(c, 1, 2)?;
    c.ary_modify(a.recv().v(c))?;
    let n = c.ary_len(a.recv().v(c));
    if a.len() == 2 {
        let st = num_to_long(c, a.arg(0).v(c))?; let l = num_to_long(c, a.arg(1).v(c))?; let n = c.ary_len(a.recv().v(c));
        let st = if st < 0 { st + n as i64 } else { st };
        if st < 0 || st as usize > n || l < 0 { return Ok(NIL); }
        let e = (st as usize + l as usize).min(n);
        let removed: Vec<Value> = c.ary_mut(a.recv().v(c)).drain(st as usize..e).collect();
        return Ok(c.ary_from_vec(removed));
    }
    if is_range(a.arg(0).v(c)) {
        return match crate::range::range_beg_len(c, a.arg(0).v(c), n as i64, 0)? {
            Some((st, l)) => { let n = c.ary_len(a.recv().v(c)) as i64; if st > n { return Ok(NIL); } let e = (st + l).min(n) as usize; let removed: Vec<Value> = c.ary_mut(a.recv().v(c)).drain(st as usize..e).collect(); Ok(c.ary_from_vec(removed)) }
            None => Ok(NIL),
        };
    }
    let i = num_to_long(c, a.arg(0).v(c))?;
    match norm_index(i, n) { Some(i) if i < n => Ok(c.ary_mut(a.recv().v(c)).remove(i)), _ => Ok(NIL) }
});
pub fn minmax_impl(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk, want_max: bool) -> RV {
    let cmpf = |c: &mut Ctx, x: Value, y: Value| -> Result<std::cmp::Ordering, Esc> {
        if blk.is_null() { rb_cmp(c, x, y) } else { yield_cmp(c, blk, x, y).map(|v| v.cmp(&0)) }
    };
    check_argc(c, a, 0, 1)?;
    if !a.is_empty() && a[0] != NIL {
        // the receiver parked: the count's #to_int may collect
        return c.park(1, |c, q| {
            q.set(0, slf);
            let n = Nmin::size(c, a[0], false)?;
            if n == 0 { return Ok(c.ary_new()); }
            // slot 0 the receiver, slot 1 the Nmin state
            c.precise_cfunc(q.get(0), &[NIL], |c, p| {
                let d = Nmin::state(c, n, false, want_max);
                p.set(1, d);
                let nm = Nmin::on(c, p.slot(1), blk);
                let mut i = 0;
                while let Some(&x) = c.ary(p.get(0)).get(i) { nm.add(c, x, NIL)?; i += 1; }
                nm.finish(c)
            })
        });
    }
    let mut best = NIL; let mut first = true;
    let mut i = 0;
    if blk.is_null() && c.ary(slf).first().is_some_and(|v| v.is_fixnum()) && !crate::rt::redef(crate::rt::R_INT_CMP) {
        // ary_max_opt_fixnum / ary_min_opt_fixnum: up to the first non-fixnum, then the generic loop
        let v = c.ary(slf);
        best = v[0]; first = false; i = 1;
        while let Some(&x) = v.get(i) {
            if !x.is_fixnum() { break; }
            if (want_max && x.as_fix() > best.as_fix()) || (!want_max && x.as_fix() < best.as_fix()) { best = x; }
            i += 1;
        }
    }
    // slots (parks under feature precise): best, the receiver, the element; <=> and the block may collect
    use crate::gc::{kept, result_slot};
    result_slot(c, |c, sb| result_slot(c, |c, ss| result_slot(c, |c, sx| {
        ss.set(slf); sb.set(best);
        while let Some(&x) = c.ary(kept(ss, slf)).get(i) {
            sx.set(x);
            if first { best = x; first = false; sb.set(best); }
            else if blk.is_null() {
                // ary_max_generic / ary_min_generic: the current best is the receiver of <=>
                let o = rb_cmp(c, kept(sb, best), x)?;
                if (want_max && o.is_lt()) || (!want_max && o.is_gt()) { best = kept(sx, x); sb.set(best); } else { best = kept(sb, best); }
            } else {
                let o = cmpf(c, x, kept(sb, best))?;
                if (want_max && o.is_gt()) || (!want_max && o.is_lt()) { best = kept(sx, x); sb.set(best); } else { best = kept(sb, best); }
            }
            i += 1;
        }
        Ok(kept(sb, best))
    })))
}
/// rb_nmin_run (enum.c): the n smallest (rev: largest) of the values given to `add`, compared in
/// CRuby's order (a quickselect over a buffer of 4n, then a sort).  by: the values come with keys.
/// The Values live in a state Array held by a slot, re-read after every comparison (a GC point):
/// [buf, limit, flags (1 limit set, 2 rev, 4 by), n].
pub struct Nmin<'a, 'p> { st: &'p crate::slots::Slot, n: usize, rev: bool, by: bool, blk: Blk<'a> }
impl<'a, 'p> Nmin<'a, 'p> {
    /// n, checked (0: nothing to collect, as CRuby returns before iterating).
    pub fn size(c: &mut Ctx, num: Value, by: bool) -> Result<usize, Esc> {
        let n = num_to_long(c, num)?;
        if n < 0 { return arg_err(c, format!("negative size ({})", n)); }
        if n != 0 && i64::MAX / 4 / (if by { 2 } else { 1 }) < n { return arg_err(c, "too big size"); }
        Ok(n as usize)
    }
    /// A new state Array for n > 0.
    pub fn state(c: &mut Ctx, n: usize, by: bool, rev: bool) -> Value {
        let buf = c.ary_new();
        c.ary_new_from(&[buf, NIL, Value::fix((rev as i64) << 1 | (by as i64) << 2), Value::fix(n as i64)])
    }
    /// The collector over the state in `st`; the block is not in the state (a Cfunc block passes its outer block).
    pub fn on(c: &Ctx, st: &'p crate::slots::Slot, blk: Blk<'a>) -> Self {
        let d = st.get();
        let fl = c.ary_get(d, 2).as_fix();
        Nmin { st, n: c.ary_get(d, 3).as_fix() as usize, rev: fl & 2 != 0, by: fl & 4 != 0, blk }
    }
    fn w(&self) -> usize { if self.by { 2 } else { 1 } }
    fn buf(&self, c: &Ctx) -> Value { c.ary_get(self.st.get(), 0) }
    fn limit(&self, c: &Ctx) -> Option<Value> {
        let d = self.st.get();
        (c.ary_get(d, 2).as_fix() & 1 != 0).then(|| c.ary_get(d, 1))
    }
    fn cmp(&self, c: &mut Ctx, a: Value, b: Value) -> Result<i64, Esc> {
        let (by, blk) = (self.by, self.blk);
        crate::gc::eval(c, |c| {
            if !by && !blk.is_null() { return yield_cmp(c, blk, a, b); }
            Ok(rb_cmp(c, a, b)? as i64)
        })
    }
    pub fn add(&self, c: &mut Ctx, v: Value, key: Value) -> Result<(), Esc> {
        let w = self.w();
        // into buf before the comparison with the limit, dropped again if it does not qualify
        let buf = self.buf(c);
        if self.by { c.ary_push(buf, key); }
        c.ary_push(buf, v);
        if let Some(l) = self.limit(c) {
            let cv = c.ary_get(buf, c.ary_len(buf) - w);
            let k = self.cmp(c, cv, l)?;
            if (if self.rev { -k } else { k }) >= 0 {
                let buf = self.buf(c);
                let len = c.ary_len(buf);
                c.ary_mut(buf).truncate(len - w);
                return Ok(());
            }
        }
        if c.ary_len(self.buf(c)) == self.n * 4 * w { self.filter(c)?; }
        Ok(())
    }
    fn filter(&self, c: &mut Ctx) -> Result<(), Esc> {
        let (n, w, st) = (self.n, self.w(), self.st);
        let curlen = c.ary_len(self.buf(c)) / w;
        if curlen <= n { return Ok(()); }
        let swap = |c: &mut Ctx, i: usize, j: usize| { let buf = c.ary_get(st.get(), 0); let b = c.ary_mut(buf); for k in 0..w { b.swap(i * w + k, j * w + k); } };
        let (mut left, mut right) = (0usize, curlen - 1);
        let store_index;
        loop {
            let mut pivot = left + (right - left) / 2;
            let mut pivots = 1;
            swap(c, pivot, right);
            pivot = right;
            let mut store = left;
            let mut i = left;
            while i + pivots <= right {
                let (x, y) = { let buf = self.buf(c); (c.ary_get(buf, i * w), c.ary_get(buf, pivot * w)) };
                let k = self.cmp(c, x, y)?;
                let k = if self.rev { -k } else { k };
                if k == 0 { swap(c, i, right - pivots); pivots += 1; continue; }
                if k < 0 { swap(c, i, store); store += 1; }
                i += 1;
            }
            let mut j = store;
            let mut i = right;
            while right < i + pivots { if i <= j { break; } swap(c, j, i); j += 1; i -= 1; }
            if store <= n && n <= store + pivots { store_index = store; break; }
            if n < store { right = store - 1; } else { left = store + pivots; }
        }
        let buf = self.buf(c);
        let l = c.ary_get(buf, store_index * w);
        c.ary_mut(buf).truncate(n * w);
        let d = st.get();
        let a = c.ary_mut(d);
        a[1] = l; a[2] = Value::fix(a[2].as_fix() | 1);
        Ok(())
    }
    pub fn finish(&self, c: &mut Ctx) -> RV {
        self.filter(c)?;
        let (w, st) = (self.w(), self.st);
        let n = c.ary_len(self.buf(c)) / w;
        let idx = sort_idx(c, n, &mut |c, x, y| {
            let buf = c.ary_get(st.get(), 0);
            let (a, b) = (c.ary_get(buf, x * w), c.ary_get(buf, y * w));
            Ok(self.cmp(c, a, b)?.cmp(&0))
        })?;
        let buf = self.buf(c);
        let mut out: Vec<Value> = idx.iter().map(|&i| c.ary_get(buf, i * w + w - 1)).collect();
        if self.rev { out.reverse(); }
        Ok(c.ary_from_vec(out))
    }
}
cfa!(a_min, |c, a, blk| minmax_impl(c, a.recv().v(c), &a.vals(c), blk, false));
cfa!(a_max, |c, a, blk| minmax_impl(c, a.recv().v(c), &a.vals(c), blk, true));
cfa!(a_sum, |c, a, blk| { a.check_argc(c, 0, 1)?;
    // q0 the accumulator, q1 the element (the block, #+ and the Float sum's allocation collect)
    c.park(2, |c, q| {
    q.set(0, if a.is_empty() { Value::fix(0) } else { a.arg(0).v(c) });
    let mut fsum: Option<(f64, f64)> = None; // Kahan-Babuska for floats
    let mut i = 0;
    // a run of fixnums with no block runs no Ruby code: one borrow of the elements for the whole run
    if blk.is_null() && q.get(0).is_fixnum() {
        let mut sum = q.get(0).as_fix();
        for &x in c.ary(a.recv().v(c)) {
            if !x.is_fixnum() { break; }
            match sum.checked_add(x.as_fix()) { Some(r) if Value::fixable(r) => { sum = r; i += 1; } _ => break }
        }
        q.set(0, Value::fix(sum));
    }
    'elems: while let Some(&x0) = c.ary(a.recv().v(c)).get(i) {
        q.set(1, x0);
        if !blk.is_null() { let y = yield1(c, blk, x0)?; q.set(1, y); }
        // the same x again after switching to the float sum: its block must not run twice
        loop {
        if let Some((s2, comp)) = fsum.as_mut() {
            if let Some(f) = c.num_to_f64(q.get(1)) {
                // CRuby's float_sum: NaN / Inf short-circuit the compensation
                if s2.is_nan() {}
                else if f.is_nan() { *s2 = f; }
                else if f.is_infinite() { *s2 = if s2.is_infinite() && s2.is_sign_negative() != f.is_sign_negative() { f64::NAN } else { f }; }
                else if s2.is_infinite() {}
                else { let t = *s2 + f; if s2.abs() >= f.abs() { *comp += (*s2 - t) + f; } else { *comp += (f - t) + *s2; } *s2 = t; }
                i += 1; continue 'elems;
            }
            let v = *s2 + *comp;
            q.set(0, c.float_new(v)); fsum = None;
        }
        let (acc, x) = (q.get(0), q.get(1));
        if acc.is_fixnum() && x.is_fixnum() { if let Some(r) = acc.as_fix().checked_add(x.as_fix()) { if Value::fixable(r) { q.set(0, Value::fix(r)); i += 1; continue 'elems; } } }
        if is_float(x) && crate::numeric::is_numeric(acc) && fsum.is_none() { fsum = Some((c.num_to_f64(acc).unwrap(), 0.0)); continue; }
        let r = funcall(c, acc, s::plus, &[x], std::ptr::null())?;
        q.set(0, r);
        i += 1;
        continue 'elems;
        }
    }
    if let Some((s2, comp)) = fsum { return Ok(c.float_new(if s2.is_finite() { s2 + comp } else { s2 })); }
    Ok(q.get(0))
    })
});
cfa!(a_count, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    warn_unused_block(c, &a.vals(c), blk)?;
    if a.is_empty() && blk.is_null() { return Ok(Value::fix(c.ary_len(a.recv().v(c)) as i64)); }
    let mut n = 0; let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) { let hit = if !a.is_empty() { rb_eq(c, x, a.arg(0).v(c))? } else { yield1(c, blk, x)?.truthy() }; if hit { n += 1; } i += 1; }
    Ok(Value::fix(n))
});
cfa!(a_take, |c, a, blk| { let n = num_to_long(c, a.arg(0).v(c))?; if n < 0 { return arg_err(c, "attempt to take negative size"); } Ok(c.ary_from_vec(c.ary(a.recv().v(c)).iter().take(n as usize).copied().collect())) });
cfa!(a_drop, |c, a, blk| { let n = num_to_long(c, a.arg(0).v(c))?; if n < 0 { return arg_err(c, "attempt to drop negative size"); } Ok(c.ary_from_vec(c.ary(a.recv().v(c)).iter().skip(n as usize).copied().collect())) });
cfa!(a_take_while, |c, a, blk| enum_unsized(c, a.recv().v(c), "take_while", &a.vals(c), blk, |c| crate::gc::result_slot(c, |c, po| crate::gc::result_slot(c, |c, px| {
    // po the result, px the element the block has just seen (slots under feature precise only)
    let n = c.ary_len(a.recv().v(c));
    // capped: a take_while that stops early on a long Array must not hold its whole length
    po.set(c.ary_new_capa(n.min(64)));
    let mut bl = BlockLoop::new(c, blk, 1);
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) { px.set(x); if !bl.step(c, &[x])?.truthy() { break; } c.ary_push(po.get(), px.get()); i += 1; }
    Ok(po.get())
}))));
cfa!(a_drop_while, |c, a, blk| enum_unsized(c, a.recv().v(c), "drop_while", &a.vals(c), blk, |c| { let mut i = 0; while let Some(&x) = c.ary(a.recv().v(c)).get(i) { if !yield1(c, blk, x)?.truthy() { break; } i += 1; } Ok(c.ary_from_vec(c.ary(a.recv().v(c))[i.min(c.ary_len(a.recv().v(c)))..].to_vec())) }));
// Precise: p = self and the arguments, each replaced by its converted Array (a fresh #to_ary or
// take_items result is referenced by nothing else); q0 = the result.
/// A lambda block of only 2+ required parameters takes a yielded row spread (vm_callee_setup_block_arg on rb_yield(ary)).
#[cold]
#[inline(never)]
fn zip_lambda_spread(c: &Ctx, blk: Blk) -> bool {
    crate::vm::is_lambda_block(c, blk) && c.block_params(blk).is_some_and(|p| p.lead.len() > 1 && p.opt.is_empty() && p.rest.is_none() && p.post.is_empty() && p.kw.is_empty() && p.kwrest.is_none())
}
cfa!(a_zip, |c, a, blk| {
    if c.ary_len(a.recv().v(c)) == 0 { return Ok(if blk.is_null() { c.ary_new() } else { NIL }); }
    c.precise_cfunc(a.recv().v(c), &a.vals(c), |c, p| c.park(1, |c, q| {
        let m = a.len();
        for j in 1..=m {
            let n = c.ary_len(p.get(0));
            // p[j] is read again after each call (#to_ary / #each may collect)
            let arr = crate::gc::eval(c, |c| {
                if is_array(p.get(j)) { Ok(p.get(j)) }
                else if let Some(arr) = check_array(c, p.get(j))? { Ok(arr) }
                else if let Some(arr) = crate::builtins::enum_native::take_items(c, p.get(j), n)? { Ok(arr) }
                else { let k = real_class_of(c, p.get(j)); let k = class_path(c, k); type_err(c, format!("wrong argument type {} (must respond to :each)", k)) }
            })?;
            p.set(j, arr);
        }
        let out = c.ary_new();
        q.set(0, out);
        let spread = !blk.is_null() && zip_lambda_spread(c, blk);
        for i in 0..c.ary_len(p.get(0)) {
            let row = c.ary_new_from(&[c.ary_get(p.get(0), i)]);
            for j in 1..=m { let o = p.get(j); c.ary_push(row, c.ary_get(o, i)); }
            if blk.is_null() { c.ary_push(q.get(0), row); } else if spread { let v = c.ary(row).to_vec(); crate::gc::eval(c, |c| yield_block(c, blk, &v))?; } else { crate::gc::eval(c, |c| yield1(c, blk, row))?; }
        }
        Ok(if blk.is_null() { q.get(0) } else { NIL })
    }))
});
// Precise: p = self and the arguments; q0 = the lists (copies when a block runs, as rb_ary_product's
// shared copies), q1 = the result.  Rows are made one at a time by an index odometer, last list fastest.
cfa!(a_product, |c, a, blk| c.precise_cfunc(a.recv().v(c), &a.vals(c), |c, p| c.park(2, |c, q| {
    let n = 1 + a.len();
    for i in 1..n { let l = crate::gc::eval(c, |c| expect_array(c, p.get(i)))?; p.set(i, l); }
    let mut total: i64 = 1;
    for i in 0..n { total = match total.checked_mul(c.ary_len(p.get(i)) as i64) { Some(t) => t, None => return err(c, c.vm().c_range_error.get(), "too big to product length") }; }
    if blk.is_null() { alloc_check(c, total)?; }
    let lists = c.ary_new_capa(n);
    q.set(0, lists);
    for i in 0..n {
        let l = if blk.is_null() { p.get(i) } else { let v = c.ary(p.get(i)).to_vec(); c.ary_from_vec(v) };
        c.ary_push(q.get(0), l);
    }
    if blk.is_null() { let out = c.ary_new(); q.set(1, out); }
    let mut idx = vec![0usize; n];
    for _ in 0..total {
        let row: Vec<Value> = (0..n).map(|i| c.ary_get(c.ary_get(q.get(0), i), idx[i])).collect();
        let r = c.ary_from_vec(row);
        if blk.is_null() { c.ary_push(q.get(1), r); } else { crate::gc::eval(c, |c| yield1(c, blk, r))?; }
        for i in (0..n).rev() {
            idx[i] += 1;
            if idx[i] < c.ary_len(c.ary_get(q.get(0), i)) { break; }
            idx[i] = 0;
        }
    }
    Ok(if blk.is_null() { q.get(1) } else { p.get(0) })
})));
#[derive(Clone, Copy, PartialEq)]
enum Gen { Comb, Perm, RComb, RPerm }
/// Next index list in order (idx starts as the first one); false at the end.
fn gen_next(g: Gen, n: usize, idx: &mut [usize], used: &mut [bool]) -> bool {
    let k = idx.len();
    match g {
        Gen::Comb => {
            let Some(i) = (0..k).rev().find(|&i| idx[i] < n - k + i) else { return false };
            idx[i] += 1;
            for j in i + 1..k { idx[j] = idx[j - 1] + 1; }
        }
        Gen::RComb => {
            let Some(i) = (0..k).rev().find(|&i| idx[i] + 1 < n) else { return false };
            let v = idx[i] + 1;
            for x in &mut idx[i..] { *x = v; }
        }
        Gen::RPerm => {
            let Some(i) = (0..k).rev().find(|&i| idx[i] + 1 < n) else { return false };
            idx[i] += 1;
            for x in &mut idx[i + 1..] { *x = 0; }
        }
        Gen::Perm => {
            for i in (0..k).rev() {
                used[idx[i]] = false;
                if let Some(v) = (idx[i] + 1..n).find(|&v| !used[v]) {
                    idx[i] = v; used[v] = true;
                    for j in i + 1..k { let w = (0..n).find(|&w| !used[w]).unwrap(); idx[j] = w; used[w] = true; }
                    return true;
                }
            }
            return false;
        }
    }
    true
}
fn int_op(c: &mut Ctx, x: Value, op: &[u8], y: Value) -> RV { funcall(c, x, intern(op), &[y], std::ptr::null()) }
/// C(top, r) as an Integer, `top` an Integer Value (the loop runs r times).
fn binom(c: &mut Ctx, top: Value, r: i64) -> RV {
    // 0 top, 1 the accumulator, 2 the factor: every operation may build a bignum
    c.park(3, |c, p| {
        p.set(0, top); p.set(1, Value::fix(1));
        for i in 1..=r {
            let off = c.int_from_i64(r - i); let t = int_op(c, p.get(0), b"-", off)?;
            p.set(2, t);
            let m = int_op(c, p.get(1), b"*", p.get(2))?;
            p.set(1, m);
            let q = int_op(c, p.get(1), b"/", Value::fix(i))?;
            p.set(1, q);
        }
        Ok(p.get(1))
    })
}
/// Enumerator#size of combination / permutation / repeated_* (k < 0: 0).
fn gen_size(c: &mut Ctx, g: Gen, n: i64, k: i64) -> RV {
    if k < 0 { return Ok(Value::fix(0)); }
    match g {
        Gen::Comb => if k > n { Ok(Value::fix(0)) } else { binom(c, Value::fix(n), k.min(n - k)) },
        Gen::Perm => {
            if k > n { return Ok(Value::fix(0)); }
            c.park(1, |c, p| {
                p.set(0, Value::fix(1));
                for i in 0..k { let m = int_op(c, p.get(0), b"*", Value::fix(n - i))?; p.set(0, m); }
                Ok(p.get(0))
            })
        }
        Gen::RPerm => { let kv = c.int_from_i64(k); int_op(c, Value::fix(n), b"**", kv) }
        Gen::RComb => if k == 0 { Ok(Value::fix(1)) } else if n == 0 { Ok(Value::fix(0)) } else { let kv = c.int_from_i64(k); let top = int_op(c, kv, b"+", Value::fix(n - 1))?; binom(c, top, n - 1) },
    }
}
/// Enumerator#size markers of the generators: the size is computed at each #size (rb_ary_*_size).
fn gen_marker(g: Gen) -> Sym { match g { Gen::Comb => s::ary_comb_size, Gen::Perm => s::ary_perm_size, Gen::RComb => s::ary_rcomb_size, Gen::RPerm => s::ary_rperm_size } }
/// The size of a generator's enumerator now: the receiver's current length and the argument converted here.
pub fn ary_gen_size(c: &mut Ctx, marker: Sym, ary: Value, args: Value) -> Option<RV> {
    let g = if marker == s::ary_comb_size { Gen::Comb } else if marker == s::ary_perm_size { Gen::Perm } else if marker == s::ary_rcomb_size { Gen::RComb } else if marker == s::ary_rperm_size { Gen::RPerm } else { return None };
    let n = c.ary_len(ary) as i64;
    let arg = if c.ary_len(args) > 0 { c.ary_get(args, 0) } else { NIL };
    let k = if g == Gen::Perm && arg == NIL { n } else { match num_to_long(c, arg) { Ok(k) => k, Err(e) => return Some(Err(e)) } };
    Some(gen_size(c, g, n, k))
}
#[inline(always)]
fn emit_gen(c: &mut Ctx, slf: Value, g: Gen, a: &[Value], blk: Blk, mid: &str) -> RV {
    // parked: 0 self, 1 the snapshot of its elements (the count's #to_int and the block may collect), 2.. the arguments
    c.park(2 + a.len(), |c, q| {
    q.set(0, slf);
    for (i, &x) in a.iter().enumerate() { q.set(2 + i, x); }
    // combination / repeated_combination convert the count first; permutation checks arity only with a block
    let k = match g {
        Gen::Comb | Gen::RComb => num_to_long(c, a[0])?,
        _ if blk.is_null() => 0,
        Gen::Perm => { check_argc(c, a, 0, 1)?; if a.is_empty() || a[0] == NIL { c.ary_len(q.get(0)) as i64 } else { num_to_long(c, a[0])? } }
        Gen::RPerm => num_to_long(c, a[0])?,
    };
    if blk.is_null() {
        let av: Vec<Value> = (0..a.len()).map(|i| q.get(2 + i)).collect();
        return crate::builtins::enumerator::enum_for(c, q.get(0), intern(mid.as_bytes()), &av, Value::sym(gen_marker(g)));
    }
    let n = c.ary_len(q.get(0));
    let none = k < 0 || (matches!(g, Gen::Comb | Gen::Perm) && k as usize > n) || (matches!(g, Gen::RComb | Gen::RPerm) && n == 0 && k > 0);
    if none { return Ok(q.get(0)); }
    alloc_check(c, k)?;
    let k = k as usize;
    q.set(1, c.ary_from_vec(c.ary(q.get(0)).to_vec()));
    let mut idx: Vec<usize> = match g { Gen::Comb | Gen::Perm => (0..k).collect(), _ => vec![0; k] };
    let mut used = vec![false; if g == Gen::Perm { n } else { 0 }];
    for x in used.iter_mut().take(k) { *x = true; }
    loop {
        let row = c.ary_from_vec(idx.iter().map(|&i| c.ary_get(q.get(1), i)).collect());
        yield1(c, blk, row)?;
        if !gen_next(g, n, &mut idx, &mut used) { break; }
    }
    Ok(q.get(0))
    })
}
cfa!(a_combination, |c, a, blk| emit_gen(c, a.recv().v(c), Gen::Comb, &a.vals(c), blk, "combination"));
cfa!(a_permutation, |c, a, blk| emit_gen(c, a.recv().v(c), Gen::Perm, &a.vals(c), blk, "permutation"));
cfa!(a_repeated_combination, |c, a, blk| emit_gen(c, a.recv().v(c), Gen::RComb, &a.vals(c), blk, "repeated_combination"));
cfa!(a_repeated_permutation, |c, a, blk| emit_gen(c, a.recv().v(c), Gen::RPerm, &a.vals(c), blk, "repeated_permutation"));
// Precise: p0 self; q0 the rows (#to_ary results may be new Arrays: a Vec of them was no root), q1 the result
cfa!(a_transpose, |c, a, blk| c.precise_cfunc(a.recv().v(c), &[], |c, p| c.park(2, |c, q| {
    let n = c.ary_len(p.get(0));
    if n == 0 { return Ok(c.ary_new()); }
    let rows = c.ary_new_capa(n);
    q.set(0, rows);
    for i in 0..n { let x = c.ary_get(p.get(0), i); let r = crate::gc::eval(c, |c| expect_array(c, x))?; c.ary_push(q.get(0), r); }
    let row = |c: &Ctx, i: usize| c.ary_get(q.get(0), i);
    let w = c.ary_len(row(c, 0));
    for i in 0..n { let l = c.ary_len(row(c, i)); if l != w { return err(c, c.vm().c_index_error.get(), format!("element size differs ({} should be {})", l, w)); } }
    let out = c.ary_new();
    q.set(1, out);
    for j in 0..w { let col: Vec<Value> = (0..n).map(|i| c.ary_get(row(c, i), j)).collect(); let col = c.ary_from_vec(col); c.ary_push(q.get(1), col); }
    Ok(q.get(1))
})));
cfa!(a_assoc, |c, a, blk| { let mut i = 0; while let Some(&x) = c.ary(a.recv().v(c)).get(i) { if let Some(x) = check_array(c, x)? { let r = c.park(1, |c, p| { p.set(0, x); Ok(if c.ary_len(x) > 0 && rb_eq(c, c.ary_get(x, 0), a.arg(0).v(c))? { p.get(0) } else { NIL }) })?; if r != NIL { return Ok(r); } } i += 1; } Ok(NIL) }); // the hit parked: rb_eq may collect (stale-Value writer: the returned `x`)
cfa!(a_rassoc, |c, a, blk| { let mut i = 0; while let Some(&x) = c.ary(a.recv().v(c)).get(i) { if let Some(x) = check_array(c, x)? { let r = c.park(1, |c, p| { p.set(0, x); Ok(if c.ary_len(x) > 1 && rb_eq(c, c.ary_get(x, 1), a.arg(0).v(c))? { p.get(0) } else { NIL }) })?; if r != NIL { return Ok(r); } } i += 1; } Ok(NIL) }); // the hit parked: rb_eq may collect (stale-Value writer: the returned `x`)
/// rb_range_values on a duck-typed object (#begin / #end / #exclude_end?): a Range with those parts.
#[cold] #[inline(never)]
fn duck_range(c: &mut Ctx, x: Value) -> Result<Option<Value>, Esc> {
    c.park(3, |c, q| {
        q.set(0, x);
        let nil = std::ptr::null();
        for m in [&b"begin"[..], b"end", b"exclude_end?"] { if !respond_to(c, q.get(0), intern(m), true) { return Ok(None); } }
        let b = funcall(c, q.get(0), intern(b"begin"), &[], nil)?; q.set(1, b);
        let e = funcall(c, q.get(0), intern(b"end"), &[], nil)?; q.set(2, e);
        let ex = funcall(c, q.get(0), intern(b"exclude_end?"), &[], nil)?;
        Ok(Some(c.range_new(q.get(1), q.get(2), ex.truthy())))
    })
}
cfa!(a_values_at, |c, a, blk| c.park(2, |c, q| {
    q.set(0, c.ary_new());
    for k in 0..a.len() {
        q.set(1, a.arg(k).v(c));   // the argument, or the Range made of a duck-typed one
        if q.get(1).is_heap() && !is_range(q.get(1)) && !crate::builtins::enumerator::is_arith_seq(c, q.get(1)) { if let Some(r) = duck_range(c, q.get(1))? { q.set(1, r); } }
        if is_range(q.get(1)) {
            // append_values_at_single: copy what exists, then rb_ary_store(result, prevlen + len - 1, nil)
            let n = c.ary_len(a.recv().v(c)) as i64;
            let Some((beg, len)) = crate::range::range_beg_len(c, q.get(1), n, 1)? else { continue };
            if len > 0 {
                let n = n.min(c.ary_len(a.recv().v(c)) as i64);
                let prev = c.ary_len(q.get(0)) as i64;
                for i in beg..(beg + len).min(n) { c.ary_push(q.get(0), c.ary_get(a.recv().v(c), i as usize)); }
                if beg + len > n {
                    let last = prev.wrapping_add(len - 1);
                    // rb_ary_store sees the wrapped negative index
                    if last < 0 { return err(c, c.vm().c_index_error.get(), format!("index {} too small for array; minimum: -{}", last, c.ary_len(q.get(0)))); }
                    if last >= ARY_MAX { return err(c, c.vm().c_index_error.get(), format!("index {} too big", last)); }
                    while (c.ary_len(q.get(0)) as i64) <= last { c.ary_push(q.get(0), NIL); }
                }
            }
        } else {
            let i = num_to_long(c, a.arg(k).v(c))?;
            let x = norm_index(i, c.ary_len(a.recv().v(c))).map(|i| c.ary_get(a.recv().v(c), i)).unwrap_or(NIL);
            c.ary_push(q.get(0), x);
        }
    }
    Ok(q.get(0))
}));
cfa!(a_dig, |c, a, blk| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    let i = num_to_long(c, a.arg(0).v(c))?;   // rb_ary_at: no Range / ArithmeticSequence
    let v = ary_entry(c, a.recv().v(c), i);
    if a.len() == 1 || v == NIL { return Ok(v); }
    if !respond_to(c, v, intern(b"dig"), true) { return type_err(c, format!("{} does not have #dig method", { let k = real_class_of(c, v); class_path(c, k) })); }
    funcall(c, v, intern(b"dig"), &a.from(1).vals(c), std::ptr::null())
});
cfa!(a_first_n_compat, |c, a, blk| Ok(NIL));
// CRuby's ary_sample: same random draws, so a seeded generator picks the same elements
cfa!(a_sample, |c, a, blk| {
    let av = a.vals(c);
    let kw = kw_arg(c, &av);
    let npos = av.len() - kw.is_some() as usize;
    check_argc(c, &av[..npos], 0, 1)?;
    let gen = random_kw_n(c, &av, 1)?;
    // parked: 0 self, 1 the generator (its #rand and the count's #to_int may collect)
    c.park(2, |c, q| {
    q.set(0, a.recv().v(c)); q.set(1, gen);
    let upto = |c: &mut Ctx, m: usize| -> Result<usize, Esc> { Ok(crate::builtins::random::ulong_limited(c, q.get(1), m as u64 - 1)? as usize) };
    let mut len = c.ary_len(q.get(0));
    if npos == 0 {
        let i = if len < 2 { 0 } else { upto(c, len)? };
        return Ok(c.ary(q.get(0)).get(i).copied().unwrap_or(NIL));
    }
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative sample number"); }
    len = c.ary_len(q.get(0));   // the count's #to_int may have resized self
    let mut n = (n as usize).min(len);
    if n <= 10 {
        let mut rnds = [0usize; 10];
        for i in 0..n { rnds[i] = upto(c, len - i)?; }
        let k = len;
        len = c.ary_len(q.get(0));
        if len < k && (0..n).any(|i| rnds[i] >= len.saturating_sub(i)) { return Ok(c.ary_new()); }
        n = n.min(len);
        let at = |c: &Ctx, i: usize| c.ary_get(q.get(0), i);
        let idx: Vec<usize> = match n {
            0 => vec![],
            1 => vec![rnds[0]],
            2 => { let (i, mut j) = (rnds[0], rnds[1]); if j >= i { j += 1; } vec![i, j] }
            3 => {
                let (i, mut j, mut k) = (rnds[0], rnds[1], rnds[2]);
                let (mut l, mut g) = (j, i);
                if j >= i { l = i; j += 1; g = j; }
                if k >= l { k += 1; if k >= g { k += 1; } }
                vec![i, j, k]
            }
            _ => {
                let mut sorted: Vec<usize> = Vec::with_capacity(n);
                let mut idx = Vec::with_capacity(n);
                for &r in &rnds[..n] {
                    let mut k = r;
                    let mut j = 0;
                    while j < sorted.len() { if k < sorted[j] { break; } k += 1; j += 1; }
                    sorted.insert(j, k);
                    idx.push(k);
                }
                idx
            }
        };
        let v: Vec<Value> = idx.into_iter().map(|i| at(c, i)).collect();
        return Ok(c.ary_from_vec(v));
    }
    let memo_threshold = if len < 2560 { len / 128 } else if len < 5120 { len / 64 } else if len < 10240 { len / 32 } else { len / 16 };
    if n <= memo_threshold / 2 {
        // a partial Fisher-Yates over a sparse map of the swapped slots: no copy of self
        let mut picks = Vec::with_capacity(n);
        let mut max_idx = 0;
        for i in 0..n { let r = upto(c, len - i)? + i; max_idx = max_idx.max(r); picks.push(r); }
        len = c.ary_len(q.get(0));
        if len <= max_idx { n = 0; } else { n = n.min(len); }
        // open addressing (<= n keys, load <= 1/2): a HashMap instance here moved rustc's codegen split and slowed map/select
        let cap = (2 * n + 2).next_power_of_two();
        let (mut keys, mut vals) = (vec![usize::MAX; cap], vec![0usize; cap]);
        let slot = |keys: &[usize], k: usize| { let mut p = (k.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 40) & (cap - 1); while keys[p] != usize::MAX && keys[p] != k { p = (p + 1) & (cap - 1); } p };
        let mut out = Vec::with_capacity(n);
        for (i, &j) in picks[..n].iter().enumerate() {
            let (pi, pj) = (slot(&keys, i), slot(&keys, j));
            let i2 = if keys[pi] == i { vals[pi] } else { i };
            let j2 = if keys[pj] == j { vals[pj] } else { j };
            keys[pj] = j; vals[pj] = i2;
            out.push(c.ary_get(q.get(0), j2));
        }
        return Ok(c.ary_from_vec(out));
    }
    // a parked copy, as rb_ary_sample's rb_ary_dup (the Random's #rand may run Ruby code: a Vec copy is no root)
    let v = c.ary(q.get(0)).to_vec();
    c.park(1, |c, q| {
        let r = c.ary_from_vec(v);
        q.set(0, r);
        for i in 0..n { let j = upto(c, len - i)? + i; c.ary_mut(q.get(0)).swap(i, j); }
        c.ary_mut(q.get(0)).truncate(n);
        Ok(q.get(0))
    })
    })
});
/// The `random:` keyword (the Random class when absent); no positional arguments.
fn random_kw(c: &mut Ctx, a: &[Value]) -> RV { random_kw_n(c, a, 0) }
fn random_kw_n(c: &mut Ctx, a: &[Value], maxpos: usize) -> RV {
    let kw = kw_arg(c, a);
    let npos = a.len() - kw.is_some() as usize;
    if npos > maxpos { return argc_err(c, npos, 0, maxpos as i32); }
    let Some(h) = kw else { return Ok(c.vm().c_random.get()) };
    let key = Value::sym(intern(b"random"));
    random_kw_hash(c, h, key)
}
/// The Hash (slot 0) and the generator (slot 1) parked: #inspect of an unknown key runs Ruby code.
#[inline(never)]
fn random_kw_hash(c: &mut Ctx, h: Value, key: Value) -> RV {
    c.park(2, |c, p| {
        p.set(0, h);
        p.set(1, c.vm().c_random.get());
        let mut unknown = vec![];
        let mut i = 0;
        while let Some((k, v)) = c.hash_entry_at(p.get(0), i) {
            i += 1;
            if k == UNDEF { continue; }
            if k == key { p.set(1, v); } else { unknown.push(inspect_str(c, k)?); }
        }
        if !unknown.is_empty() { return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", "))); }
        Ok(p.get(1))
    })
}
cfa!(a_shuffle, |c, a, blk| {
    let gen = random_kw(c, &a.vals(c))?;
    // parked: 0 the generator, 1 the result (a #rand of gen may run Ruby: the elements are kept in a Ruby Array)
    c.park(2, |c, q| {
        q.set(0, gen);
        let v = c.ary(a.recv().v(c)).to_vec();
        q.set(1, c.ary_from_vec(v));
        // CRuby's order: i from len down to 1, j = rand(i), swap(i - 1, j)
        let mut i = c.ary_len(q.get(1));
        while i > 0 {
            let j = crate::builtins::random::ulong_limited(c, q.get(0), i as u64 - 1)? as usize;
            i -= 1;
            c.ary_mut(q.get(1)).swap(i, j);
        }
        Ok(q.get(1))
    })
});
// in place as CRuby's: a #rand that changes the Array's length is an error
cfa!(a_shuffle_b, |c, a, blk| {
    let gen = random_kw(c, &a.vals(c))?;
    // the generator parked across its #rand
    c.park(1, |c, q| {
        q.set(0, gen);
        c.ary_modify(a.recv().v(c))?;
        let len = c.ary_len(a.recv().v(c));
        let mut i = len;
        while i > 1 {
            let j = crate::builtins::random::ulong_limited(c, q.get(0), i as u64 - 1)? as usize;
            if c.ary_len(a.recv().v(c)) != len { return err(c, c.vm().c_runtime_error.get(), "modified during shuffle"); }
            i -= 1;
            c.ary_mut(a.recv().v(c)).swap(i, j);
        }
        Ok(a.recv().v(c))
    })
});
/// rb_ary_cycle_size.
pub fn ary_cycle_size(c: &mut Ctx, ary: Value, args: Value) -> RV {
    let l = c.ary_len(ary);
    if l == 0 { return Ok(Value::fix(0)); }
    let n = if c.ary_len(args) > 0 { c.ary_get(args, 0) } else { NIL };
    if n == NIL { return Ok(c.float_new(f64::INFINITY)); }
    let m = num_to_long(c, n)?;
    Ok(if m <= 0 { Value::fix(0) } else { c.int_from_i128(l as i128 * m as i128) })
}
cfa!(a_cycle, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    // the size is computed when asked (rb_ary_cycle_size): a count that is no long fails only then
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"cycle"), &a.vals(c), Value::sym(s::ary_cycle_size)); }
    enum_or(c, a.recv().v(c), "cycle", &a.vals(c), blk, |c| {
    let inf = a.is_empty() || a.arg(0).v(c) == NIL;
    let n = if inf { 0 } else { num_to_long(c, a.arg(0).v(c))? };
    let mut k = 0;
    while inf || k < n { if c.ary_len(a.recv().v(c)) == 0 { break; } let mut i = 0; while i < c.ary_len(a.recv().v(c)) { yield1(c, blk, c.ary_get(a.recv().v(c), i))?; i += 1; } k += 1; }
    Ok(NIL)
}) });
cfa!(a_bsearch, |c, a, blk| enum_unsized(c, a.recv().v(c), "bsearch", &a.vals(c), blk, |c| c.park(2, |c, p| {
    // park: 0 the found element, 1 the element under test; the block may GC
    let (mut lo, mut hi) = (0usize, c.ary_len(a.recv().v(c)));
    p.set(0, NIL);
    while lo < hi {
        let mid = (lo + hi) / 2;
        p.set(1, c.ary_get(a.recv().v(c), mid));
        let r = yield1(c, blk, p.get(1))?;
        if r == TRUE { p.set(0, p.get(1)); hi = mid; }
        else if r == FALSE || r == NIL { lo = mid + 1; }
        else if r.is_fixnum() || is_float(r) {
            let v = c.num_to_f64(r).unwrap();
            if v == 0.0 { return Ok(p.get(1)); }
            if v < 0.0 { hi = mid; } else { lo = mid + 1; }
        } else { return type_err(c, format!("wrong argument type {} (must be numeric, true, false or nil)", class_name_for_err(c, r))); }
    }
    Ok(p.get(0))
})));
cfa!(a_pack, |c, a, blk| crate::builtins::pack::pack(c, a.recv().v(c), &a.vals(c)));
cfa!(a_frozen_dup, |c, a, blk| Ok(a.recv().v(c)));
// the result parked across the block
cfa!(a_flat_map, |c, a, blk| enum_or(c, a.recv().v(c), "flat_map", &a.vals(c), blk, |c| c.park(2, |c, q| {
    q.set(0, c.ary_new()); let mut i = 0;
    // slot 1: the block's result across check_array (to_ary runs Ruby code); only a precise build reads it back
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) { let y = yield1(c, blk, x)?; q.set(1, y); if is_array(q.get(1)) { c.ary_concat(q.get(0), q.get(1)); } else if let Some(arr) = check_array(c, q.get(1))? { c.ary_concat(q.get(0), arr); } else { c.ary_push(q.get(0), q.get(1)); } i += 1; }
    Ok(q.get(0))
})));
cfa!(a_any, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    warn_unused_block(c, &a.vals(c), blk)?;
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let t = if !a.is_empty() { crate::rt::srb_eqq(c, a.arg(0).v(c), x, &mut CallCache::default())? } else if blk.is_null() { x.truthy() } else { yield1(c, blk, x)?.truthy() };
        if t { return Ok(TRUE); }
        i += 1;
    }
    Ok(FALSE)
});
cfa!(a_all, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    warn_unused_block(c, &a.vals(c), blk)?;
    let mut i = 0;
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let t = if !a.is_empty() { crate::rt::srb_eqq(c, a.arg(0).v(c), x, &mut CallCache::default())? } else if blk.is_null() { x.truthy() } else { yield1(c, blk, x)?.truthy() };
        if !t { return Ok(FALSE); }
        i += 1;
    }
    Ok(TRUE)
});
cfa!(a_none, |c, a, blk| { let r = a_any::call(c, a.recv().v(c), &a.vals(c), blk)?; Ok(Value::bool(r == FALSE)) });
// rb_ary_one_p: false as soon as a second element matches
cfa!(a_one, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    warn_unused_block(c, &a.vals(c), blk)?;
    let (mut n, mut i) = (0, 0);
    while let Some(&x) = c.ary(a.recv().v(c)).get(i) {
        let t = if !a.is_empty() { crate::rt::srb_eqq(c, a.arg(0).v(c), x, &mut CallCache::default())? } else if blk.is_null() { x.truthy() } else { yield1(c, blk, x)?.truthy() };
        if t { n += 1; if n > 1 { return Ok(FALSE); } }
        i += 1;
    }
    Ok(Value::bool(n == 1))
});
cfa!(a_find, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"find"), &a.vals(c), NIL); }
    // the element in a slot while the block runs (it is the result)
    let found = c.park(1, |c, p| {
        let mut i = 0;
        while let Some(&x) = c.ary(a.recv().v(c)).get(i) { p.set(0, x); if yield1(c, blk, x)?.truthy() { return Ok(Some(p.get(0))); } i += 1; }
        Ok(None)
    })?;
    if let Some(x) = found { return Ok(x); }
    match a.get(0) { Some(f) if f.v(c) != NIL => funcall(c, f.v(c), s::call, &[], std::ptr::null()), _ => Ok(NIL) }
});
/// limit_by_enum_size / enum_size_over_p's rb_check_funcall(ary, :size), made only when it is not the builtin.
fn ary_size_call(c: &mut Ctx, slf: Value) -> Result<Option<Value>, Esc> {
    if obj_klass(slf) == c.vm().c_array.get() && !crate::rt::redef(crate::rt::R_ARY_SIZE) { return Ok(None); }
    if !respond_to(c, slf, s::size, true) { return Ok(None); }
    Ok(Some(funcall(c, slf, s::size, &[], std::ptr::null())?))
}
// each_slice / each_cons: the size is checked before an Enumerator is made (enum_each_slice)
cfa!(a_each_slice, |c, a, blk| {
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n <= 0 { return arg_err(c, "invalid slice size"); }
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_slice"), &[a.arg(0).v(c)], NIL); }
    ary_size_call(c, a.recv().v(c))?;
    let mut bl = BlockLoop::new(c, blk, 1);
    let mut i = 0;
    while i < c.ary_len(a.recv().v(c)) { let e = i.saturating_add(n as usize).min(c.ary_len(a.recv().v(c))); let sl = c.ary_from_vec(c.ary(a.recv().v(c))[i..e].to_vec()); bl.step(c, &[sl])?; i = e; }
    Ok(a.recv().v(c))
});
cfa!(a_inject, |c, a, blk| {
    if blk.is_null() { a.check_argc(c, 1, 2)?; } else { a.check_argc(c, 0, 2)?; if a.len() == 2 && c.vm().verbose.get() == TRUE { gvar_warn(c, "given block not used", false)?; } }
    let slf = a.recv();
    // q0: the accumulator (the block and #+ collect)
    c.park(1, |c, q| {
        if !blk.is_null() { let mut bl = BlockLoop::new(c, blk, 2); if let Some(r) = a_inject_loop(c, slf, &a.vals(c), q.slot(0), &mut |c, x| bl.step(c, x)) { return r; } }
        let (mut i, op) = match (a.len(), blk.is_null()) {
            (0, _) => { if c.ary_len(slf.v(c)) == 0 { return Ok(NIL); } q.set(0, c.ary_get(slf.v(c), 0)); (1, None) }
            (1, false) => { q.set(0, a.arg(0).v(c)); (0, None) }
            (1, true) => { if c.ary_len(slf.v(c)) == 0 { return Ok(NIL); } let m = crate::builtins::object::to_sym_arg(c, a.arg(0).v(c))?; q.set(0, c.ary_get(slf.v(c), 0)); (1, Some(m)) }
            _ => { let m = crate::builtins::object::to_sym_arg(c, a.arg(1).v(c))?; q.set(0, a.arg(0).v(c)); (0, Some(m)) }
        };
        while let Some(&x) = c.ary(slf.v(c)).get(i) {
            let acc = q.get(0);
            let r = match op {
                Some(m) => { if m == s::plus && acc.is_fixnum() && x.is_fixnum() && !crate::rt::redef(crate::rt::R_INT_PLUS) { if let Some(r) = acc.as_fix().checked_add(x.as_fix()) { if Value::fixable(r) { i += 1; q.set(0, Value::fix(r)); continue; } } } crate::vm::funcall_public(c, acc, m, &[x], std::ptr::null())? }
                None => yield_block(c, blk, &[acc, x])?,
            };
            q.set(0, r);
            i += 1;
        }
        Ok(q.get(0))
    })
});
cfa!(a_sort_by, |c, a, blk| enum_or(c, a.recv().v(c), "sort_by", &a.vals(c), blk, |c| sort_by_body(c, a.recv().v(c), blk)));
/// The elements of slf ordered by the block's keys (sort_by_cmp: OPTIMIZED_CMP on the keys).
pub fn sort_by_body(c: &mut Ctx, slf: Value, blk: Blk) -> RV {
    // park: 0 slf, 1 keys, 2 the elements as read while iterating
    c.precise_cfunc(slf, &[NIL, NIL, NIL], |c, p| {
        let keys = c.ary_new_capa(c.ary_len(p.get(0)));
        p.set(1, keys);
        let mut bl = BlockLoop::new(c, blk, 1);
        let mut i = 0;
        // CRuby buffers (key, value) pairs: the elements are those read while iterating, not the array after a block mutated it.
        // A copy taken before the first block call (an element replaced by a block is not seen: no per-element cost).
        let vals = c.ary_from_vec(c.ary(p.get(0)).to_vec());
        p.set(2, vals);
        while let Some(&x) = c.ary(p.get(0)).get(i) {
            let k = crate::gc::eval(c, |c| bl.step(c, &[x]))?; c.ary_push(p.get(1), k); i += 1;
        }
        // the block grew the array: the elements past the copy are read from the live one
        let mut j = c.ary_len(p.get(2));
        while j < c.ary_len(p.get(1)) { let x = c.ary_get(p.get(0), j); c.ary_push(p.get(2), x); j += 1; }
        sort_by_keys_owned(c, p.get(1), p.get(2))
    })
}
/// The elements of `vals` ordered by the parallel Array `keys` (a stable-enough sort of the indexes).
pub fn sort_by_keys(c: &mut Ctx, keys: Value, vals: Value) -> RV { sort_by_keys_with(c, keys, vals, true) }
/// `vals` is private to the caller (nothing else can change it while the keys are compared): no copy.
fn sort_by_keys_owned(c: &mut Ctx, keys: Value, vals: Value) -> RV { sort_by_keys_with(c, keys, vals, false) }
fn sort_by_keys_with(c: &mut Ctx, keys: Value, vals: Value, copy: bool) -> RV {
    // park: 0 keys, 1 vals, 2 the elements as they are now
    c.park(3, |c, p| {
        p.set(0, keys); p.set(1, vals);
        let n = c.ary_len(p.get(0)).min(c.ary_len(p.get(1)));
        let src = if copy { c.ary_from_vec(c.ary(p.get(1)).to_vec()) } else { p.get(1) };
        p.set(2, src);
        let idx: Vec<usize> = if !crate::rt::redef(crate::rt::R_INT_CMP) && c.ary(p.get(0)).iter().all(|k| k.is_fixnum()) { let ks = c.ary(p.get(0)); let mut idx: Vec<usize> = (0..n).collect(); idx.sort_by_key(|&i| ks[i].as_fix()); idx }
        else { sort_idx(c, n, &mut |c, x, y| rb_cmp(c, c.ary_get(p.get(0), x), c.ary_get(p.get(0), y)))? };
        let out: Vec<Value> = idx.iter().map(|&i| c.ary_get(p.get(2), i)).collect();
        Ok(c.ary_from_vec(out))
    })
}
cfa!(a_each_cons, |c, a, blk| {
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n <= 0 { return arg_err(c, "invalid size"); }
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"each_cons"), &[a.arg(0).v(c)], NIL); }
    let n = n as usize;
    if let Some(sz) = ary_size_call(c, a.recv().v(c))? { if sz.is_fixnum() && n as u64 > sz.as_fix() as u64 { return Ok(a.recv().v(c)); } }
    let mut i: usize = 0;
    while i.saturating_add(n) <= c.ary_len(a.recv().v(c)) { let sl = c.ary_from_vec(c.ary(a.recv().v(c))[i..i + n].to_vec()); yield1(c, blk, sl)?; i += 1; }
    Ok(a.recv().v(c))
});
cfa!(a_filter_map, |c, a, blk| enum_or(c, a.recv().v(c), "filter_map", &a.vals(c), blk, |c| { let out = c.ary_new(); crate::gc::result_slot(c, |c, os| { os.set(out); let mut i = 0; while let Some(&x) = c.ary(a.recv().v(c)).get(i) { let y = yield1(c, blk, x)?; if y.truthy() { c.ary_push(crate::gc::kept(os, out), y); } i += 1; } Ok(crate::gc::kept(os, out)) }) }));
// Without a block rb_ary_minmax is [min, max]; with one, CRuby's pairwise minmax (enum.c minmax_ii).
cfa!(a_minmax, |c, a, blk| {
    if blk.is_null() {
        // rb_assoc_new(rb_ary_min(..), rb_ary_max(..)): CRuby's build runs the max first
        // the max is parked across the min (it runs <=>)
        return crate::gc::result_slot(c, |c, os| {
            os.set(minmax_impl(c, a.recv().v(c), &[], blk, true)?);
            let mn = minmax_impl(c, a.recv().v(c), &[], blk, false)?;
            Ok(c.ary_new_from(&[mn, os.get()]))
        });
    }
    minmax_pairs(c, a.recv().v(c), blk)
});
/// Enumerable#minmax (enum.c minmax_i / minmax_ii) over the elements of slf: taken in pairs.
pub fn minmax_pairs(c: &mut Ctx, slf: Value, blk: Blk) -> RV {
    let cmp = |c: &mut Ctx, x: Value, y: Value| -> Result<i64, Esc> {
        if blk.is_null() { Ok(rb_cmp(c, x, y)? as i64) } else { yield_cmp(c, blk, x, y) }
    };
    // park: 0 slf, 1 min, 2 max, 3 the odd one out, 4 lo, 5 hi (the comparison runs Ruby code: nothing is kept in a local)
    c.park(6, |c, p| {
        p.set(0, slf);
        for i in 1..4 { p.set(i, UNDEF); }
        let mut i = 0;
        while let Some(x) = c.ary(p.get(0)).get(i).copied() {
            i += 1;
            if p.get(3) == UNDEF { p.set(3, x); continue; }
            p.set(4, x); p.set(5, p.get(3)); p.set(3, UNDEF);
            let n = cmp(c, p.get(5), p.get(4))?;
            if n == 0 { p.set(4, p.get(5)); } else if n < 0 { let t = p.get(4); p.set(4, p.get(5)); p.set(5, t); }
            if p.get(1) == UNDEF { p.set(1, p.get(4)); p.set(2, p.get(5)); } else {
                if cmp(c, p.get(4), p.get(1))? < 0 { p.set(1, p.get(4)); }
                if cmp(c, p.get(5), p.get(2))? > 0 { p.set(2, p.get(5)); }
            }
        }
        if p.get(3) != UNDEF {
            if p.get(1) == UNDEF { p.set(1, p.get(3)); p.set(2, p.get(3)); } else {
                if cmp(c, p.get(3), p.get(1))? < 0 { p.set(1, p.get(3)); }
                if cmp(c, p.get(3), p.get(2))? > 0 { p.set(2, p.get(3)); }
            }
        }
        if p.get(1) == UNDEF { return Ok(c.ary_new_from(&[NIL, NIL])); }
        Ok(c.ary_new_from(&[p.get(1), p.get(2)]))
    })
}
cfa!(a_fetch_values, |c, a, blk| c.park(1, |c, p| {
    p.set(0, c.ary_new_capa(a.len()));
    for i in 0..a.len() { let v = a_fetch::call(c, a.recv().v(c), &[a.arg(i).v(c)], blk)?; c.ary_push(p.get(0), v); }
    Ok(p.get(0))
}));
cfa!(a_rfind, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), intern(b"rfind"), &a.vals(c), NIL); }
    let found = c.park(1, |c, p| {
        let mut i = c.ary_len(a.recv().v(c));
        while i > 0 {
            i -= 1;
            if i >= c.ary_len(a.recv().v(c)) { i = c.ary_len(a.recv().v(c)); continue; }
            let x = c.ary_get(a.recv().v(c), i);
            p.set(0, x);
            if yield1(c, blk, x)?.truthy() { return Ok(Some(p.get(0))); }
        }
        Ok(None)
    })?;
    if let Some(x) = found { return Ok(x); }
    if let Some(ifnone) = a.get(0) { if ifnone.v(c) != NIL { return funcall(c, ifnone.v(c), s::call, &[], std::ptr::null()); } }
    Ok(NIL)
});
cfa!(a_bsearch_index, |c, a, blk| enum_unsized(c, a.recv().v(c), "bsearch_index", &a.vals(c), blk, |c| {
    let (mut lo, mut hi) = (0usize, c.ary_len(a.recv().v(c)));
    let mut found = NIL;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let x = c.ary_get(a.recv().v(c), mid);
        let r = yield1(c, blk, x)?;
        if r == TRUE { found = Value::fix(mid as i64); hi = mid; }
        else if r == FALSE || r == NIL { lo = mid + 1; }
        else if r.is_fixnum() || is_float(r) || is_bignum(r) {
            let v = c.num_to_f64(r).unwrap_or(0.0);
            if v == 0.0 { return Ok(Value::fix(mid as i64)); }
            if v < 0.0 { hi = mid; } else { lo = mid + 1; }
        } else { return type_err(c, format!("wrong argument type {} (must be numeric, true, false or nil)", class_name_for_err(c, r))); }
    }
    Ok(found)
}));
cfa!(a_freeze, |c, a, blk| { obj_set_flags(a.recv().v(c), FL_FROZEN); Ok(a.recv().v(c)) });
cfa!(a_s_try_convert, |c, a, blk| Ok(check_array(c, a.arg(0).v(c))?.unwrap_or(NIL)));

pub fn init(c: &mut Ctx, k: Value) {
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, k, n, f, a);
    define_private_cfunc(c, k, "initialize", a_initialize, -1);
    define_singleton_cfunc(c, k, "[]", a_s_aref, -1);
    define_singleton_cfunc(c, k, "try_convert", a_s_try_convert, 1);
    d(c, "[]", a_aref, -1); d(c, "slice", a_aref, -1); d(c, "[]=", a_aset, -1); d(c, "at", a_at, 1); d(c, "fetch", a_fetch, -1); d(c, "first", a_first, -1); d(c, "last", a_last, -1);
    d(c, "push", a_push, -1); crate::builtins::object::alias_builtin(c, k, "append", "push"); d(c, "<<", a_ltlt, 1); d(c, "pop", a_pop, -1); d(c, "shift", a_shift, -1); d(c, "unshift", a_unshift, -1);
    crate::builtins::object::alias_builtin(c, k, "prepend", "unshift"); d(c, "insert", a_insert, -1); d(c, "length", a_length, 0); d(c, "size", a_length, 0); d(c, "empty?", a_empty, 0);
    d(c, "each", a_each, 0); d(c, "each_index", a_each_index, 0); d(c, "reverse_each", a_reverse_each, 0);
    d(c, "map", a_map, 0); d(c, "collect", a_map, 0); d(c, "map!", a_map_b, 0); d(c, "collect!", a_map_b, 0); d(c, "select", a_select, 0); d(c, "filter", a_select, 0);
    d(c, "reject", a_reject, 0); d(c, "select!", a_select_b, 0); d(c, "filter!", a_select_b, 0); d(c, "keep_if", a_keep_if, 0); d(c, "reject!", a_reject_b, 0);
    d(c, "delete_if", a_delete_if, 0); d(c, "index", a_index, -1); d(c, "find_index", a_find_index, -1); d(c, "rindex", a_rindex, -1); d(c, "include?", a_include, 1);
    d(c, "delete", a_delete, 1); d(c, "delete_at", a_delete_at, 1); d(c, "compact", a_compact, 0); d(c, "compact!", a_compact_b, 0);
    d(c, "flatten", a_flatten, -1); d(c, "flatten!", a_flatten_b, -1); d(c, "uniq", a_uniq, 0); d(c, "uniq!", a_uniq_b, 0); d(c, "sort", a_sort, 0); d(c, "sort!", a_sort_b, 0);
    d(c, "sort_by!", a_sort_by_b, 0); d(c, "reverse", a_reverse, 0); d(c, "reverse!", a_reverse_b, 0); d(c, "rotate", a_rotate, -1); d(c, "rotate!", a_rotate_b, -1);
    d(c, "join", a_join, -1); d(c, "to_a", a_to_a, 0); d(c, "to_ary", a_to_ary, 0); d(c, "to_h", a_to_h, 0); d(c, "inspect", a_inspect, 0); crate::builtins::object::alias_builtin(c, k, "to_s", "inspect");
    d(c, "==", a_eq, 1); d(c, "eql?", a_eql, 1); d(c, "hash", a_hash, 0); d(c, "<=>", a_cmp, 1); d(c, "+", a_plus, 1); d(c, "-", a_minus, 1); d(c, "difference", a_difference, -1);
    d(c, "*", a_mul, 1); d(c, "&", a_and, 1); d(c, "intersection", a_intersection, -1); d(c, "intersect?", a_intersect_p, 1); d(c, "|", a_or, 1); d(c, "union", a_union, -1);
    d(c, "concat", a_concat, -1); d(c, "clear", a_clear, 0); d(c, "replace", a_replace, 1); define_private_cfunc(c, k, "initialize_copy", a_replace, 1); d(c, "fill", a_fill, -1); d(c, "slice!", a_slice_b, -1);
    d(c, "min", a_min, -1); d(c, "max", a_max, -1); d(c, "sum", a_sum, -1); d(c, "count", a_count, -1); d(c, "take", a_take, 1); d(c, "drop", a_drop, 1);
    d(c, "take_while", a_take_while, 0); d(c, "drop_while", a_drop_while, 0); d(c, "zip", a_zip, -1); d(c, "product", a_product, -1); d(c, "combination", a_combination, 1);
    d(c, "permutation", a_permutation, -1); d(c, "repeated_combination", a_repeated_combination, 1); d(c, "repeated_permutation", a_repeated_permutation, 1);
    d(c, "transpose", a_transpose, 0); d(c, "assoc", a_assoc, 1); d(c, "rassoc", a_rassoc, 1); d(c, "values_at", a_values_at, -1); d(c, "dig", a_dig, -1);
    d(c, "sample", a_sample, -1); d(c, "shuffle", a_shuffle, -1); d(c, "shuffle!", a_shuffle_b, -1); d(c, "cycle", a_cycle, -1); d(c, "bsearch", a_bsearch, 0);
    d(c, "pack", a_pack, -1); d(c, "any?", a_any, -1); d(c, "all?", a_all, -1); d(c, "none?", a_none, -1); d(c, "one?", a_one, -1);
    d(c, "find", a_find, -1); d(c, "detect", a_find, -1);
    d(c, "minmax", a_minmax, 0); d(c, "freeze", a_freeze, 0);
    d(c, "fetch_values", a_fetch_values, -1); d(c, "rfind", a_rfind, -1); d(c, "bsearch_index", a_bsearch_index, 0); d(c, "deconstruct", a_to_ary, 0);
    // rb_ary_s_new: Array's own (a frame of its own in backtraces), then #initialize
    define_singleton_cfunc(c, k, "new", a_s_new, -1);
    let _ = (a_frozen_dup, a_first_n_compat);
}
