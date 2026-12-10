// Rational: num/den Integers, den > 0, gcd(num, den) == 1.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::args::{Args, Rooted};
use crate::bignum::*;
use crate::builtins::complex::{cpx_parts, cpx_raw, is_complex};
use crate::builtins::kernel::*;
use crate::builtins::numeric_methods::{coerce_bin, round_half_mode};
use crate::heap::obj_set_flags;
use crate::numeric::*;
use crate::symbol::{intern, s};
use crate::object::*;
use crate::value::*;
use crate::vm::*;
use crate::cfa;
use std::cmp::Ordering;

pub struct RRational { pub num: Value, pub den: Value }
impl RData for RRational {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.num); m.visit(&mut self.den); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

// ---- Integer helpers on Values (fixnum fast paths) ----------------------------------------
// A helper that can make a bignum takes `&mut Ctx`; nested uses name their intermediates.

pub fn iadd(c: &mut Ctx, a: Value, b: Value) -> Value {
    if a.is_fixnum() && b.is_fixnum() { return c.int_from_i64(a.as_fix() + b.as_fix()); }
    let r = c.to_big(a).add(&c.to_big(b)); c.big_to_value(r)
}
pub fn isub(c: &mut Ctx, a: Value, b: Value) -> Value {
    if a.is_fixnum() && b.is_fixnum() { return c.int_from_i64(a.as_fix() - b.as_fix()); }
    let r = c.to_big(a).sub(&c.to_big(b)); c.big_to_value(r)
}
pub fn imul(c: &mut Ctx, a: Value, b: Value) -> Value {
    if a.is_fixnum() && b.is_fixnum() { return c.int_from_i128(a.as_fix() as i128 * b.as_fix() as i128); }
    let r = c.to_big(a).mul(&c.to_big(b)); c.big_to_value(r)
}
/// floored division; b != 0
pub fn idiv(c: &mut Ctx, a: Value, b: Value) -> Value {
    if a.is_fixnum() && b.is_fixnum() { let (x, y) = (a.as_fix(), b.as_fix()); let q = x / y; return c.int_from_i64(if x % y != 0 && ((x < 0) != (y < 0)) { q - 1 } else { q }); }
    let r = c.to_big(a).divmod(&c.to_big(b)).0; c.big_to_value(r)
}
// Helpers that allocate more than once park their inputs and intermediates (each primitive above reads its inputs
// before its one allocation).  When every part is a Fixnum they compute in i128 instead: no allocation but the
// result, so no park; a result that does not fit Fixnums takes the parked path.
#[inline(always)]
fn fx(v: Value) -> Option<i128> { if v.is_fixnum() { Some(v.as_fix() as i128) } else { None } }
#[inline(always)]
fn fixable128(x: i128) -> bool { x >= FIXNUM_MIN as i128 && x <= FIXNUM_MAX as i128 }
fn gcd128(a: i128, b: i128) -> i128 { let (mut a, mut b) = (a.abs(), b.abs()); while b != 0 { let r = a % b; a = b; b = r; } a }
/// n/d reduced (d != 0) when both fit Fixnums: its only allocation is the Rational
fn rat_from_i128(c: &mut Ctx, n: i128, d: i128) -> Option<Value> {
    let (mut n, mut d) = if d < 0 { (-n, -d) } else { (n, d) };
    let g = gcd128(n, d);
    if g > 1 { n /= g; d /= g; }
    if fixable128(n) && fixable128(d) { Some(rat_raw(c, Value::fix(n as i64), Value::fix(d as i64))) } else { None }
}
/// floored a / b (b != 0)
#[inline(always)]
fn fdiv128(a: i128, b: i128) -> i128 { let q = a / b; if a % b != 0 && ((a < 0) != (b < 0)) { q - 1 } else { q } }
pub fn imod(c: &mut Ctx, a: Value, b: Value) -> Value {
    if let (Some(x), Some(y)) = (fx(a), fx(b)) { return c.int_from_i128(x - fdiv128(x, y) * y); }
    c.park_low(3, |c, p| { p.set(0, a); p.set(1, b); p.set(2, idiv(c, a, b)); let m = imul(c, p.get(2), p.get(1)); isub(c, p.get(0), m) })
}
pub fn icmp(c: &Ctx, a: Value, b: Value) -> Ordering {
    if a.is_fixnum() && b.is_fixnum() { return a.as_fix().cmp(&b.as_fix()); }
    c.to_big(a).cmp(&c.to_big(b))
}
pub fn ineg(c: &mut Ctx, a: Value) -> Value { if a.is_fixnum() { c.int_from_i64(-a.as_fix()) } else { let r = c.big(a).neg(); c.big_to_value(r) } }
pub fn isneg(c: &Ctx, a: Value) -> bool { if a.is_fixnum() { a.as_fix() < 0 } else { c.big(a).neg } }
pub fn iszero(a: Value) -> bool { a == Value::fix(0) }
pub fn iabs(c: &mut Ctx, a: Value) -> Value { if isneg(c, a) { ineg(c, a) } else { a } }
pub fn igcd(c: &mut Ctx, a: Value, b: Value) -> Value {
    if a.is_fixnum() && b.is_fixnum() {
        let (mut x, mut y) = (a.as_fix().unsigned_abs(), b.as_fix().unsigned_abs());
        while y != 0 { let r = x % y; x = y; y = r; }
        return c.int_from_i128(x as i128);
    }
    let r = c.to_big(a).gcd(&c.to_big(b)); c.big_to_value(r)
}
pub fn ipow(c: &mut Ctx, a: Value, e: u64) -> Value {
    if a.is_fixnum() { if let Ok(e32) = u32::try_from(e) { if let Some(r) = a.as_fix().checked_pow(e32) { return c.int_from_i64(r); } } }
    let r = c.to_big(a).pow(e); c.big_to_value(r)
}
pub fn iodd(c: &Ctx, a: Value) -> bool { if a.is_fixnum() { a.as_fix() & 1 == 1 } else { c.big(a).is_odd() } }
pub fn istr(c: &Ctx, a: Value) -> String { if a.is_fixnum() { a.as_fix().to_string() } else { c.big(a).to_string_radix(10) } }
pub fn int_to_f(c: &Ctx, a: Value) -> f64 { if a.is_fixnum() { a.as_fix() as f64 } else { c.big(a).to_f64() } }
pub fn ratio_f64(c: &Ctx, n: Value, d: Value) -> f64 {
    if n.is_fixnum() && d.is_fixnum() && n.as_fix().unsigned_abs() < (1 << 53) && d.as_fix() < (1 << 53) { return n.as_fix() as f64 / d.as_fix() as f64; }
    BigInt::ratio_to_f64(&c.to_big(n), &c.to_big(d))
}

// ---- construction --------------------------------------------------------------------------

pub fn is_rational(c: &Ctx, v: Value) -> bool { c.data::<RRational>(v).is_some() }
pub fn rat_parts(c: &Ctx, v: Value) -> (Value, Value) { let r = c.data::<RRational>(v).expect("a Rational"); (r.num, r.den) }

/// Already-normalized parts.
pub fn rat_raw(c: &mut Ctx, num: Value, den: Value) -> Value {
    let k = c.vm().c_rational.get();
    // built after the slot is found: num and den stay on the stack (rooted) through a collection
    let v = c.alloc_with(k, move || Body::Data(Box::new(RRational { num, den })));
    obj_set_flags(v, FL_FROZEN);
    v
}
/// num/den (den != 0), reduced.
pub fn rat_new(c: &mut Ctx, num: Value, den: Value) -> Value {
    if let (Some(n), Some(d)) = (fx(num), fx(den)) { if let Some(v) = rat_from_i128(c, n, d) { return v; } }
    c.park_low(3, |c, p| {
        p.set(0, num); p.set(1, den);
        if isneg(c, den) { p.set(0, ineg(c, p.get(0))); p.set(1, ineg(c, p.get(1))); }
        if p.get(1) == Value::fix(1) { return rat_raw(c, p.get(0), p.get(1)); }
        p.set(2, igcd(c, p.get(0), p.get(1)));
        let g = p.get(2);
        if g != Value::fix(1) && !iszero(g) { p.set(0, idiv(c, p.get(0), g)); p.set(1, idiv(c, p.get(1), p.get(2))); }
        rat_raw(c, p.get(0), p.get(1))
    })
}
fn zerodiv<T>(c: &mut Ctx) -> Result<T, Esc> { err(c, c.vm().c_zero_div_error.get(), "divided by 0") }
pub fn rat_new_checked(c: &mut Ctx, num: Value, den: Value) -> RV {
    if iszero(den) { return zerodiv(c); }
    Ok(rat_new(c, num, den))
}

/// Exact (num, den) of a finite float.
pub fn float_parts(c: &mut Ctx, f: f64) -> (Value, Value) {
    if f == 0.0 { return (Value::fix(0), Value::fix(1)); }
    let bits = f.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64;
    let mut m = bits & ((1u64 << 52) - 1);
    let mut e = if exp == 0 { -1074 } else { m |= 1 << 52; exp - 1075 };
    let tz = (m.trailing_zeros() as i64).min(if e < 0 { -e } else { 0 });
    m >>= tz; e += tz;
    let mut n = BigInt::from_u64(m);
    if f < 0.0 { n = n.neg(); }
    if e >= 0 { (c.big_to_value(n.shl(e as usize)), Value::fix(1)) }
    else { let nv = c.big_to_value(n); c.park_low(1, |c, p| { p.set(0, nv); let d = c.big_to_value(BigInt::from_i64(1).shl((-e) as usize)); (p.get(0), d) }) }
}
pub fn float_to_r(c: &mut Ctx, f: f64) -> RV {
    if !f.is_finite() { return err(c, c.vm().c_float_domain_error.get(), float_to_s(f)); }
    let (n, d) = float_parts(c, f);
    Ok(rat_raw(c, n, d))
}

/// (num, den) for Integer / Rational
fn exact_parts(c: &Ctx, v: Value) -> Option<(Value, Value)> {
    if is_integer(v) { Some((v, Value::fix(1))) } else { c.data::<RRational>(v).map(|r| (r.num, r.den)) }
}
pub fn rat_to_f(c: &Ctx, v: Value) -> f64 { let (n, d) = rat_parts(c, v); ratio_f64(c, n, d) }

// ---- exact (Integer / Rational) helpers for other builtins; results canonical ----------------

pub fn ex_canon(c: &Ctx, v: Value) -> Value { if let Some((n, d)) = exact_parts(c, v) { if d == Value::fix(1) { return n; } } v }
fn ep(c: &Ctx, v: Value) -> (Value, Value) { exact_parts(c, v).expect("exact number") }
pub fn ex_add(c: &mut Ctx, a: Value, b: Value) -> Value { if a.is_fixnum() && b.is_fixnum() { return iadd(c, a, b); } let r = add_parts(c, ep(c, a), ep(c, b), false); ex_canon(c, r) }
pub fn ex_sub(c: &mut Ctx, a: Value, b: Value) -> Value { if a.is_fixnum() && b.is_fixnum() { return isub(c, a, b); } let r = add_parts(c, ep(c, a), ep(c, b), true); ex_canon(c, r) }
pub fn ex_mul(c: &mut Ctx, a: Value, b: Value) -> Value { if a.is_fixnum() && b.is_fixnum() { return imul(c, a, b); } let r = mul_parts(c, ep(c, a), ep(c, b)); ex_canon(c, r) }
/// b != 0
pub fn ex_div(c: &mut Ctx, a: Value, b: Value) -> Value { let (n, d) = ep(c, b); let r = mul_parts(c, ep(c, a), (d, n)); ex_canon(c, r) }
pub fn ex_cmp(c: &mut Ctx, a: Value, b: Value) -> Ordering {
    if is_integer(a) && is_integer(b) { return icmp(c, a, b); }
    let ((an, ad), (bn, bd)) = (ep(c, a), ep(c, b));
    if let (Some(an), Some(ad), Some(bn), Some(bd)) = (fx(an), fx(ad), fx(bn), fx(bd)) { return (an * bd).cmp(&(bn * ad)); }
    // the four parts and x parked while y is made (a and b are the caller's)
    c.park_low(5, |c, p| {
        p.set(1, an); p.set(2, ad); p.set(3, bn); p.set(4, bd);
        p.set(0, imul(c, p.get(1), p.get(4)));
        let y = imul(c, p.get(3), p.get(2));
        icmp(c, p.get(0), y)
    })
}
pub fn ex_floor(c: &mut Ctx, a: Value) -> Value { if is_integer(a) { a } else { let (n, d) = rat_parts(c, a); idiv(c, n, d) } }
/// a mod m (m > 0 exact)
pub fn ex_mod(c: &mut Ctx, a: Value, m: Value) -> Value {
    // (n/d) mod m = (n mod m*d) / d
    if let (Some((n, d)), Some(mm)) = (exact_parts(c, a), fx(m)) {
        if let (Some(n), Some(d)) = (fx(n), fx(d)) {
            let md = mm * d;
            let r = n - fdiv128(n, md) * md;
            if d == 1 { return c.int_from_i128(r); }
            if let Some(v) = rat_from_i128(c, r, d) { return ex_canon(c, v); }
        }
    }
    c.park_low(3, |c, s| {
        s.set(0, a); s.set(1, m);
        s.set(2, ex_div(c, a, m));
        s.set(2, ex_floor(c, s.get(2)));
        let p = ex_mul(c, s.get(2), s.get(1));
        ex_sub(c, s.get(0), p)
    })
}
pub fn ex_to_f(c: &Ctx, a: Value) -> f64 { if is_integer(a) { int_to_f(c, a) } else { rat_to_f(c, a) } }
pub fn ex_to_s(c: &Ctx, a: Value) -> String { if is_integer(a) { istr(c, a) } else { let (n, d) = rat_parts(c, a); format!("{}/{}", istr(c, n), istr(c, d)) } }

// ---- arithmetic ----------------------------------------------------------------------------

// slots: an ad bn bd x y
fn add_parts(c: &mut Ctx, a: (Value, Value), b: (Value, Value), sub: bool) -> Value {
    if let (Some(an), Some(ad), Some(bn), Some(bd)) = (fx(a.0), fx(a.1), fx(b.0), fx(b.1)) {
        let bn = if sub { -bn } else { bn };
        let (n, d) = if ad == bd { (an + bn, ad) } else { (an * bd + bn * ad, ad * bd) };
        if let Some(v) = rat_from_i128(c, n, d) { return v; }
    }
    c.park_low(6, |c, p| {
        p.set(0, a.0); p.set(1, a.1); p.set(2, b.0); p.set(3, b.1);
        if sub { p.set(2, ineg(c, p.get(2))); }
        if p.get(1) == p.get(3) { let n = iadd(c, p.get(0), p.get(2)); return rat_new(c, n, p.get(1)); }
        p.set(4, imul(c, p.get(0), p.get(3)));
        p.set(5, imul(c, p.get(2), p.get(1)));
        p.set(4, iadd(c, p.get(4), p.get(5)));
        let d = imul(c, p.get(1), p.get(3));
        rat_new(c, p.get(4), d)
    })
}
fn mul_parts(c: &mut Ctx, a: (Value, Value), b: (Value, Value)) -> Value {
    let (an, ad) = a; let (bn, bd) = b;
    if iszero(an) || iszero(bn) { return rat_raw(c, Value::fix(0), Value::fix(1)); }
    if let (Some(an), Some(ad), Some(bn), Some(bd)) = (fx(an), fx(ad), fx(bn), fx(bd)) {
        if let Some(v) = rat_from_i128(c, an * bn, ad * bd) { return v; }
    }
    // slots: an ad bn bd g1 g2 x n
    c.park_low(8, |c, p| {
        p.set(0, an); p.set(1, ad); p.set(2, bn); p.set(3, bd);
        p.set(4, igcd(c, p.get(0), p.get(3))); p.set(5, igcd(c, p.get(2), p.get(1)));
        p.set(6, idiv(c, p.get(0), p.get(4)));
        let y = idiv(c, p.get(2), p.get(5));
        p.set(7, imul(c, p.get(6), y));
        p.set(6, idiv(c, p.get(1), p.get(5)));
        let y = idiv(c, p.get(3), p.get(4));
        let d = imul(c, p.get(6), y);
        if isneg(c, d) { p.set(6, d); p.set(7, ineg(c, p.get(7))); let d = ineg(c, p.get(6)); rat_raw(c, p.get(7), d) } else { rat_raw(c, p.get(7), d) }
    })
}

cfa!(rat_plus, |c, a, blk| {
    if let Some(p) = exact_parts(c, a.arg(0).v(c)) { return Ok(add_parts(c, rat_parts(c, a.recv().v(c)), p, false)); }
    if is_float(a.arg(0).v(c)) { return Ok(c.float_new(rat_to_f(c, a.recv().v(c)) + float_val(a.arg(0).v(c)))); }
    coerce_bin(c, a.recv().v(c), a.arg(0).v(c), s::plus, false)
});
cfa!(rat_minus, |c, a, blk| {
    if let Some(p) = exact_parts(c, a.arg(0).v(c)) { return Ok(add_parts(c, rat_parts(c, a.recv().v(c)), p, true)); }
    if is_float(a.arg(0).v(c)) { return Ok(c.float_new(rat_to_f(c, a.recv().v(c)) - float_val(a.arg(0).v(c)))); }
    coerce_bin(c, a.recv().v(c), a.arg(0).v(c), s::minus, false)
});
cfa!(rat_mul, |c, a, blk| {
    if let Some(p) = exact_parts(c, a.arg(0).v(c)) { return Ok(mul_parts(c, rat_parts(c, a.recv().v(c)), p)); }
    if is_float(a.arg(0).v(c)) { return Ok(c.float_new(rat_to_f(c, a.recv().v(c)) * float_val(a.arg(0).v(c)))); }
    coerce_bin(c, a.recv().v(c), a.arg(0).v(c), s::mul, false)
});
pub fn rat_div_v(c: &mut Ctx, s: Value, o: Value) -> RV {
    if let Some((n, d)) = exact_parts(c, o) {
        if iszero(n) { return zerodiv(c); }
        return Ok(mul_parts(c, rat_parts(c, s), (d, n)));
    }
    if is_float(o) { return Ok(c.float_new(rat_to_f(c, s) / float_val(o))); }
    coerce_bin(c, s, o, s::div, false)
}
cfa!(rat_div, |c, a, blk| rat_div_v(c, a.recv().v(c), a.arg(0).v(c)));
cfa!(rat_fdiv, |c, a, blk| {
    if exact_zero(c, a.arg(0).v(c)) { return Ok(c.float_new(rat_to_f(c, a.recv().v(c)) / 0.0)); }
    let d = rat_div_v(c, a.recv().v(c), a.arg(0).v(c))?;
    if is_rational(c, d) { return Ok(c.float_new(rat_to_f(c, d))); }
    if is_float(d) { return Ok(d); }
    funcall(c, d, s::to_f, &[], std::ptr::null())
});
cfa!(rat_uminus, |c, a, blk| { let n = rat_parts(c, a.recv().v(c)).0; let n = ineg(c, n); let d = rat_parts(c, a.recv().v(c)).1; Ok(rat_raw(c, n, d)) });
cfa!(rat_abs, |c, a, blk| { let n = rat_parts(c, a.recv().v(c)).0; Ok(if isneg(c, n) { let n = ineg(c, n); let d = rat_parts(c, a.recv().v(c)).1; rat_raw(c, n, d) } else { a.recv().v(c) }) });

cfa!(rat_pow, |c, a, blk| {
    let slf = a.recv();
    // the exponent, an Integer when it is a Rational with denominator 1; read at each use
    let oe = |c: &Ctx| { let o = a.arg(0).read(c); if is_rational(c, o.v()) && rat_parts(c, o.v()).1 == Value::fix(1) { rat_parts(c, o.v()).0 } else { o.v() } };
    if exact_zero(c, a.arg(0).v(c)) { return Ok(rat_raw(c, Value::fix(1), Value::fix(1))); }
    let (n, d) = rat_parts(c, slf.v(c));
    // 0**n and 1**n of an exact n
    if d == Value::fix(1) && (is_integer(oe(c)) || is_rational(c, oe(c))) {
        if n == Value::fix(1) { return Ok(rat_raw(c, Value::fix(1), Value::fix(1))); }
        if n == Value::fix(-1) && is_integer(oe(c)) { let x = Value::fix(if iodd(c, oe(c)) { -1 } else { 1 }); return Ok(rat_raw(c, x, Value::fix(1))); }
        if iszero(n) {
            let neg = if is_integer(oe(c)) { isneg(c, oe(c)) } else { isneg(c, rat_parts(c, oe(c)).0) };
            if neg { return zerodiv(c); }
            return Ok(rat_raw(c, Value::fix(0), Value::fix(1)));
        }
    }
    if is_integer(oe(c)) {
        if !oe(c).is_fixnum() { return arg_err(c, "exponent is too large"); }
        let e = oe(c).as_fix();
        let ea = e.unsigned_abs();
        let bits = (c.to_big(n).bit_length().max(c.to_big(d).bit_length()) as u64).saturating_mul(ea);
        if bits > 1u64 << 34 { return arg_err(c, "exponent is too large"); }
        // the numerator parked while the denominator (and their negations) are made; both read from the receiver
        return Ok(c.park_low(2, |c, p| {
            let (n, d) = rat_parts(c, slf.v(c));
            p.set(0, ipow(c, if e > 0 { n } else { d }, ea));
            let (n, d) = rat_parts(c, slf.v(c));
            p.set(1, ipow(c, if e > 0 { d } else { n }, ea));
            if isneg(c, p.get(1)) { p.set(0, ineg(c, p.get(0))); p.set(1, ineg(c, p.get(1))); }
            rat_raw(c, p.get(0), p.get(1))
        }));
    }
    if is_float(oe(c)) || is_rational(c, oe(c)) {
        // the first Float parked while the second is made (a Float may be a heap object)
        return c.park(1, |c, p| {
            p.set(0, c.float_new(rat_to_f(c, slf.v(c))));
            let y = if is_rational(c, oe(c)) { c.float_new(rat_to_f(c, oe(c))) } else { oe(c) };
            funcall(c, p.get(0), s::pow, &[y], std::ptr::null())
        });
    }
    coerce_bin(c, slf.v(c), oe(c), s::pow, false)
});

pub fn rat_cmp_v(c: &mut Ctx, s: Value, o: Value) -> RV {
    // ex_cmp: i128 for Fixnum parts, else the first product parked while the second is made
    if exact_parts(c, o).is_some() { return Ok(Value::fix(ex_cmp(c, s, o) as i64)); }
    if is_float(o) {
        let (x, y) = (rat_to_f(c, s), float_val(o));
        return Ok(match x.partial_cmp(&y) { Some(ord) => Value::fix(ord as i64), None => NIL });
    }
    if o.is_heap() {
        // respond_to may collect: s and o parked
        return c.park(2, |c, p| {
            p.set(0, s); p.set(1, o);
            if respond_to(c, p.get(1), s::coerce, true) && !is_string(p.get(1)) {
                // rb_num_coerce_cmp: an exception in #coerce goes through
                let r = funcall(c, p.get(1), s::coerce, &[p.get(0)], std::ptr::null())?;
                if r == NIL { return Ok(NIL); }
                if !is_array(r) || c.ary_len(r) != 2 { return type_err(c, "coerce must return [x, y]"); }
                let (x, y) = (c.ary(r)[0], c.ary(r)[1]);
                return funcall(c, x, s::cmp, &[y], std::ptr::null());
            }
            Ok(NIL)
        });
    }
    Ok(NIL)
}
cfa!(rat_cmp, |c, a, blk| rat_cmp_v(c, a.recv().v(c), a.arg(0).v(c)));
cfa!(rat_eq, |c, a, blk| {
    let (n, d) = rat_parts(c, a.recv().v(c));
    if is_integer(a.arg(0).v(c)) { return Ok(Value::bool(d == Value::fix(1) && icmp(c, n, a.arg(0).v(c)) == Ordering::Equal)); }
    if is_rational(c, a.arg(0).v(c)) { let (on, od) = rat_parts(c, a.arg(0).v(c)); return Ok(Value::bool(icmp(c, n, on).is_eq() && icmp(c, d, od).is_eq())); }
    if is_float(a.arg(0).v(c)) { return Ok(Value::bool(rat_to_f(c, a.recv().v(c)) == float_val(a.arg(0).v(c)))); }
    let r = funcall(c, a.arg(0).v(c), s::eq, &[a.recv().v(c)], std::ptr::null())?;
    Ok(Value::bool(r.truthy()))
});
cfa!(rat_coerce, |c, a, blk| {
    if is_integer(a.arg(0).v(c)) { let r = rat_raw(c, a.arg(0).v(c), Value::fix(1)); return Ok(c.ary_new_from(&[r, a.recv().v(c)])); }
    if is_float(a.arg(0).v(c)) { let f = c.float_new(rat_to_f(c, a.recv().v(c))); return Ok(c.ary_new_from(&[a.arg(0).v(c), f])); }
    if is_rational(c, a.arg(0).v(c)) { return Ok(c.ary_new_from(&[a.arg(0).v(c), a.recv().v(c)])); }
    if is_complex(c, a.arg(0).v(c)) {
        let (re, im) = cpx_parts(c, a.arg(0).v(c));
        if exact_zero(c, im) {
            let r = if is_integer(re) { rat_raw(c, re, Value::fix(1)) } else { re };
            if is_rational(c, r) { return Ok(c.ary_new_from(&[r, a.recv().v(c)])); }
        }
        let x = cpx_raw(c, a.recv().v(c), Value::fix(0));
        return Ok(c.ary_new_from(&[a.arg(0).v(c), x]));
    }
    let cn = crate::vm::class_path(c, real_class_of(c, a.arg(0).v(c)));
    type_err(c, format!("{} can't be coerced into Rational", cn))
});

// ---- rounding -------------------------------------------------------------------------------

fn r_floor(c: &mut Ctx, n: Value, d: Value) -> Value { idiv(c, n, d) }
fn r_ceil(c: &mut Ctx, n: Value, d: Value) -> Value {
    if let (Some(x), Some(y)) = (fx(n), fx(d)) { return c.int_from_i128(-fdiv128(-x, y)); }
    c.park_low(1, |c, p| { p.set(0, d); let m = ineg(c, n); let q = idiv(c, m, p.get(0)); ineg(c, q) }) }
fn r_trunc(c: &mut Ctx, n: Value, d: Value) -> Value { if isneg(c, n) { r_ceil(c, n, d) } else { r_floor(c, n, d) } }
// slots: d, 2|n|, 2d, x, q
fn r_round(c: &mut Ctx, n: Value, d: Value, half: u8) -> Value {
    let neg = isneg(c, n);
    if let (Some(x), Some(d)) = (fx(n), fx(d)) {
        let (an2, dd) = (x.abs() * 2, d * 2);
        let q = match half {
            2 => fdiv128(an2 - d + dd - 1, dd),
            1 => { let t = an2 + d; let q = fdiv128(t, dd); if t - q * dd == 0 && q & 1 == 1 { q - 1 } else { q } }
            _ => fdiv128(an2 + d, dd),
        };
        return c.int_from_i128(if neg { -q } else { q });
    }
    c.park_low(5, |c, p| {
        p.set(0, d);
        let an = iabs(c, n);
        let two = Value::fix(2);
        p.set(1, imul(c, an, two));
        p.set(2, imul(c, p.get(0), two));
        let q = match half {
            2 => { p.set(3, isub(c, p.get(1), p.get(0))); let y = isub(c, p.get(2), Value::fix(1)); let t = iadd(c, p.get(3), y); idiv(c, t, p.get(2)) }
            1 => {
                p.set(3, iadd(c, p.get(1), p.get(0)));
                p.set(4, idiv(c, p.get(3), p.get(2)));
                let m = imod(c, p.get(3), p.get(2));
                if iszero(m) && iodd(c, p.get(4)) { isub(c, p.get(4), Value::fix(1)) } else { p.get(4) }
            }
            _ => { let x = iadd(c, p.get(1), p.get(0)); idiv(c, x, p.get(2)) }
        };
        if neg { ineg(c, q) } else { q }
    })
}
fn r_by_mode(c: &mut Ctx, mode: u8, half: u8, n: Value, d: Value) -> Value {
    match mode { b'f' => r_floor(c, n, d), b'c' => r_ceil(c, n, d), b't' => r_trunc(c, n, d), _ => r_round(c, n, d, half) }
}
fn rat_round_common(c: &mut Ctx, a: Args, mode: u8) -> RV {
    let slf = a.recv();
    let half = if mode == b'r' { round_half_mode(c, &a.vals(c))? } else { 0 };
    let npos = a.len() - (mode == b'r' && kw_arg(c, &a.vals(c)).is_some()) as usize;
    if npos > 1 { return arg_err(c, format!("wrong number of arguments (given {}, expected 0..1)", npos)); }
    let (n, d) = rat_parts(c, slf.v(c));
    if npos == 0 { return Ok(r_by_mode(c, mode, half, n, d)); }
    if !is_integer(a.arg(0).v(c)) { return type_err(c, "not an integer"); }
    let nd = a.arg(0).read(c);
    let nd = match if nd.v().is_fixnum() { Some(nd.v().as_fix()) } else { c.to_big(nd.v()).to_i64() } { Some(k) => k, None => return arg_err(c, "exponent is too large") };
    if nd.unsigned_abs().saturating_mul(4) > 1u64 << 34 { return arg_err(c, "exponent is too large"); }
    Ok(rat_round_nd(c, slf.v(c), nd, mode, half))
}
/// round/floor/ceil/truncate (mode r/f/c/t) of a Rational to k decimal digits
// slots: 10^|k|, the scaled Rational, the rounded Integer (s is the caller's)
pub fn rat_round_nd(c: &mut Ctx, s: Value, k: i64, mode: u8, half: u8) -> Value {
    // 0 10^|k|, 1 the scaled Rational, 2 the rounded Integer, 3 s: parked first, the fast path allocates too
    c.park_low(4, |c, q| {
        q.set(3, s);
        // Fixnum scale and scaled parts: the scaled Rational's parts are immediates
        if k >= 1 {
            if let Some(p) = u32::try_from(k).ok().and_then(|k| 10i64.checked_pow(k)).filter(|&p| Value::fixable(p)) {
                let (n, d) = rat_parts(c, q.get(3));
                let sc = mul_parts(c, (n, d), (Value::fix(p), Value::fix(1)));
                let (sn, sd) = rat_parts(c, sc);
                if sn.is_fixnum() && sd.is_fixnum() { let r = r_by_mode(c, mode, half, sn, sd); return rat_new(c, r, Value::fix(p)); }
            }
        }
        q.set(0, ipow(c, Value::fix(10), k.unsigned_abs()));
        let (n, d) = rat_parts(c, q.get(3));
        let p = q.get(0);
        q.set(1, if k >= 0 { mul_parts(c, (n, d), (p, Value::fix(1))) } else { mul_parts(c, (n, d), (Value::fix(1), p)) });
        let (sn, sd) = rat_parts(c, q.get(1));
        q.set(2, r_by_mode(c, mode, half, sn, sd));
        let res = if k >= 0 { rat_new(c, q.get(2), q.get(0)) } else { let x = imul(c, q.get(2), q.get(0)); rat_raw(c, x, Value::fix(1)) };
        if k < 1 { q.set(1, res); let (rn, rd) = rat_parts(c, res); return r_trunc(c, rn, rd); }
        res
    })
}
cfa!(rat_floor, |c, a, blk| rat_round_common(c, a, b'f'));
cfa!(rat_ceil, |c, a, blk| rat_round_common(c, a, b'c'));
cfa!(rat_truncate, |c, a, blk| rat_round_common(c, a, b't'));
cfa!(rat_round, |c, a, blk| rat_round_common(c, a, b'r'));

// ---- conversions ----------------------------------------------------------------------------

cfa!(rat_to_s, |c, a, blk| {
    let (n, d) = rat_parts(c, a.recv().v(c));
    let t = format!("{}/{}", istr(c, n), istr(c, d));
    Ok(c.str_new_enc(t.as_bytes(), crate::object::ENC_ASCII))
});
cfa!(rat_inspect, |c, a, blk| {
    let (n, d) = rat_parts(c, a.recv().v(c));
    let t = format!("({}/{})", istr(c, n), istr(c, d));
    Ok(c.str_new_enc(t.as_bytes(), crate::object::ENC_ASCII))
});
cfa!(rat_to_f_m, |c, a, blk| Ok(c.float_new(rat_to_f(c, a.recv().v(c)))));
cfa!(rat_to_i, |c, a, blk| { let (n, d) = rat_parts(c, a.recv().v(c)); Ok(r_trunc(c, n, d)) });
cfa!(rat_to_r, |c, a, blk| Ok(a.recv().v(c)));
cfa!(rat_num, |c, a, blk| Ok(rat_parts(c, a.recv().v(c)).0));
cfa!(rat_den, |c, a, blk| Ok(rat_parts(c, a.recv().v(c)).1));
cfa!(rat_pos_p, |c, a, blk| { let n = rat_parts(c, a.recv().v(c)).0; Ok(Value::bool(!isneg(c, n) && !iszero(n))) });
cfa!(rat_neg_p, |c, a, blk| Ok(Value::bool(isneg(c, rat_parts(c, a.recv().v(c)).0))));
cfa!(rat_hash, |c, a, blk| {
    let n = rat_parts(c, a.recv().v(c)).0;
    let hn = crate::hash::key_hash(c, n)?;
    let d = rat_parts(c, a.recv().v(c)).1;
    let h = crate::astrust::hash_merge(hn, crate::hash::key_hash(c, d)? ^ 0x5241);
    Ok(Value::fix((h >> 2) as i64))
});

/// Simplest rational within [a, b] (a <= b), both as (num, den) with positive den.
fn simplest_between(c: &mut Ctx, a: (Value, Value), b: (Value, Value)) -> (Value, Value) {
    // 0 a.0, 1 a.1, 2 b.0, 3 b.1, 4 p0, 5 p1, 6 q0, 7 q1, 8 ceil, 9 k, 10 p2, 11 q2, 12 b - k, 13 a - k
    c.park_low(14, |c, p| {
        p.set(0, a.0); p.set(1, a.1); p.set(2, b.0); p.set(3, b.1);
        p.set(4, Value::fix(0)); p.set(5, Value::fix(1)); p.set(6, Value::fix(1)); p.set(7, Value::fix(0));
        let one = Value::fix(1);
        loop {
            let ce = r_ceil(c, p.get(0), p.get(1));
            p.set(8, ce);
            // ce < b ?
            let x = imul(c, p.get(8), p.get(3));
            if icmp(c, x, p.get(2)) == Ordering::Less { break; }
            let k = isub(c, p.get(8), one);
            p.set(9, k);
            let t = imul(c, p.get(9), p.get(5)); let p2 = iadd(c, t, p.get(4)); p.set(10, p2);
            let t = imul(c, p.get(9), p.get(7)); let q2 = iadd(c, t, p.get(6)); p.set(11, q2);
            // t = 1/(b - k); b = 1/(a - k); a = t
            let t = imul(c, p.get(9), p.get(3)); let bk = isub(c, p.get(2), t); p.set(12, bk);
            let t = imul(c, p.get(9), p.get(1)); let ak = isub(c, p.get(0), t); p.set(13, ak);
            let (na0, na1, nb0, nb1) = (p.get(3), p.get(12), p.get(1), p.get(13));
            p.set(0, na0); p.set(1, na1); p.set(2, nb0); p.set(3, nb1);
            p.set(4, p.get(5)); p.set(6, p.get(7)); p.set(5, p.get(10)); p.set(7, p.get(11));
        }
        let t = imul(c, p.get(8), p.get(5)); let pn = iadd(c, t, p.get(4)); p.set(10, pn);
        let t = imul(c, p.get(8), p.get(7)); let qn = iadd(c, t, p.get(6));
        (p.get(10), qn)
    })
}
fn norm_pair(c: &mut Ctx, n: Value, d: Value) -> (Value, Value) { let r = rat_new(c, n, d); rat_parts(c, r) }
fn to_exact_pair(c: &mut Ctx, v: Value) -> Result<(Value, Value), Esc> {
    if let Some(p) = exact_parts(c, v) { return Ok(p); }
    if is_float(v) { let f = float_val(v); if !f.is_finite() { return err(c, c.vm().c_float_domain_error.get(), float_to_s(f)); } return Ok(float_parts(c, f)); }
    // v parked: the message names it after to_r ran
    c.park(1, |c, q| {
        q.set(0, v);
        let r = funcall(c, q.get(0), intern(b"to_r"), &[], std::ptr::null())?;
        match exact_parts(c, r) { Some(p) => Ok(p), None => type_err(c, format!("can't convert {} into Rational", class_name_for_err(c, q.get(0)))) }
    })
}
fn rationalize_with(c: &mut Ctx, x: (Value, Value), e: Value) -> RV {
    // 0 x.0, 1 x.1, 2 e.0, 3 e.1, 4 |x|.0, 5 t1, 6 t2, 7 den, 8 a.0, 9 a.1, 10 b.0, 11 b.1, 12 q
    c.park(13, |c, p| {
        p.set(0, x.0); p.set(1, x.1);
        let ep = to_exact_pair(c, e)?;
        p.set(2, ep.0); p.set(3, ep.1);
        let ea = iabs(c, p.get(2)); p.set(2, ea);
        let neg = isneg(c, p.get(0));
        let xa = iabs(c, p.get(0)); p.set(4, xa);
        let t1 = imul(c, p.get(4), p.get(3)); p.set(5, t1);
        let t2 = imul(c, p.get(2), p.get(1)); p.set(6, t2);
        let den = imul(c, p.get(1), p.get(3)); p.set(7, den);
        let lo = isub(c, p.get(5), p.get(6)); let a = norm_pair(c, lo, p.get(7)); p.set(8, a.0); p.set(9, a.1);
        let hi = iadd(c, p.get(5), p.get(6)); let b = norm_pair(c, hi, p.get(7)); p.set(10, b.0); p.set(11, b.1);
        if icmp(c, p.get(8), p.get(10)).is_eq() && icmp(c, p.get(9), p.get(11)).is_eq() { return Ok(rat_new(c, p.get(0), p.get(1))); }
        let (pp, q) = simplest_between(c, (p.get(8), p.get(9)), (p.get(10), p.get(11)));
        p.set(12, q);
        let pp = if neg { ineg(c, pp) } else { pp };
        Ok(rat_new(c, pp, p.get(12)))
    })
}
cfa!(rat_rationalize, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if a.is_empty() { return Ok(a.recv().v(c)); }
    rationalize_with(c, rat_parts(c, a.recv().v(c)), a.arg(0).v(c))
});
cfa!(flo_to_r, |c, a, blk| float_to_r(c, float_val(a.recv().v(c))));
cfa!(flo_rationalize, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    let f = float_val(a.recv().v(c));
    if !f.is_finite() { return err(c, c.vm().c_float_domain_error.get(), float_to_s(f)); }
    if !a.is_empty() { let p = float_parts(c, f); return rationalize_with(c, p, a.arg(0).v(c)); }
    if f == 0.0 { return Ok(rat_raw(c, Value::fix(0), Value::fix(1))); }
    // f = m * 2^e with a 53-bit mantissa
    let (fr, ex) = frexp(f.abs());
    let m = (fr * 9007199254740992.0) as i64; let e = ex - 53;
    if e >= 0 {
        let mut b = BigInt::from_i64(m).shl(e as usize);
        if f < 0.0 { b = b.neg(); }
        let n = c.big_to_value(b);
        return Ok(rat_raw(c, n, Value::fix(1)));
    }
    // 0 den, 1 a.0, 2 a.1, 3 b.0, 4 b.1
    c.park(5, |c, p| {
        let den = c.big_to_value(BigInt::from_i64(1).shl((1 - e) as usize));
        p.set(0, den);
        let a2 = norm_pair(c, Value::fix(2 * m - 1), p.get(0)); p.set(1, a2.0); p.set(2, a2.1);
        let b2 = norm_pair(c, Value::fix(2 * m + 1), p.get(0)); p.set(3, b2.0); p.set(4, b2.1);
        let (pp, q) = simplest_between(c, (p.get(1), p.get(2)), (p.get(3), p.get(4)));
        p.set(0, q);
        let pp = if f < 0.0 { ineg(c, pp) } else { pp };
        Ok(rat_new(c, pp, p.get(0)))
    })
});
pub fn frexp(f: f64) -> (f64, i64) {
    if f == 0.0 || !f.is_finite() { return (f, 0); }
    let bits = f.to_bits();
    let exp = ((bits >> 52) & 0x7ff) as i64;
    if exp == 0 { let (m, e) = frexp(f * 2f64.powi(64)); return (m, e - 64); }
    let m = f64::from_bits((bits & !(0x7ffu64 << 52)) | (1022u64 << 52));
    (m, exp - 1022)
}
cfa!(flo_numerator, |c, a, blk| {
    let f = float_val(a.recv().v(c));
    if f.is_nan() || f.is_infinite() { return Ok(a.recv().v(c)); }
    let r = float_to_r(c, f)?; Ok(rat_parts(c, r).0)
});
cfa!(flo_denominator, |c, a, blk| {
    let f = float_val(a.recv().v(c));
    if !f.is_finite() { return Ok(Value::fix(1)); }
    let r = float_to_r(c, f)?; Ok(rat_parts(c, r).1)
});

// ---- parsing --------------------------------------------------------------------------------

fn skip_ws(b: &[u8], mut i: usize) -> usize { while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) { i += 1; } i }
/// digits with single underscores between digits
fn read_digits(b: &[u8], i: &mut usize) -> Option<(BigInt, usize)> {
    let st = *i;
    if st >= b.len() || !b[st].is_ascii_digit() { return None; }
    let mut j = st; let mut s = String::new(); let mut cnt = 0;
    while j < b.len() {
        if b[j].is_ascii_digit() { s.push(b[j] as char); cnt += 1; j += 1; }
        else if b[j] == b'_' && j + 1 < b.len() && b[j + 1].is_ascii_digit() && j > st { j += 1; }
        else { break; }
    }
    *i = j;
    Some((BigInt::parse(&s, 10).unwrap(), cnt))
}
/// returns (num, exp10) meaning num * 10**exp10 (exp10 saturates far beyond fixnum range)
fn read_num(b: &[u8], i: &mut usize) -> Option<(BigInt, i128)> {
    let mut ok = false;
    let mut n = BigInt::zero(); let mut nexp: i128 = 0;
    if *i < b.len() && b[*i] != b'.' {
        let (x, _) = read_digits(b, i)?;
        n = x; ok = true;
    }
    if *i < b.len() && b[*i] == b'.' {
        *i += 1;
        match read_digits(b, i) {
            None => return Some((n, nexp)),
            Some((fp, cnt)) => { n = n.mul(&BigInt::from_i64(10).pow(cnt as u64)).add(&fp); nexp = -(cnt as i128); ok = true; }
        }
    }
    if !ok { return None; }
    // an `r` suffix ends the operand (no exponent after it)
    if *i < b.len() && (b[*i] == b'r' || b[*i] == b'R') { *i += 1; return Some((n, nexp)); }
    if *i + 1 < b.len() && (b[*i] == b'e' || b[*i] == b'E') {
        let save = *i;
        *i += 1;
        let mut neg = false;
        let signed = b[*i] == b'-' || b[*i] == b'+';
        if signed { neg = b[*i] == b'-'; *i += 1; }
        match read_digits(b, i) {
            // CRuby keeps a consumed "e+" / "e-" even without digits (Rational("1e+") is 1)
            None => { if !signed { *i = save; } return Some((n, nexp)); }
            Some((e, _)) => {
                let e: i128 = e.to_i64().map(|x| x as i128).unwrap_or(1i128 << 100);
                nexp += if neg { -e } else { e };
            }
        }
    }
    Some((n, nexp))
}
const FIXNUM_LIM: i128 = (1i128 << 62) - 1;
/// 10**e as CRuby's Integer#** would compute it (ArgumentError when too large).
fn pow10(c: &mut Ctx, e: i128) -> Result<BigInt, Esc> {
    if e * 4 > 1i128 << 34 { return arg_err(c, "exponent is too large"); }
    Ok(BigInt::from_i64(10).pow(e as u64))
}
/// Ok(None) = parse failure.  The value may be a Float (+-0.0 / Infinity) for out-of-range exponents.
pub fn parse_rational(c: &mut Ctx, b: &[u8], strict: bool, raise: bool) -> Result<Option<Value>, Esc> {
    let mut i = skip_ws(b, 0);
    let mut neg = false;
    if i < b.len() && (b[i] == b'-' || b[i] == b'+') { neg = b[i] == b'-'; i += 1; }
    let Some((mut num, mut e)) = read_num(b, &mut i) else { return Ok(None) };
    let mut den = BigInt::from_i64(1);
    if i < b.len() && b[i] == b'/' {
        i += 1;
        match read_num(b, &mut i) {
            None if strict => return Ok(None),
            None => {} // to_r: "3/" and "1/-2" keep the numerator alone
            Some((dn, de)) => {
                if dn.is_zero() { if !raise { return Ok(None); } return zerodiv(c); }
                if strict && skip_ws(b, i) != b.len() { return Ok(None); }
                den = dn; e -= de;
            }
        }
    } else if strict && skip_ws(b, i) != b.len() { return Ok(None); }
    if e > 0 {
        if e > FIXNUM_LIM { return Ok(Some(c.float_new(if neg { f64::NEG_INFINITY } else { f64::INFINITY }))); }
        num = num.mul(&pow10(c, e)?);
    } else if e < 0 {
        if -e > FIXNUM_LIM { return Ok(Some(c.float_new(if neg { -0.0 } else { 0.0 }))); }
        den = den.mul(&pow10(c, -e)?);
    }
    if neg { num = num.neg(); }
    let n = c.big_to_value(num);
    Ok(Some(c.park_low(1, |c, p| { p.set(0, n); let d = c.big_to_value(den); rat_new(c, p.get(0), d) })))
}
cfa!(str_to_r, |c, a, blk| {
    let b = c.str_bytes(a.recv().v(c)).to_vec();
    match parse_rational(c, &b, false, true)? {
        None => Ok(rat_raw(c, Value::fix(0), Value::fix(1))),
        Some(v) if is_float(v) => { if float_val(v).is_infinite() { return err(c, c.vm().c_float_domain_error.get(), "Infinity"); } Ok(v) }
        Some(v) => Ok(v),
    }
});

// ---- Kernel#Rational ------------------------------------------------------------------------

fn exact_zero(c: &Ctx, v: Value) -> bool { v == Value::fix(0) || (is_rational(c, v) && iszero(rat_parts(c, v).0)) }
fn exact_one(c: &Ctx, v: Value) -> bool { v == Value::fix(1) || (is_rational(c, v) && rat_parts(c, v) == (Value::fix(1), Value::fix(1))) }

fn conv_arg(c: &mut Ctx, v: Value, raise: bool) -> Result<Option<Value>, Esc> {
    let mut v = v;
    if is_complex(c, v) { let (re, im) = cpx_parts(c, v); if exact_zero(c, im) { v = re; } }
    if is_float(v) { return Ok(Some(float_to_r(c, float_val(v))?)); }
    if is_string(v) {
        crate::builtins::numeric_methods::must_ascii_compat(c, v)?;
        let b = c.str_bytes(v).to_vec();
        return match parse_rational(c, &b, true, raise)? {
            Some(r) if is_float(r) => {
                if float_val(r) == 0.0 { return Ok(Some(rat_raw(c, Value::fix(0), Value::fix(1)))); }
                if !raise { return Ok(None); }
                err(c, c.vm().c_float_domain_error.get(), "Infinity")
            }
            Some(r) => Ok(Some(r)),
            None => { if !raise { return Ok(None); } let ins = inspect_str(c, v)?; arg_err(c, format!("invalid value for convert(): {}", ins)) }
        };
    }
    if !is_kind_of(c, v, c.vm().c_numeric.get()) && v.is_heap() {
        // v parked: respond_to / to_r / to_int may collect, and the message names v
        return c.park(1, |c, q| {
            q.set(0, v);
            if respond_to(c, q.get(0), intern(b"to_r"), true) {
                // exception: false also swallows what #to_r raises (rb_protect)
                let r = match funcall(c, q.get(0), intern(b"to_r"), &[], std::ptr::null()) {
                    Err(_) if !raise && c.esc == EscKind::Raise => { c.esc = EscKind::None; return Ok(None); }
                    r => r?,
                };
                if is_rational(c, r) { return Ok(Some(r)); }
                let cn = class_name_for_err(c, q.get(0));
                return type_err(c, format!("can't convert {} into Rational ({}#to_r gives {})", cn, cn, class_name_for_err(c, r)));
            }
            if respond_to(c, q.get(0), s::to_int, true) {
                // rb_check_to_int: an exception from to_int means "not an Integer"
                match funcall(c, q.get(0), s::to_int, &[], std::ptr::null()) {
                    Ok(r) if is_integer(r) => return Ok(Some(r)),
                    Ok(_) => {}
                    Err(_) => { c.esc = EscKind::None; }
                }
            }
            Ok(Some(q.get(0)))
        });
    }
    Ok(Some(v))
}
fn int_value(c: &mut Ctx, v: Value) -> RV {
    if is_integer(v) { return Ok(v); }
    if !is_numeric(v) && !is_rational(c, v) && v.is_heap() {
        // respond_to may collect
        return c.park(1, |c, q| {
            q.set(0, v);
            if respond_to(c, q.get(0), s::to_int, true) {
                match funcall(c, q.get(0), s::to_int, &[], std::ptr::null()) { Ok(r) if is_integer(r) => return Ok(r), Ok(_) => {} Err(_) => c.esc = EscKind::None }
            }
            type_err(c, "not an integer")
        });
    }
    type_err(c, "not an integer")
}
/// A String whose strict Rational parse vanishes into a Float +-0.0 (exponent far below the Fixnum range).
fn zero_float_str(c: &mut Ctx, v: Value) -> Option<f64> {
    if !is_string(v) { return None; }
    let b = c.str_bytes(v).to_vec();
    match parse_rational(c, &b, true, false) { Ok(Some(r)) if is_float(r) && float_val(r) == 0.0 => Some(float_val(r)), _ => None }
}
pub fn convert_rational(c: &mut Ctx, a1: Value, a2: Option<Value>, raise: bool) -> RV {
    if a1 == NIL || a2 == Some(NIL) { if !raise { return Ok(NIL); } return type_err(c, "can't convert nil into Rational"); }
    // 0 a1, 1 a2 (as given), 2 a2 converted, 3 the numerator
    c.park(4, |c, p| {
        p.set(0, a1);
        if let Some(v) = a2 { p.set(1, v); }
        // Rational(x, "1e-99999..."): the denominator is a Float 0.0 and the quotient is a Float division
        if let Some(f2) = a2.and_then(|v| zero_float_str(c, v)) {
            if let Some(f1) = zero_float_str(c, p.get(0)) { let n = c.float_new(f1); p.set(0, n); }
            else { let Some(x) = conv_arg(c, p.get(0), raise)? else { return Ok(NIL) }; p.set(0, x); }
            let d = c.float_new(f2);
            return funcall(c, p.get(0), s::div, &[d], std::ptr::null());
        }
        let Some(x) = conv_arg(c, p.get(0), raise)? else { return Ok(NIL) };
        p.set(0, x);
        if a2.is_some() { match conv_arg(c, p.get(1), raise)? { Some(x) => p.set(2, x), None => return Ok(NIL) } }
        if is_rational(c, p.get(0)) && (a2.is_none() || exact_one(c, p.get(2))) { return Ok(p.get(0)); }
        if a2.is_none() {
            if is_integer(p.get(0)) { return Ok(rat_raw(c, p.get(0), Value::fix(1))); }
            if !raise {
                if !respond_to(c, p.get(0), intern(b"to_r"), true) { return Ok(NIL); }
                return match funcall(c, p.get(0), intern(b"to_r"), &[], std::ptr::null()) { Ok(r) if is_rational(c, r) => Ok(r), Ok(_) => Ok(NIL), Err(_) => { c.esc = EscKind::None; Ok(NIL) } };
            }
            if p.get(0).is_heap() && respond_to(c, p.get(0), intern(b"to_r"), true) {
                let r = funcall(c, p.get(0), intern(b"to_r"), &[], std::ptr::null())?;
                if is_rational(c, r) { return Ok(r); }
                let cn = class_name_for_err(c, p.get(0));
                return type_err(c, format!("can't convert {} into Rational ({}#to_r gives {})", cn, cn, class_name_for_err(c, r)));
            }
            return type_err(c, format!("can't convert {} into Rational", class_name_for_err(c, p.get(0))));
        }
        let kn = c.vm().c_numeric.get();
        if is_kind_of(c, p.get(0), kn) && is_kind_of(c, p.get(2), kn) && (!is_integer(p.get(0)) || !is_integer(p.get(2))) {
            let x = if is_integer(p.get(0)) { rat_raw(c, p.get(0), Value::fix(1)) } else { p.get(0) };
            return funcall(c, x, s::div, &[p.get(2)], std::ptr::null());
        }
        let r: RV = (|| { let n = int_value(c, p.get(0))?; p.set(3, n); let d = int_value(c, p.get(2))?; rat_new_checked(c, p.get(3), d) })();
        match r { Err(e) => { if !raise && c.esc == EscKind::Raise { c.esc = EscKind::None; return Ok(NIL); } Err(e) } ok => ok }
    })
}
/// Split off a trailing `exception:` keyword.
pub fn kw_exception(c: &mut Ctx, a: &[Value]) -> Result<(usize, bool), Esc> {
    if let Some(h) = kw_arg(c, a) {
        let unknown = c.park(1, |c, p| {
            p.set(0, h);
            let (key, mut unknown, mut i) = (sym_value("exception"), vec![], 0);
            while let Some((k, _)) = c.hash_entry_at(p.get(0), i) {
                i += 1;
                if k != UNDEF && k != key { unknown.push(inspect_str(c, k)?); }
            }
            Ok::<_, Esc>(unknown)
        })?;
        if !unknown.is_empty() { return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", "))); }
        if let Some(v) = crate::hash::hash_get_opt(c, h, sym_value("exception"))? {
            if v != TRUE && v != FALSE { let ins = inspect_str(c, v)?; return arg_err(c, format!("expected true or false as exception: {}", ins)); }
            return Ok((a.len() - 1, v == TRUE));
        }
        return Ok((a.len() - 1, true));
    }
    Ok((a.len(), true))
}
cfa!(k_rational, |c, a, blk| {
    let (n, raise) = kw_exception(c, &a.vals(c))?;
    let a = a.first_n(n);
    a.check_argc(c, 1, 2)?;
    convert_rational(c, a.arg(0).v(c), a.get(1).map(|x| x.v(c)), raise)
});

cfa!(int_to_r, |c, a, blk| Ok(rat_raw(c, a.recv().v(c), Value::fix(1))));
cfa!(int_rationalize, |c, a, blk| { a.check_argc(c, 0, 1)?; Ok(rat_raw(c, a.recv().v(c), Value::fix(1))) });
cfa!(nil_to_r, |c, a, blk| Ok(rat_raw(c, Value::fix(0), Value::fix(1))));
cfa!(nil_rationalize, |c, a, blk| { a.check_argc(c, 0, 1)?; Ok(rat_raw(c, Value::fix(0), Value::fix(1))) });

/// Boot: defines Rational (returned) and the conversions on the other classes.
pub fn init(c: &mut Ctx) -> Value {
    let vmr = c.vm();
    let k = define_class(c, "Rational", vmr.c_numeric.get());
    class_set_alloc(c, k, AllocKind::None);
    let sk = singleton_class(c, k);
    define_method_me(c, sk, s::new, new_me(s::new, sk, VISI_PUBLIC, MKind::Undef));
    let d = |c: &mut Ctx, nm: &str, f: CFunc, ar: i32| define_cfunc(c, k, nm, f, ar);
    d(c, "+", rat_plus, 1); d(c, "-", rat_minus, 1); d(c, "*", rat_mul, 1); d(c, "/", rat_div, 1); d(c, "quo", rat_div, 1);
    d(c, "fdiv", rat_fdiv, 1); d(c, "**", rat_pow, 1); d(c, "-@", rat_uminus, 0); d(c, "abs", rat_abs, 0); d(c, "magnitude", rat_abs, 0);
    d(c, "<=>", rat_cmp, 1); d(c, "==", rat_eq, 1);
    d(c, "coerce", rat_coerce, 1);
    d(c, "floor", rat_floor, -1); d(c, "ceil", rat_ceil, -1); d(c, "truncate", rat_truncate, -1); d(c, "round", rat_round, -1);
    d(c, "to_s", rat_to_s, 0); d(c, "inspect", rat_inspect, 0); d(c, "to_f", rat_to_f_m, 0); d(c, "to_i", rat_to_i, 0); d(c, "to_r", rat_to_r, 0);
    d(c, "numerator", rat_num, 0); d(c, "denominator", rat_den, 0); d(c, "positive?", rat_pos_p, 0);
    d(c, "negative?", rat_neg_p, 0); d(c, "hash", rat_hash, 0); d(c, "rationalize", rat_rationalize, -1);
    define_private_cfunc(c, k, "marshal_dump", |c, s, _a, _b| { let (n, d) = rat_parts(c, s.get()); Ok(c.ary_new_from(&[n, d])) }, 0);
    define_cfunc(c, vmr.c_float.get(), "to_r", flo_to_r, 0);
    define_cfunc(c, vmr.c_float.get(), "rationalize", flo_rationalize, -1);
    define_cfunc(c, vmr.c_float.get(), "numerator", flo_numerator, 0);
    define_cfunc(c, vmr.c_float.get(), "denominator", flo_denominator, 0);
    define_cfunc(c, vmr.c_integer.get(), "to_r", int_to_r, 0);
    define_cfunc(c, vmr.c_integer.get(), "rationalize", int_rationalize, -1);
    define_cfunc(c, vmr.c_nil.get(), "to_r", nil_to_r, 0);
    define_cfunc(c, vmr.c_nil.get(), "rationalize", nil_rationalize, -1);
    define_cfunc(c, vmr.c_string.get(), "to_r", str_to_r, 0);
    define_module_function(c, vmr.m_kernel.get(), "Rational", k_rational, -1);
    k
}
