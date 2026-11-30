// Range core.  Methods in builtins/range_methods.rs.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]

#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::heap::obj_set_flags;
use crate::object::*;
use crate::value::*;
use crate::vm::*;

impl Ctx {
    pub fn range_new(&mut self, b: Value, e: Value, excl: bool) -> Value {
        let k = self.vm().c_range.get();
        self.alloc(k, Body::Range(b, e, excl))
    }
    /// (begin, end, exclusive) of a Range; (nil, nil, false) for anything else.
    #[inline]
    pub fn range_parts(&self, r: Value) -> (Value, Value, bool) { if is_range(r) { self.range(r) } else { (NIL, NIL, false) } }
}
fn is_nan_float(v: Value) -> bool { crate::heap::is_float(v) && crate::heap::float_val(v).is_nan() }
/// range_init's check: the ends must be comparable.
#[inline(always)]
fn range_ends_plain(b: Value, e: Value) -> bool {
    (b.is_fixnum() && e.is_fixnum()) || b == NIL || e == NIL
        || (crate::numeric::is_numeric(b) && crate::numeric::is_numeric(e) && !is_nan_float(b) && !is_nan_float(e))   // NaN <=> x is nil
        || (is_string(b) && is_string(e))
}
pub fn range_check(c: &mut Ctx, b: Value, e: Value) -> Result<(), Esc> {
    if !range_ends_plain(b, e) {
        let r = funcall(c, b, crate::symbol::s::cmp, &[e], std::ptr::null())?;
        if r == NIL { return arg_err(c, "bad value for range"); }
    }
    Ok(())
}
pub fn range_new_checked(c: &mut Ctx, b: Value, e: Value, excl: bool) -> RV {
    // precise: b / e are read again after a #<=> of their own (not in the other builds: the stack scan keeps them)
    if crate::gc::PRECISE && !range_ends_plain(b, e) { return range_new_cmp(c, b, e, excl); }
    range_check(c, b, e)?;
    let r = c.range_new(b, e, excl);
    obj_set_flags(r, FL_FROZEN);
    Ok(r)
}
/// The ends compared by a #<=> of their own (Ruby code): parked, as they are read again after it.
#[cold]
#[inline(never)]
fn range_new_cmp(c: &mut Ctx, b: Value, e: Value, excl: bool) -> RV {
    c.park(2, |c, p| {
        p.set(0, b); p.set(1, e);
        range_check(c, p.get(0), p.get(1))?;
        let r = c.range_new(p.get(0), p.get(1), excl);
        obj_set_flags(r, FL_FROZEN);
        Ok(r)
    })
}

/// Resolve a range against a length (for Array#[] / String#[]): (start, len), None if out of range.
pub fn range_beg_len(c: &mut Ctx, r: Value, len: i64, err: i32) -> Result<Option<(i64, i64)>, Esc> {
    // the range in a slot: the begin's to_int runs Ruby code, and the end / the range are read again after it
    crate::gc::result_slot(c, |c, os| {
        os.set(r);
        let (b, _, _) = c.range_parts(r);
        let mut beg = if b == NIL { 0 } else { crate::builtins::numeric_methods::num_to_long(c, b)? };
        let r = crate::gc::kept(os, r);
        let (_, e, excl) = c.range_parts(r);
        let mut end = if e == NIL { len } else { crate::builtins::numeric_methods::num_to_long(c, e)? };
        let r = crate::gc::kept(os, r);
        let excl = if e == NIL { true } else { excl };
        let ob = beg; let oe = end;
        if beg < 0 { beg += len; if beg < 0 { return out_of_range(c, r, err, ob, oe); } }
        if end < 0 { end += len; }
        if !excl { end = end.saturating_add(1); }
        if err == 0 || err == 2 {
            if beg > len { return out_of_range(c, r, err, ob, oe); }
            if end > len { end = len; }
        }
        let l = end.saturating_sub(beg).max(0);
        Ok(Some((beg, l)))
    })
}
fn out_of_range(c: &mut Ctx, r: Value, err: i32, _b: i64, _e: i64) -> Result<Option<(i64, i64)>, Esc> {
    if err != 0 {
        let s = crate::builtins::kernel::inspect_str(c, r)?;
        return err_range(c, format!("{} out of range", s));
    }
    Ok(None)
}
fn err_range<T>(c: &mut Ctx, m: String) -> Result<T, Esc> { crate::vm::err(c, c.vm().c_range_error.get(), m) }
