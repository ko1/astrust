// Numeric / Integer / Float, on the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::array::*;
use crate::args::Rooted;
use crate::bignum::*;
use crate::builtins::kernel::*;
use crate::numeric::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;
use crate::cfa;

pub fn f64_to_int(c: &mut Ctx, f: f64) -> Value {
    let t = f.trunc();
    if t.abs() < 4.0e18 { c.int_from_i64(t as i64) } else { c.big_to_value(BigInt::from_f64(t)) }
}

/// Integer-like argument to i64 (to_int conversion; Float truncated).
pub fn num_to_long(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    if v.is_fixnum() { return Ok(v.as_fix()); }
    if is_bignum(v) { return match c.big(v).to_i64() { Some(i) => Ok(i), None => err(c, c.vm().c_range_error.get(), format!("bignum too big to convert into 'long'")) }; }
    if is_float(v) {
        let f = float_val(v);
        // rb_num2long: NaN and Inf are out of range too (RangeError, not FloatDomainError)
        if f.is_nan() || f.is_infinite() { let s = if f.is_nan() { "NaN" } else if f < 0.0 { "-Inf" } else { "Inf" }; return err(c, c.vm().c_range_error.get(), format!("float {} out of range of integer", s)); }
        // FIXABLE range of rb_num2long: -2**63 <= f < 2**63
        if !(f >= -9223372036854775808.0 && f < 9223372036854775808.0) { return err(c, c.vm().c_range_error.get(), format!("float {} out of range of integer", crate::builtins::sprintf::fmt_g10(f))); }
        return Ok(f as i64);
    }
    if v == NIL { return type_err(c, "no implicit conversion of nil into Integer"); }
    // v parked: to_int may collect, and the messages name v
    c.park(1, |c, p| {
        p.set(0, v);
        if let Some(r) = if v.is_heap() { crate::string::check_funcall(c, p.get(0), s::to_int)? } else { None } {
            if r.is_fixnum() { return Ok(r.as_fix()); }
            if is_bignum(r) { return num_to_long(c, r); }
            let cls = class_name_for_err(c, p.get(0));
            return type_err(c, format!("can't convert {} into Integer ({}#to_int gives {})", cls, cls, class_name_for_err(c, r)));
        }
        type_err(c, format!("no implicit conversion of {} into Integer", class_name_for_err(c, p.get(0))))
    })
}

/// rb_to_int: an Integer as is, else #to_int, which must give an Integer.
pub fn rb_to_int(c: &mut Ctx, v: Value) -> RV {
    if is_integer(v) { return Ok(v); }
    if is_float(v) { let f = float_val(v); check_finite(c, f)?; return Ok(f64_to_int(c, f)); }
    // v parked: to_int may collect, and the messages name v
    c.park(1, |c, p| {
        p.set(0, v);
        if let Some(r) = if v.is_heap() { crate::string::check_funcall(c, p.get(0), s::to_int)? } else { None } {
            if is_integer(r) { return Ok(r); }
            let cls = class_name_for_err(c, p.get(0));
            return type_err(c, format!("can't convert {} into Integer ({}#to_int gives {})", cls, cls, class_name_for_err(c, r)));
        }
        type_err(c, format!("no implicit conversion of {} into Integer", class_name_for_err(c, p.get(0))))
    })
}
/// NUM2INT: an `int` argument (ndigits).
pub fn num_to_int32(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    let n = num_to_long(c, v)?;
    if n < i32::MIN as i64 || n > i32::MAX as i64 { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'int'", n, if n < 0 { "small" } else { "big" })); }
    Ok(n)
}

/// rb_must_asciicompat for a String about to be parsed as a number
#[inline]
pub fn must_ascii_compat(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    let e = c.str_enc(v);
    if e <= ENC_ASCII { return Ok(()); }   // UTF-8 / BINARY / US-ASCII
    if !crate::builtins::encoding::ascii_compat(e) { return err(c, c.vm().c_compat_error.get(), format!("ASCII incompatible encoding: {}", crate::builtins::encoding::enc_name(e))); }
    Ok(())
}
#[cold]
#[inline(never)]
fn float_domain(c: &mut Ctx, f: f64) -> RV { err(c, c.vm().c_float_domain_error.get(), crate::numeric::float_to_s(f)) }
pub fn to_integer(c: &mut Ctx, v: Value) -> RV {
    if is_integer(v) { return Ok(v); }
    if is_float(v) { let f = float_val(v); if !f.is_finite() { return float_domain(c, f); } return Ok(f64_to_int(c, f)); }
    if v.is_heap() {
        return c.park(1, |c, p| {
            p.set(0, v);
            if respond_to(c, p.get(0), s::to_int, true) {
                let r = funcall(c, p.get(0), s::to_int, &[], std::ptr::null())?;
                if is_integer(r) { return Ok(r); }
            }
            type_err(c, format!("no implicit conversion of {} into Integer", class_name_for_err(c, p.get(0))))
        });
    }
    type_err(c, format!("no implicit conversion of {} into Integer", class_name_for_err(c, v)))
}

/// rb_num2dbl.
pub fn num2dbl(c: &mut Ctx, v: Value) -> Result<f64, Esc> {
    if v.is_fixnum() { return Ok(v.as_fix() as f64); }
    if is_float(v) { return Ok(float_val(v)); }
    if is_bignum(v) { return Ok(c.big(v).to_f64()); }
    if v == NIL || v == TRUE || v == FALSE { return type_err(c, format!("no implicit conversion to float from {}", class_name_for_err(c, v))); }
    if is_string(v) { return type_err(c, "no implicit conversion of String into Float"); }   // master (4.0: "... to float from string")
    // v parked: respond_to / to_f may collect, and the messages name v
    c.park(1, |c, p| {
        p.set(0, v);
        if respond_to(c, p.get(0), s::to_f, true) {
            let r = funcall(c, p.get(0), s::to_f, &[], std::ptr::null())?;
            if is_float(r) { return Ok(float_val(r)); }
            let k = class_name_for_err(c, p.get(0));
            return type_err(c, format!("can't convert {} into Float ({}#to_f gives {})", k, k, class_name_for_err(c, r)));
        }
        type_err(c, format!("can't convert {} into Float", class_name_for_err(c, p.get(0))))
    })
}
pub fn to_f(c: &mut Ctx, v: Value) -> Result<f64, Esc> {
    if let Some(f) = c.num_to_f64(v) { return Ok(f); }
    if v == NIL { return type_err(c, "can't convert nil into Float"); }
    if v.is_heap() {
        return c.park(1, |c, p| {
            p.set(0, v);
            if respond_to(c, p.get(0), s::to_f, true) && !is_string(p.get(0)) {
                let r = funcall(c, p.get(0), s::to_f, &[], std::ptr::null())?;
                if let Some(f) = c.num_to_f64(r) { return Ok(f); }
            }
            type_err(c, format!("can't convert {} into Float", class_name_for_err(c, p.get(0))))
        });
    }
    type_err(c, format!("can't convert {} into Float", class_name_for_err(c, v)))
}

fn coerce_fail<T>(c: &mut Ctx, a: Value, b: Value, cmp: bool) -> Result<T, Esc> {
    // b parked (a Float is a heap object): every String below may collect
    c.park(1, |c, p| {
        p.set(0, b);
        let apath = class_path(c, real_class_of(c, a));
        let b = p.get(0);
        let bdesc = if b == NIL || b == TRUE || b == FALSE { class_name_for_err(c, b) } else if is_float(b) || b.is_fixnum() || b.is_sym() { inspect_str(c, b)? } else { class_path(c, real_class_of(c, b)) };
        // rb_cmperr: special constants and Floats by inspect, others by class
        if cmp { let b = p.get(0); let bs = if !b.is_heap() || is_float(b) { inspect_str(c, b).unwrap_or(bdesc) } else { class_path(c, real_class_of(c, b)) }; return arg_err(c, format!("comparison of {} with {} failed: coercion was not possible", apath, bs)); }
        type_err(c, format!("{} can't be coerced into {}", bdesc, apath))
    })
}

/// a op b via b.coerce(a)
pub fn coerce_bin(c: &mut Ctx, a: Value, b: Value, op: Sym, cmp: bool) -> RV {
    if b.is_heap() {
        return c.park(2, |c, p| {
            p.set(0, a); p.set(1, b);
            if respond_to(c, p.get(1), s::coerce, true) && !is_string(p.get(1)) {
                let r = funcall(c, p.get(1), s::coerce, &[p.get(0)], std::ptr::null())?;
                if cmp && r == NIL { return coerce_fail(c, p.get(0), p.get(1), true); }
                if !is_array(r) || c.ary_len(r) != 2 { return type_err(c, "coerce must return [x, y]"); }
                let x = c.ary_get(r, 0); let y = c.ary_get(r, 1);
                return funcall(c, x, op, &[y], std::ptr::null());
            }
            coerce_fail(c, p.get(0), p.get(1), cmp)
        });
    }
    coerce_fail(c, a, b, cmp)
}

#[derive(Clone, Copy, PartialEq)]
enum Op { Add, Sub, Mul, Div, Mod, Pow }

fn int_arith(c: &mut Ctx, a: Value, b: Value, op: Op) -> RV {
    if a.is_fixnum() && b.is_fixnum() {
        let (x, y) = (a.as_fix() as i128, b.as_fix() as i128);
        let r = match op {
            Op::Add => x + y, Op::Sub => x - y, Op::Mul => x * y,
            Op::Div => { if y == 0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); } let q = x / y; if (x % y != 0) && ((x < 0) != (y < 0)) { q - 1 } else { q } }
            Op::Mod => { if y == 0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); } let m = x % y; if m != 0 && ((m < 0) != (y < 0)) { m + y } else { m } }
            Op::Pow => return int_pow(c, a, b),
        };
        return Ok(c.int_from_i128(r));
    }
    if op == Op::Mul {
        // Bignum * one-limb Integer (either order)
        let (big, small) = if is_bignum(a) && b.is_fixnum() { (a, b.as_fix()) } else if a.is_fixnum() && is_bignum(b) { (b, a.as_fix()) } else { (NIL, 0) };
        if big != NIL && small != 0 && small.unsigned_abs() <= u32::MAX as u64 {
            return Ok(c.big_to_value(c.big(big).mul_small(small.unsigned_abs() as u32, small < 0)));
        }
    }
    if is_integer(b) {
        let (x, y) = (c.to_big(a), c.to_big(b));
        return Ok(match op {
            Op::Add => c.big_to_value(x.add(&y)), Op::Sub => c.big_to_value(x.sub(&y)), Op::Mul => c.big_to_value(x.mul(&y)),
            Op::Div => { if y.is_zero() { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); } c.big_to_value(x.divmod(&y).0) }
            Op::Mod => { if y.is_zero() { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); } c.big_to_value(x.divmod(&y).1) }
            Op::Pow => return int_pow(c, a, b),
        });
    }
    if is_float(b) {
        if op == Op::Pow { return int_pow(c, a, b); }
        let x = c.num_to_f64(a).unwrap(); let y = float_val(b);
        if op == Op::Mod && y == 0.0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
        return Ok(c.float_new(match op { Op::Add => x + y, Op::Sub => x - y, Op::Mul => x * y, Op::Div => x / y, Op::Mod => fmod_ruby(x, y), Op::Pow => unreachable!() }));
    }
    // fix_plus / fix_mul compute Complex op Fixnum directly (keeps exact parts)
    if a.is_fixnum() && (op == Op::Add || op == Op::Mul) && crate::builtins::complex::is_complex(c, b) {
        return funcall(c, b, if op == Op::Add { s::plus } else { s::mul }, &[a], std::ptr::null());
    }
    let sym = match op { Op::Add => s::plus, Op::Sub => s::minus, Op::Mul => s::mul, Op::Div => s::div, Op::Mod => s::modulo, Op::Pow => s::pow };
    coerce_bin(c, a, b, sym, false)
}

pub fn fmod_ruby(x: f64, y: f64) -> f64 {
    if y.is_infinite() && x.is_finite() { if x == 0.0 || (x > 0.0) == (y > 0.0) { return x; } return y; }
    let m = x % y;
    if m != 0.0 && ((m < 0.0) != (y < 0.0)) { m + y } else { m }
}

fn int_pow(c: &mut Ctx, a: Value, b: Value) -> RV {
    if is_float(b) {
        let x = c.num_to_f64(a).unwrap(); let y = float_val(b);
        if y == 0.0 { return Ok(c.float_new(1.0)); }
        if x < 0.0 && y != y.round() { return Ok(crate::builtins::complex::polar_pi(c, (-x).powf(y), y)); }
        return Ok(c.float_new(x.powf(y)));
    }
    if !is_integer(b) { return coerce_bin(c, a, b, s::pow, false); }
    let e = c.to_big(b);
    if e.neg && (a == Value::fix(1) || a == Value::fix(-1)) { return Ok(Value::fix(if a == Value::fix(-1) && e.is_odd() { -1 } else { 1 })); }
    if e.neg {
        if let Some(_) = const_get_at(c, c.vm().c_object.get(), intern(b"Rational")) {
            return c.park(2, |c, p| {
                p.set(0, a); p.set(1, b);
                let r = funcall(c, c.vm().main_obj.get(), intern(b"Rational"), &[p.get(0), Value::fix(1)], std::ptr::null())?;
                funcall(c, r, s::pow, &[p.get(1)], std::ptr::null())
            });
        }
        return Ok(c.float_new(c.num_to_f64(a).unwrap().powf(c.num_to_f64(b).unwrap())));
    }
    let x = c.to_big(a);
    if x.mag.len() <= 1 && x.mag.first().copied().unwrap_or(0) <= 1 {
        if x.is_zero() { return Ok(Value::fix(if e.is_zero() { 1 } else { 0 })); }
        if !x.neg { return Ok(Value::fix(1)); }
        return Ok(Value::fix(if e.is_odd() { -1 } else { 1 }));
    }
    let ei = match e.to_i64() { Some(i) => i as u64, None => { return arg_err(c, "exponent is too large"); } };
    if (x.bit_length() as u64).saturating_mul(ei) > 1u64 << 34 {
        return arg_err(c, "exponent is too large");
    }
    if a.is_fixnum() {
        if let Ok(ei32) = u32::try_from(ei) { if let Some(r) = a.as_fix().checked_pow(ei32) { return Ok(c.int_from_i64(r)); } }
    }
    Ok(c.big_to_value(x.pow(ei)))
}

fn int_cmp_val(c: &mut Ctx, a: Value, b: Value) -> Result<Option<std::cmp::Ordering>, Esc> {
    if a.is_fixnum() && b.is_fixnum() { return Ok(Some(a.as_fix().cmp(&b.as_fix()))); }
    if is_integer(b) { return Ok(Some(c.to_big(a).cmp(&c.to_big(b)))); }
    if is_float(b) {
        let y = float_val(b);
        if y.is_nan() { return Ok(None); }
        if y.is_infinite() { return Ok(Some(if y > 0.0 { std::cmp::Ordering::Less } else { std::cmp::Ordering::Greater })); }
        let x = c.num_to_f64(a).unwrap();
        if x != y { return Ok(x.partial_cmp(&y)); }
        // exact comparison for big values
        return Ok(Some(c.to_big(a).cmp(&BigInt::from_f64(y)).then_with(|| if y.fract() > 0.0 { std::cmp::Ordering::Less } else if y.fract() < 0.0 { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal })));
    }
    let _ = c;
    Ok(None)
}

cfa!(int_plus, |c, a, blk| int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Add));
cfa!(int_minus, |c, a, blk| int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Sub));
cfa!(int_mul, |c, a, blk| int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Mul));
cfa!(int_div, |c, a, blk| int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Div));
cfa!(int_mod, |c, a, blk| int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Mod));
cfa!(int_pow_m, |c, a, blk| { a.check_argc(c, 1, 2)?;
    if a.len() == 2 {
        // modular exponentiation
        if !is_integer(a.arg(0).v(c)) { return type_err(c, "Integer#pow() 2nd argument not allowed unless a 1st argument is integer"); }
        let mut e = c.to_big(a.arg(0).v(c));
        if e.neg { return err(c, c.vm().c_range_error.get(), "Integer#pow() 1st argument cannot be negative when 2nd argument specified"); }
        if !is_integer(a.arg(1).v(c)) { return type_err(c, "Integer#pow() 2nd argument not allowed unless all arguments are integers"); }
        let m = c.to_big(a.arg(1).v(c));
        // bignum.c: 0**x is 0 (x != 0) before the modulus is looked at
        if a.recv().v(c) == Value::fix(0) && !e.is_zero() { return Ok(Value::fix(0)); }
        if m.is_zero() { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
        let mut base = c.to_big(a.recv().v(c)).divmod(&m).1;
        let mut r = BigInt::from_i64(1).divmod(&m).1;
        while !e.is_zero() {
            if e.is_odd() { r = r.mul(&base).divmod(&m).1; }
            e = e.shr(1);
            base = base.mul(&base).divmod(&m).1;
        }
        return Ok(c.big_to_value(r));
    }
    int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Pow)
});
cfa!(#[inline] int_uminus, |c, a, blk| Ok(if a.recv().v(c).is_fixnum() { c.int_from_i128(-(a.recv().v(c).as_fix() as i128)) } else { c.big_to_value(c.big(a.recv().v(c)).neg()) }));
cfa!(int_not, |c, a, blk| Ok(if a.recv().v(c).is_fixnum() { Value::fix(!a.recv().v(c).as_fix()) } else { c.big_to_value(c.big(a.recv().v(c)).not()) }));
fn int_bitop(c: &mut Ctx, a: Value, b: Value, op: u8) -> RV {
    if a.is_fixnum() && b.is_fixnum() {
        let (x, y) = (a.as_fix(), b.as_fix());
        return Ok(Value::fix(match op { b'&' => x & y, b'|' => x | y, _ => x ^ y }));
    }
    if is_integer(b) { return Ok(c.big_to_value(c.to_big(a).bitop(&c.to_big(b), op))); }
    let sym = match op { b'&' => s::and, b'|' => s::or, _ => s::xor };
    if b.is_heap() {
        return c.park(2, |c, p| {
            p.set(0, a); p.set(1, b);
            if respond_to(c, p.get(1), s::coerce, true) && !is_string(p.get(1)) {
                let r = funcall(c, p.get(1), s::coerce, &[p.get(0)], std::ptr::null())?;
                if !is_array(r) || c.ary_len(r) != 2 { return type_err(c, "coerce must return [x, y]"); }
                let (x, y) = (c.ary_get(r, 0), c.ary_get(r, 1));
                if is_integer(x) && is_integer(y) { return int_bitop(c, x, y, op); }
                if !is_integer(y) { return coerce_fail(c, p.get(0), y, false); }
                return funcall(c, x, sym, &[y], std::ptr::null());
            }
            coerce_fail(c, p.get(0), p.get(1), false)
        });
    }
    coerce_fail(c, a, b, false)
}
cfa!(int_and, |c, a, blk| int_bitop(c, a.recv().v(c), a.arg(0).v(c), b'&'));
cfa!(int_or, |c, a, blk| int_bitop(c, a.recv().v(c), a.arg(0).v(c), b'|'));
cfa!(int_xor, |c, a, blk| int_bitop(c, a.recv().v(c), a.arg(0).v(c), b'^'));
fn int_shift(c: &mut Ctx, a: Value, n: i64) -> RV {
    if n >= 0 {
        if a.is_fixnum() && n < 62 {
            let x = a.as_fix() as i128;
            return Ok(c.int_from_i128(x << n));
        }
        if a == Value::fix(0) { return Ok(a); }
        // CRuby allocates the result; only a size malloc refuses is NoMemoryError (no fixed cap)
        let words = (n as u64 / 32 + 4) as usize;
        if Vec::<u32>::new().try_reserve_exact(words).is_err() { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
        Ok(c.big_to_value(c.to_big(a).shl(n as usize)))
    } else {
        let m = (-n) as u64;
        if a.is_fixnum() { return Ok(Value::fix(if m >= 63 { if a.as_fix() < 0 { -1 } else { 0 } } else { a.as_fix() >> m })); }
        Ok(c.big_to_value(c.to_big(a).shr(m.min(1 << 30) as usize)))
    }
}
// a Bignum width: right gives 0 / -1, left of 0 gives 0, any other left cannot be represented
fn int_shift_big(c: &mut Ctx, a: Value, w: Value, left: bool) -> RV {
    let right = left == c.big(w).neg;
    let neg = if a.is_fixnum() { a.as_fix() < 0 } else { c.to_big(a).neg };
    if right { return Ok(Value::fix(if neg { -1 } else { 0 })); }
    if a == Value::fix(0) { return Ok(a); }
    // bignum.c big_shift2/3: RangeError only when the 64-bit digit count overflows; otherwise the allocation fails
    let bits = c.big(w).bit_length();
    let xn = if a.is_fixnum() { 1 } else { (c.big(a).bit_length() as u128 + 63) / 64 };
    let y = c.big(w).mag.iter().take(4).rev().fold(0u128, |acc, &d| (acc << 32) | d as u128);
    if bits >= 68 || (y >> 6) + xn >= 1u128 << 60 { return err(c, c.vm().c_range_error.get(), "shift width too big"); }
    err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory")
}
fn shift_by_i(c: &mut Ctx, s: Value, w: Value, left: bool) -> RV {
    if is_bignum(w) { return int_shift_big(c, s, w, left); }
    int_shift(c, s, if left { w.as_fix() } else { -w.as_fix() })
}
fn shift_by(c: &mut Ctx, s: Value, w: Value, left: bool) -> RV {
    if w.is_fixnum() { return shift_by_i(c, s, w, left); }
    // rb_to_int may collect: the receiver is parked
    c.park(1, |c, p| { p.set(0, s); let w = rb_to_int(c, w)?; shift_by_i(c, p.get(0), w, left) })
}
cfa!(int_lshift, |c, a, blk| shift_by(c, a.recv().v(c), a.arg(0).v(c), true));
cfa!(int_rshift, |c, a, blk| shift_by(c, a.recv().v(c), a.arg(0).v(c), false));
/// generate_mask: (1 << len) - 1
fn gen_mask(c: &mut Ctx, len: Value) -> RV { let one = shift_by(c, Value::fix(1), len, true)?; int_arith(c, one, Value::fix(1), Op::Sub) }
/// int_aref2 / rb_big_aref2
fn int_aref2(c: &mut Ctx, num: Value, beg: Value, len: Value) -> RV {
    // 0 num, 1 beg / bv, 2 len / lv, 3 the shifted one
    c.park(4, |c, p| {
        p.set(0, num); p.set(1, beg); p.set(2, len);
        if !is_bignum(num) {
            let sh = shift_by(c, p.get(0), p.get(1), false)?;
            p.set(3, sh);
            let m = gen_mask(c, p.get(2))?;
            return int_bitop(c, p.get(3), m, b'&');
        }
        let bv = rb_to_int(c, p.get(1))?;
        p.set(1, bv);
        let lv = rb_to_int(c, p.get(2))?;
        p.set(2, lv);
        for v in [p.get(1), p.get(2)] { if is_bignum(v) && c.big(v).to_i64().is_none() { return err(c, c.vm().c_range_error.get(), "bignum too big to convert into 'long long'"); } }
        let (b, l) = (num_to_long(c, p.get(1))?, num_to_long(c, p.get(2))?);
        let Some(end) = b.checked_add(l) else { return err(c, c.vm().c_range_error.get(), "bignum too big to convert into 'long long'") };
        if l < 0 { return shift_by(c, p.get(0), p.get(1), false); }
        if l == 0 || end <= 0 { return Ok(Value::fix(0)); }
        let sh = shift_by(c, p.get(0), p.get(1), false)?;
        p.set(3, sh);
        // a positive one has no bits above its length
        let bits = if c.big(p.get(0)).neg { l } else { l.min((c.big(p.get(0)).bit_length() as i64 + 1).saturating_sub(b)) };
        let m = gen_mask(c, Value::fix(bits))?;
        int_bitop(c, p.get(3), m, b'&')
    })
}
/// rb_fix_aref / rb_big_aref: one bit
fn int_bit(c: &mut Ctx, s: Value, idx: Value) -> RV {
    // an immediate never moves: a Fixnum idx is already an Integer, a Fixnum receiver is re-made from its bits
    if idx.is_fixnum() { return int_bit_i(c, s, idx); }
    if s.is_fixnum() { let sv = s.as_fix(); let idx = rb_to_int(c, idx)?; return int_bit_i(c, Value::fix(sv), idx); }
    // rb_to_int may collect: the receiver is parked
    c.park(1, |c, p| { p.set(0, s); let idx = rb_to_int(c, idx)?; int_bit_i(c, p.get(0), idx) })
}
fn int_bit_i(c: &Ctx, s: Value, idx: Value) -> RV {
    let sneg = if s.is_fixnum() { s.as_fix() < 0 } else { c.big(s).neg };
    if is_bignum(idx) { return Ok(Value::fix(if !c.big(idx).neg && sneg { 1 } else { 0 })); }
    let i = idx.as_fix();
    if i < 0 { return Ok(Value::fix(0)); }
    if s.is_fixnum() { return Ok(Value::fix(if i >= 63 { sneg as i64 } else { (s.as_fix() >> i) & 1 })); }
    Ok(Value::fix(c.big(s).bit(i as usize) as i64))
}
cfa!(int_aref, |c, a, blk| {
    a.check_argc(c, 1, 2)?;
    if a.len() == 2 { return int_aref2(c, a.recv().v(c), a.arg(0).v(c), a.arg(1).v(c)); }
    if a.arg(0).v(c).is_fixnum() { return int_bit(c, a.recv().v(c), a.arg(0).v(c)); }
    if !is_range(a.arg(0).v(c)) { return int_bit(c, a.recv().v(c), a.arg(0).v(c)); }
    let (b, e, x) = c.range_parts(a.arg(0).v(c));
    if b == NIL {
        if neg_int_p(c, e)? { return Ok(Value::fix(0)); }
        let e = c.range_parts(a.arg(0).v(c)).1;
        let e = if x { e } else { funcall(c, e, s::plus, &[Value::fix(1)], std::ptr::null())? };
        let m = gen_mask(c, e)?;
        if int_bitop(c, a.recv().v(c), m, b'&')? == Value::fix(0) { return Ok(Value::fix(0)); }
        return arg_err(c, "The beginless range for Integer#[] results in infinity");
    }
    // compare_indexes: <=> (nil: incomparable)
    let cmp = if b.is_fixnum() && e.is_fixnum() { b.as_fix().cmp(&e.as_fix()) as i64 } else {
        let r = funcall(c, b, s::cmp, &[e], std::ptr::null())?;
        if r == NIL { i64::MAX } else { let (b, e, _) = c.range_parts(a.arg(0).v(c)); crate::builtins::array_methods::cmp_result(c, r, b, e)? }
    };
    let (b, e, _) = c.range_parts(a.arg(0).v(c));
    if e != NIL && cmp < 0 {
        let mut len = funcall(c, e, s::minus, &[b], std::ptr::null())?;
        if !x { len = funcall(c, len, s::plus, &[Value::fix(1)], std::ptr::null())?; }
        let b = c.range_parts(a.arg(0).v(c)).0;
        return int_aref2(c, a.recv().v(c), b, len);
    }
    if cmp == 0 { return if x { Ok(Value::fix(0)) } else { int_bit(c, a.recv().v(c), b) }; }
    shift_by(c, a.recv().v(c), b, false)
});
cfa!(int_eq, |c, a, blk| {
    {
        // one read of the roots for the stretch that cannot collect
        let (s, b) = (a.recv().read(c), a.arg(0).read(c));
        if s.v().is_fixnum() && b.v().is_fixnum() { return Ok(Value::bool(s.v() == b.v())); }
        if is_integer(b.v()) { return Ok(Value::bool(c.to_big(s.v()) == c.to_big(b.v()))); }
    }
    if is_float(a.arg(0).v(c)) { return Ok(Value::bool(int_cmp_val(c, a.recv().v(c), a.arg(0).v(c))? == Some(std::cmp::Ordering::Equal))); }
    let r = funcall(c, a.arg(0).v(c), s::eq, &[a.recv().v(c)], std::ptr::null())?;
    Ok(Value::bool(r.truthy()))
});
cfa!(int_eql, |c, a, blk| {
    // num_eql: rb_equal for fixnums, which calls a redefined Integer#==
    if a.recv().v(c).is_fixnum() && a.arg(0).v(c).is_fixnum() && a.recv().v(c) != a.arg(0).v(c) && crate::rt::redef(crate::rt::R_INT_EQ) { return Ok(Value::bool(funcall(c, a.recv().v(c), s::eq, &[a.arg(0).v(c)], std::ptr::null())?.truthy())); }
    Ok(Value::bool(is_integer(a.arg(0).v(c)) && c.to_big(a.recv().v(c)) == c.to_big(a.arg(0).v(c))))
});
cfa!(int_cmp, |c, a, blk| {
    match int_cmp_val(c, a.recv().v(c), a.arg(0).v(c))? {
        Some(o) => Ok(Value::fix(o as i64)),
        None => {
            if a.arg(0).v(c).is_heap() && !is_string(a.arg(0).v(c)) {
                // do_coerce(err = false): rb_check_funcall; nil is nil, an exception goes through
                let Some(r) = crate::string::check_funcall_args(c, a.arg(0).v(c), s::coerce, &[a.recv().v(c)])? else { return Ok(NIL) };
                if r == NIL { return Ok(NIL); }
                if !is_array(r) || c.ary_len(r) != 2 { return type_err(c, "coerce must return [x, y]"); }
                let x = c.ary_get(r, 0); return funcall(c, x, s::cmp, &[c.ary_get(r, 1)], std::ptr::null());
            }
            Ok(NIL)
        }
    }
});
fn int_rel(c: &mut Ctx, s: Value, b: Value, f: fn(std::cmp::Ordering) -> bool, op: Sym) -> RV {
    match int_cmp_val(c, s, b)? {
        Some(o) => Ok(Value::bool(f(o))),
        None => if is_float(b) { Ok(FALSE) } else { coerce_bin(c, s, b, op, true) },
    }
}
cfa!(int_lt, |c, a, blk| int_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_lt(), s::lt));
cfa!(int_le, |c, a, blk| int_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_le(), s::le));
cfa!(int_gt, |c, a, blk| int_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_gt(), s::gt));
cfa!(int_ge, |c, a, blk| int_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_ge(), s::ge));
cfa!(#[inline] int_abs, |c, a, blk| Ok(if a.recv().v(c).is_fixnum() { c.int_from_i64(a.recv().v(c).as_fix().abs()) } else { c.big_to_value(c.big(a.recv().v(c)).abs()) }));
cfa!(int_to_s, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let base = if a.is_empty() { 10 } else { num_to_int32(c, a.arg(0).v(c))? };
    if !(2..=36).contains(&base) { return arg_err(c, format!("invalid radix {}", base)); }
    let st = if a.recv().v(c).is_fixnum() && base == 10 { a.recv().v(c).as_fix().to_string() } else { c.to_big(a.recv().v(c)).to_string_radix(base as u32) };
    let v = c.str_new(st.as_bytes());
    c.rstring_mut(v).set_enc(ENC_ASCII);
    Ok(v)
});
cfa!(#[inline] int_to_f, |c, a, blk| Ok(c.float_new(c.num_to_f64(a.recv().v(c)).unwrap())));
cfa!(#[inline] int_to_i, |c, a, blk| Ok(a.recv().v(c)));
/// rb_enc_uint_chr: the character `cp` in `enc`; Err(true): "out of char range", Err(false): "invalid codepoint".
pub fn enc_chr(enc: u8, cp: u64) -> Result<Vec<u8>, bool> {
    use crate::builtins::encoding::{self as en, EK};
    if cp > u32::MAX as u64 { return Err(true); }
    let cp = cp as u32;
    let sur = (0xd800..0xe000).contains(&cp);
    // 4.0.10: a single-byte code_to_mbclen rejects > 0xff as an invalid code point
    if en::is_dummy(enc) || en::is_single_byte(enc) {
        if cp > 0xff || (en::kind(enc) == EK::Ascii && cp > 0x7f) { return Err(false); }
        return Ok(vec![cp as u8]);
    }
    match en::kind(enc) {
        // Onigmo's code_to_mbclen: 0xfffffffe / 0xffffffff are one (invalid) byte in UTF-8
        EK::Utf8 => if cp >= 0xffff_fffe || sur { Err(false) } else if cp > 0x10ffff { Err(true) } else { en::code_to_bytes(enc, cp).ok_or(false) },
        EK::U16LE | EK::U16BE => if cp > 0x10ffff || sur { Err(false) } else { en::code_to_bytes(enc, cp).ok_or(false) },
        EK::Cesu8 => if sur { Err(false) } else if cp > 0x10ffff { Err(true) } else { en::code_to_bytes(enc, cp).ok_or(false) },
        EK::U32LE | EK::U32BE => {
            if cp > 0x10ffff || sur { return Err(false); }
            Ok(if en::kind(enc) == EK::U32LE { cp.to_le_bytes().to_vec() } else { cp.to_be_bytes().to_vec() })
        }
        k => {
            let max: u32 = match k { EK::Gb18030 | EK::EucTw | EK::EmacsMule => u32::MAX, EK::EucJp(_) => 0xff_ffff, _ => 0xffff };
            if cp > max { return Err(true); }
            en::code_to_bytes(enc, cp).ok_or(false)
        }
    }
}
cfa!(int_chr, |c, a, blk| {
    if a.len() > 1 { return argc_err(c, a.len(), 0, 1); }
    let i = if a.recv().v(c).is_fixnum() { a.recv().v(c).as_fix() } else { -1 };
    let range = |c: &mut Ctx| -> RV { let n = if a.recv().v(c).is_fixnum() { a.recv().v(c).as_fix().to_string() } else { "bignum".into() }; err(c, c.vm().c_range_error.get(), format!("{} out of char range", n)) };
    if i < 0 { return range(c); }
    let enc = match a.get(0) {
        Some(e) => crate::builtins::encoding::to_enc(c, e.v(c))?,
        None if i < 0x100 => return Ok(c.str_new_enc(&[i as u8], if i < 128 { ENC_ASCII } else { ENC_BINARY })),
        None => match crate::builtins::encoding::default_internal() { Some(e) => e, None => return range(c) },
    };
    match enc_chr(enc, i as u64) {
        Ok(b) => Ok(c.str_new_enc(&b, enc)),
        Err(true) => range(c),
        Err(false) => err(c, c.vm().c_range_error.get(), format!("invalid codepoint 0x{:X} in {}", i, crate::builtins::encoding::enc_name(enc))),
    }
});
cfa!(int_ord, |c, a, blk| Ok(a.recv().v(c)));
/// The fixnum loop of Integer#times, yielding through `y` (inline_iter.rs: a baked site's block); None: not a fixnum.
#[inline(always)]
pub fn int_times_loop(c: &mut Ctx, s: Value, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> Option<RV> {
    if !s.is_fixnum() || crate::rt::redef(crate::rt::R_INT_LT | crate::rt::R_INT_SUCC) { return None; }
    let n = s.as_fix();
    let mut i = 0;
    while i < n { if let Err(e) = y(c, &[Value::fix(i)]) { return Some(Err(e)); } i += 1; }
    Some(Ok(Value::fix(n)))
}
/// The fixnum loops of Integer#upto / #downto (dir 1 / -1); None: not two fixnums.
#[inline(always)]
pub fn int_upto_loop(c: &mut Ctx, s: Value, e: Value, dir: i64, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> Option<RV> {
    if !s.is_fixnum() || !e.is_fixnum() || (dir > 0 && crate::rt::redef(crate::rt::R_INT_GT)) { return None; }   // master: Integer#upto is Ruby (`from > to`), the Fixnum downto stays C
    let s0 = s.as_fix(); let mut i = s0; let e = e.as_fix();
    while if dir > 0 { i <= e } else { i >= e } { if let Err(e) = y(c, &[Value::fix(i)]) { return Some(Err(e)); } i += dir; }
    Some(Ok(Value::fix(s0)))
}
cfa!(int_times, |c, a, blk| {
    let slf = a.recv();
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, slf.v(c), s::times, &[], NIL); }
    let mut bl = BlockLoop::new(c, blk, 1);
    if let Some(r) = int_times_loop(c, slf.v(c), &mut |c, y| bl.step(c, y)) { return r; }
    // the counter parked: it becomes a Bignum
    c.park(1, |c, p| {
        p.set(0, Value::fix(0));
        if crate::rt::redef(crate::rt::R_INT_LT | crate::rt::R_INT_SUCC) {
            // numeric.rb: `while i < self; yield i; i = i.succ; end`
            while funcall(c, p.get(0), s::lt, &[slf.v(c)], std::ptr::null())?.truthy() { yield1(c, blk, p.get(0))?; let n = funcall(c, p.get(0), s::succ, &[], std::ptr::null())?; p.set(0, n); }
            return Ok(slf.v(c));
        }
        loop {
            if int_cmp_val(c, p.get(0), slf.v(c))? != Some(std::cmp::Ordering::Less) { break; }
            yield1(c, blk, p.get(0))?;
            let n = int_arith(c, p.get(0), Value::fix(1), Op::Add)?;
            p.set(0, n);
        }
        Ok(slf.v(c))
    })
});
/// A Proc running `f(data, enumerator args)`: an Enumerator's size function.
pub fn size_proc(c: &mut Ctx, f: CBlockFn, data: Value) -> Value {
    let b = Block::cfunc(c, f, data);
    let k = c.vm().c_proc.get();
    let p = c.alloc(k, Body::Proc(Box::new(ProcData { blk: b, is_lambda: true, from_method: NIL })));
    c.proc_data_mut(p).blk.proc_val.set(p);
    p
}
/// ruby_num_interval_step_size
pub fn interval_step_size(c: &mut Ctx, from: Value, to: Value, step: Value, excl: bool) -> RV {
    if from.is_fixnum() && to.is_fixnum() && step.is_fixnum() {
        let mut d = step.as_fix() as i128;
        if d == 0 { return Ok(c.float_new(f64::INFINITY)); }
        let mut delta = to.as_fix() as i128 - from.as_fix() as i128;
        if d < 0 { d = -d; delta = -delta; }
        if excl { delta -= 1; }
        if delta < 0 { return Ok(Value::fix(0)); }
        return Ok(c.int_from_i128(delta / d + 1));
    }
    // 0 from, 1 to, 2 step, 3 the quotient
    c.park(4, |c, p| {
        p.set(0, from); p.set(1, to); p.set(2, step);
        if is_float(from) || is_float(to) || is_float(step) {
            let n = float_step_size(to_f(c, p.get(0))?, to_f(c, p.get(1))?, to_f(c, p.get(2))?, excl);
            if n.is_infinite() { return Ok(c.float_new(n)); }
            return Ok(f64_to_int(c, n));
        }
        let r = funcall(c, p.get(2), s::cmp, &[Value::fix(0)], std::ptr::null())?;
        if r == NIL { return coerce_fail(c, p.get(2), Value::fix(0), true); }
        let cmp = match crate::builtins::array_methods::cmp_result(c, r, p.get(2), Value::fix(0))? { 0 => return Ok(c.float_new(f64::INFINITY)), -1 => s::lt, _ => s::gt };
        if funcall(c, p.get(0), cmp, &[p.get(1)], std::ptr::null())?.truthy() { return Ok(Value::fix(0)); }
        let d = funcall(c, p.get(1), s::minus, &[p.get(0)], std::ptr::null())?;
        let res = funcall(c, d, intern(b"div"), &[p.get(2)], std::ptr::null())?;
        p.set(3, res);
        let add = !excl || { let m = funcall(c, p.get(3), s::mul, &[p.get(2)], std::ptr::null())?; let l = funcall(c, p.get(0), s::plus, &[m], std::ptr::null())?; funcall(c, p.get(1), cmp, &[l], std::ptr::null())?.truthy() };
        if add { let r2 = funcall(c, p.get(3), s::plus, &[Value::fix(1)], std::ptr::null())?; p.set(3, r2); }
        Ok(p.get(3))
    })
}
fn upto_size(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV { a.with_vals(c, |c, d, a| { interval_step_size(c, d, a[0], Value::fix(1), false) }) }
fn downto_size(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV { a.with_vals(c, |c, d, a| { interval_step_size(c, d, a[0], Value::fix(-1), false) }) }
/// upto / downto when Integer#> / #< is redefined: numeric.rb's `until from > to` calls it; nil is an ArgumentError (rb_cmperr).
#[cold]
#[inline(never)]
fn upto_redef(c: &mut Ctx, slf: impl crate::args::Rooted, to: impl crate::args::Rooted, blk: Blk, op: Sym, p: crate::gc::Park<'_>) -> RV {
    let d = if op == s::gt { 1 } else { -1 };
    loop {
        let r = funcall(c, p.get(0), op, &[to.v(c)], std::ptr::null())?;
        if r == NIL {
            let bs = if !to.v(c).is_heap() || is_float(to.v(c)) { inspect_str(c, to.v(c))? } else { class_path(c, real_class_of(c, to.v(c))) };
            let fs = class_path(c, real_class_of(c, p.get(0)));
            return arg_err(c, format!("comparison of {} with {} failed: comparator returned nil", fs, bs));
        }
        if r.truthy() { break; }
        yield1(c, blk, p.get(0))?;
        let n = int_arith(c, p.get(0), Value::fix(d), Op::Add)?;
        p.set(0, n);
    }
    Ok(slf.v(c))
}
cfa!(int_upto, |c, a, blk| {
    let slf = a.recv();
    if blk.is_null() { let sz = if slf.v(c).is_fixnum() && a.arg(0).v(c).is_fixnum() { NIL } else { size_proc(c, upto_size, slf.v(c)) }; return crate::builtins::enumerator::enum_for(c, slf.v(c), s::upto, &a.vals(c), sz); }
    let mut bl = BlockLoop::new(c, blk, 1);
    if let Some(r) = int_upto_loop(c, slf.v(c), a.arg(0).v(c), 1, &mut |c, y| bl.step(c, y)) { return r; }
    // the counter parked: it becomes a Bignum
    c.park(1, |c, p| {
        p.set(0, slf.v(c));
        if crate::rt::redef(crate::rt::R_INT_GT) { return upto_redef(c, slf, a.arg(0), blk, s::gt, p); }
        if is_float(a.arg(0).v(c)) {
            // numeric.rb `until from > to`: a NaN end never stops
            while int_cmp_val(c, p.get(0), a.arg(0).v(c))? != Some(std::cmp::Ordering::Greater) { yield1(c, blk, p.get(0))?; let n = int_arith(c, p.get(0), Value::fix(1), Op::Add)?; p.set(0, n); }
            return Ok(slf.v(c));
        }
        loop {
            match int_cmp_val(c, p.get(0), a.arg(0).v(c))? { Some(o) if o.is_le() => {} Some(_) => break, None => return coerce_fail(c, slf.v(c), a.arg(0).v(c), true) }
            yield1(c, blk, p.get(0))?;
            let n = int_arith(c, p.get(0), Value::fix(1), Op::Add)?;
            p.set(0, n);
        }
        Ok(slf.v(c))
    })
});
cfa!(int_downto, |c, a, blk| {
    let slf = a.recv();
    if blk.is_null() { let sz = if slf.v(c).is_fixnum() && a.arg(0).v(c).is_fixnum() { NIL } else { size_proc(c, downto_size, slf.v(c)) }; return crate::builtins::enumerator::enum_for(c, slf.v(c), s::downto, &a.vals(c), sz); }
    let mut bl = BlockLoop::new(c, blk, 1);
    if let Some(r) = int_upto_loop(c, slf.v(c), a.arg(0).v(c), -1, &mut |c, y| bl.step(c, y)) { return r; }
    c.park(1, |c, p| {
        p.set(0, slf.v(c));
        if crate::rt::redef(crate::rt::R_INT_LT) { return upto_redef(c, slf, a.arg(0), blk, s::lt, p); }
        if is_float(a.arg(0).v(c)) {
            // numeric.rb `until from < to`: a NaN end never stops
            while int_cmp_val(c, p.get(0), a.arg(0).v(c))? != Some(std::cmp::Ordering::Less) { yield1(c, blk, p.get(0))?; let n = int_arith(c, p.get(0), Value::fix(-1), Op::Add)?; p.set(0, n); }
            return Ok(slf.v(c));
        }
        loop {
            match int_cmp_val(c, p.get(0), a.arg(0).v(c))? { Some(o) if o.is_ge() => {} Some(_) => break, None => return coerce_fail(c, slf.v(c), a.arg(0).v(c), true) }
            yield1(c, blk, p.get(0))?;
            let n = int_arith(c, p.get(0), Value::fix(1), Op::Sub)?;
            p.set(0, n);
        }
        Ok(slf.v(c))
    })
});
cfa!(int_succ, |c, a, blk| int_arith(c, a.recv().v(c), Value::fix(1), Op::Add));
cfa!(int_pred, |c, a, blk| int_arith(c, a.recv().v(c), Value::fix(1), Op::Sub));
cfa!(#[inline] int_zero, |c, a, blk| Ok(Value::bool(a.recv().v(c) == Value::fix(0))));
cfa!(#[inline] int_even, |c, a, blk| Ok(Value::bool(if a.recv().v(c).is_fixnum() { a.recv().v(c).as_fix() & 1 == 0 } else { !c.big(a.recv().v(c)).is_odd() })));
cfa!(#[inline] int_odd, |c, a, blk| Ok(Value::bool(if a.recv().v(c).is_fixnum() { a.recv().v(c).as_fix() & 1 == 1 } else { c.big(a.recv().v(c)).is_odd() })));
cfa!(int_positive, |c, a, blk| Ok(Value::bool(if a.recv().v(c).is_fixnum() { a.recv().v(c).as_fix() > 0 } else { !c.big(a.recv().v(c)).neg })));
cfa!(int_negative, |c, a, blk| Ok(Value::bool(if a.recv().v(c).is_fixnum() { a.recv().v(c).as_fix() < 0 } else { c.big(a.recv().v(c)).neg })));
cfa!(int_divmod, |c, a, blk| {
    if is_float(a.arg(0).v(c)) { let f = c.float_new(c.num_to_f64(a.recv().v(c)).unwrap()); return flo_divmod::call(c, f, &a.vals(c), Blk::NONE); }
    if !is_integer(a.arg(0).v(c)) { return coerce_bin(c, a.recv().v(c), a.arg(0).v(c), s::divmod, false); }
    let q = int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Div)?;
    pair_after(c, q, move |c| int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Mod))
});
cfa!(int_idiv, |c, a, blk| {
    if is_float(a.arg(0).v(c)) {
        let y = float_val(a.arg(0).v(c));
        if y == 0.0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
        let q = (c.num_to_f64(a.recv().v(c)).unwrap() / y).floor();
        if !q.is_finite() { return err(c, c.vm().c_float_domain_error.get(), float_to_s(q)); }
        return Ok(f64_to_int(c, q));
    }
    if !is_integer(a.arg(0).v(c)) { return coerce_bin(c, a.recv().v(c), a.arg(0).v(c), intern(b"div"), false); }
    int_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Div)
});
cfa!(int_fdiv, |c, a, blk| {
    if is_integer(a.arg(0).v(c)) { return Ok(c.float_new(BigInt::ratio_to_f64(&c.to_big(a.recv().v(c)), &c.to_big(a.arg(0).v(c))))); }
    if is_float(a.arg(0).v(c)) {
        let (x, dy) = (c.num_to_f64(a.recv().v(c)).unwrap(), float_val(a.arg(0).v(c)));
        if dy.is_nan() { return Ok(a.arg(0).v(c)); }
        return Ok(c.float_new(if dy != 0.0 { x / dy } else if x == 0.0 { f64::NAN } else { x * dy.signum() * f64::INFINITY }));
    }
    coerce_bin(c, a.recv().v(c), a.arg(0).v(c), intern(b"fdiv"), false)
});
cfa!(int_remainder, |c, a, blk| {
    if is_float(a.arg(0).v(c)) { if float_val(a.arg(0).v(c)) == 0.0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); } return Ok(c.float_new(c.num_to_f64(a.recv().v(c)).unwrap() % float_val(a.arg(0).v(c)))); }
    if !is_integer(a.arg(0).v(c)) { return num_remainder::call(c, a.recv().v(c), &a.vals(c), Blk::NONE); }
    let y = c.to_big(a.arg(0).v(c));
    if y.is_zero() { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
    Ok(c.big_to_value(c.to_big(a.recv().v(c)).divrem_trunc(&y).1))
});
fn gcd_big(a: BigInt, b: BigInt) -> BigInt {
    let (mut a, mut b) = (a.abs(), b.abs());
    while !b.is_zero() { let r = a.divmod(&b).1; a = b; b = r; }
    a
}
cfa!(int_gcd, |c, a, blk| {
    if !is_integer(a.arg(0).v(c)) { return type_err(c, "not an integer"); }
    if a.recv().v(c).is_fixnum() && a.arg(0).v(c).is_fixnum() { let (mut x, mut y) = (a.recv().v(c).as_fix().unsigned_abs(), a.arg(0).v(c).as_fix().unsigned_abs()); while y != 0 { let r = x % y; x = y; y = r; } return Ok(c.int_from_i128(x as i128)); }
    Ok(c.big_to_value(gcd_big(c.to_big(a.recv().v(c)), c.to_big(a.arg(0).v(c)))))
});
cfa!(int_lcm, |c, a, blk| {
    if !is_integer(a.arg(0).v(c)) { return type_err(c, "not an integer"); }
    let (x, y) = (c.to_big(a.recv().v(c)), c.to_big(a.arg(0).v(c)));
    if x.is_zero() || y.is_zero() { return Ok(Value::fix(0)); }
    let g = gcd_big(x.clone(), y.clone());
    Ok(c.big_to_value(x.mul(&y).abs().divmod(&g).0))
});
fn round_int(c: &mut Ctx, s: Value, a: &[Value], mode: u8) -> RV {
    // only round takes keywords (half:)
    let (pos, kw) = if mode == b'r' { kw_split(c, a) } else { (a, None) };
    if pos.len() > 1 { return argc_err(c, pos.len(), 0, 1); }
    let Some(&d) = pos.first() else { return Ok(s) };
    // the receiver and the keywords stay rooted while num_to_int32 and the half: lookup may collect
    c.park(2, |c, p| {
        p.set(0, s);
        if let Some(h) = kw { p.set(1, h); }
        let digits = num_to_int32(c, d)?;
        let half = if kw.is_some() { round_half_kw(c, p.get(1))? } else { 0 };
        let s = p.get(0);
        if digits >= 0 { return Ok(s); }
        let x = c.to_big(s);
        // int_round_zero_p: 10**-digits / 2 > |self|
        let bytes = if s.is_fixnum() { 8 } else { (x.mag.len() as i64 + 1) / 2 * 8 };
        if (mode == b'r' || mode == b't' || (mode == b'f' && !x.neg) || (mode == b'c' && x.neg)) && -0.415241 * digits as f64 - 0.125 > bytes as f64 { return Ok(Value::fix(0)); }
        // CRuby negates an int: -INT_MIN overflows into the same error path
        if digits == i32::MIN as i64 || -digits as u64 * 4 > 1u64 << 34 {
            // floor / ceil toward 0 are 0; the other way is 10**-digits itself
            if (mode == b'f' && !x.neg) || (mode == b'c' && x.neg) || x.is_zero() { return Ok(Value::fix(0)); }
            return arg_err(c, "exponent is too large");
        }
        let m = BigInt::from_i64(10).pow((-digits) as u64);
        let (q, r) = x.divmod(&m);
        let res = match mode {
            b'f' => q.mul(&m),
            b'c' => if r.is_zero() { x } else { q.add(&BigInt::from_i64(1)).mul(&m) },
            b't' => if x.neg && !r.is_zero() { q.add(&BigInt::from_i64(1)).mul(&m) } else { q.mul(&m) },
            _ => {
                let twice = r.mul(&BigInt::from_i64(2));
                let up = match twice.cmp(&m) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Less => false,
                    std::cmp::Ordering::Equal => match half { 1 => q.is_odd(), 2 => x.neg, _ => !x.neg },
                };
                if up { q.add(&BigInt::from_i64(1)).mul(&m) } else { q.mul(&m) }
            }
        };
        Ok(c.big_to_value(res))
    })
}
/// half: mode from kw (0 = up (default), 1 = even, 2 = down)
pub fn round_half_mode(c: &mut Ctx, a: &[Value]) -> Result<u8, Esc> {
    match kw_arg(c, a) { Some(h) => round_half_kw(c, h), None => Ok(0) }
}
#[cold] #[inline(never)]
fn round_half_to_str_err(c: &mut Ctx, v: Value, r: Value) -> Result<u8, Esc> {
    let k = class_path(c, real_class_of(c, v));
    let g = class_path(c, real_class_of(c, r));
    type_err(c, format!("can't convert {} into String ({}#to_str gives {})", k, k, g))
}
fn round_half_kw(c: &mut Ctx, h: Value) -> Result<u8, Esc> {
    // the hash parked: the unknown-key walk runs inspect
    let got = c.park(1, |c, p| {
        p.set(0, h);
        let half = crate::vm::sym_value("half");
        let has = crate::hash::hash_get_opt(c, p.get(0), half)?.is_some();
        if c.hash_len(p.get(0)) > has as usize {
            let mut unk: Vec<String> = vec![];
            crate::hash::hash_each(c, p.get(0), |c, k, _| { if k != half { unk.push(inspect_str(c, k)?); } Ok(()) })?;
            return arg_err(c, format!("unknown keyword{}: {}", if unk.len() > 1 { "s" } else { "" }, unk.join(", ")));
        }
        crate::hash::hash_get_opt(c, p.get(0), half)
    })?;
    if let Some(v) = got {
        if v == NIL { return Ok(0); }
        // the mode value parked: to_str / to_s may collect
        return c.park(1, |c, p| {
            p.set(0, v);
            let sv = if v.is_sym() { Some(c.str_new(crate::symbol::sym_str(v.as_sym()).as_bytes())) } else if is_string(v) { must_ascii_compat(c, v)?; Some(v) }
                     else if v.is_heap() && respond_to(c, v, s::to_str, true) { let r = funcall(c, p.get(0), s::to_str, &[], std::ptr::null())?; if is_string(r) { Some(r) } else if r != NIL { return round_half_to_str_err(c, p.get(0), r); } else { None } } else { None };
            if let Some(sv) = sv {
                let b = c.str_bytes(sv).to_vec();
                if b.eq_ignore_ascii_case(b"up") { return Ok(0); }
                if b.eq_ignore_ascii_case(b"even") { return Ok(1); }
                if b.eq_ignore_ascii_case(b"down") { return Ok(2); }
            }
            let t = funcall(c, p.get(0), s::to_s, &[], std::ptr::null())?;
            let ts = if is_string(t) { String::from_utf8_lossy(c.str_bytes(t)).into_owned() } else { String::new() };
            arg_err(c, format!("invalid rounding mode: {}", ts))
        });
    }
    Ok(0)
}
cfa!(int_round, |c, a, blk| round_int(c, a.recv().v(c), &a.vals(c), b'r'));
cfa!(int_floor, |c, a, blk| round_int(c, a.recv().v(c), &a.vals(c), b'f'));
cfa!(int_ceil, |c, a, blk| round_int(c, a.recv().v(c), &a.vals(c), b'c'));
cfa!(int_truncate, |c, a, blk| round_int(c, a.recv().v(c), &a.vals(c), b't'));
cfa!(int_digits, |c, a, blk| { a.check_argc(c, 0, 1)?;
    // rb_num_negative_int_p (`self < 0` once Integer#< is redefined) before the base
    let neg = if crate::rt::redef(crate::rt::R_INT_LT) { funcall(c, a.recv().v(c), s::lt, &[Value::fix(0)], std::ptr::null())?.truthy() } else { c.to_big(a.recv().v(c)).neg };
    if neg { return err(c, c.vm().c_math_domain_error.get(), "out of domain"); }
    let b = if a.is_empty() { BigInt::from_i64(10) } else {
        let bv = rb_to_int(c, a.arg(0).v(c))?;
        let b = c.to_big(bv);
        if b.neg { return arg_err(c, "negative radix"); }
        if let Some(i) = b.to_i64() { if i < 2 { return arg_err(c, format!("invalid radix {}", i)); } }
        b
    };
    c.park(1, |c, p| {
        p.set(0, c.ary_new());
        let mut x = c.to_big(a.recv().v(c));
        if x.is_zero() { c.ary_push(p.get(0), Value::fix(0)); }
        while !x.is_zero() { let (q, r) = x.divmod(&b); let d = c.big_to_value(r); c.ary_push(p.get(0), d); x = q; }
        Ok(p.get(0))
    })
});
cfa!(int_bit_length, |c, a, blk| Ok(Value::fix(if a.recv().v(c).is_fixnum() { let x = a.recv().v(c).as_fix(); (64 - if x < 0 { (!x).leading_zeros() } else { x.leading_zeros() }) as i64 } else { c.big(a.recv().v(c)).bit_length() as i64 })));
// rb_big_size_m: the bytes of |self|
cfa!(int_size, |c, a, blk| Ok(Value::fix(if a.recv().v(c).is_fixnum() { 8 } else {
    let m = &c.big(a.recv().v(c)).mag;
    match m.last() { None => 0, Some(&top) => (((m.len() - 1) * 32 + 32 - top.leading_zeros() as usize + 7) / 8) as i64 }
})));
cfa!(int_s_try_convert, |c, a, blk| {
    if is_integer(a.arg(0).v(c)) { return Ok(a.arg(0).v(c)); }
    if is_float(a.arg(0).v(c)) { return rb_to_int(c, a.arg(0).v(c)); }
    let Some(r) = (if a.arg(0).v(c).is_heap() { crate::string::check_funcall(c, a.arg(0).v(c), s::to_int)? } else { None }) else { return Ok(NIL) };
    if r == NIL || is_integer(r) { return Ok(r); }
    let cls = class_name_for_err(c, a.arg(0).v(c));
    type_err(c, format!("can't convert {} into Integer ({}#to_int gives {})", cls, cls, class_name_for_err(c, r)))
});
cfa!(int_hash, |c, a, blk| Ok(Value::fix(crate::hash::key_hash(c, a.recv().v(c))? as i64)));
/// Kernel#Float semantics (rb_Float)
pub fn rb_float(c: &mut Ctx, v: Value) -> Result<f64, Esc> {
    if let Some(f) = c.num_to_f64(v) { return Ok(f); }
    let r = funcall(c, c.vm().main_obj.get(), intern(b"Float"), &[v], std::ptr::null())?;
    to_f(c, r)
}
cfa!(int_coerce, |c, a, blk| {
    if is_integer(a.arg(0).v(c)) { return Ok(c.ary_new_from(&[a.arg(0).v(c), a.recv().v(c)])); }
    let x = rb_float(c, a.arg(0).v(c))?;
    let x = c.float_new(x);
    Ok(pair_after_v(c, x, move |c| c.float_new(c.num_to_f64(a.recv().v(c)).unwrap())))
});
cfa!(int_gcdlcm, |c, a, blk| {
    if !is_integer(a.arg(0).v(c)) { return type_err(c, "not an integer"); }
    let g = int_gcd::call(c, a.recv().v(c), &a.vals(c), Blk::NONE)?;
    pair_after(c, g, move |c| int_lcm::call(c, a.recv().v(c), &a.vals(c), Blk::NONE))
});
cfa!(int_allbits, |c, a, blk| {
    let m = to_integer(c, a.arg(0).v(c))?;
    c.park(1, |c, p| { p.set(0, m); let r = int_bitop(c, a.recv().v(c), p.get(0), b'&')?; Ok(Value::bool(c.to_big(r) == c.to_big(p.get(0)))) })
});
cfa!(int_anybits, |c, a, blk| { let m = to_integer(c, a.arg(0).v(c))?; let r = int_bitop(c, a.recv().v(c), m, b'&')?; Ok(Value::bool(r != Value::fix(0))) });
cfa!(int_nobits, |c, a, blk| { let m = to_integer(c, a.arg(0).v(c))?; let r = int_bitop(c, a.recv().v(c), m, b'&')?; Ok(Value::bool(r == Value::fix(0))) });
cfa!(int_s_sqrt, |c, a, blk| {
    let v = if is_float(a.arg(0).v(c)) { dbl2ival(c, float_val(a.arg(0).v(c)))? } else { to_integer(c, a.arg(0).v(c))? };
    let b = c.to_big(v);
    if b.neg { return err(c, c.vm().c_math_domain_error.get(), "Numerical argument is out of domain - \"isqrt\""); }
    Ok(c.big_to_value(b.isqrt()))
});
cfa!(int_ceildiv, |c, a, blk| {
    let neg = int_arith(c, a.recv().v(c), Value::fix(-1), Op::Mul)?;
    let q = funcall(c, neg, intern(b"div"), &[a.arg(0).v(c)], std::ptr::null())?;
    funcall(c, q, s::uminus, &[], std::ptr::null())
});
cfa!(int_integer_p, |_c, a, blk| Ok(TRUE));

// ---- Float -------------------------------------------------------------------------------

fn flo_arith(c: &mut Ctx, a: Value, b: Value, op: Op) -> RV {
    let x = float_val(a);
    let y = match c.num_to_f64(b) { Some(y) => y, None => {
        let sym = match op { Op::Add => s::plus, Op::Sub => s::minus, Op::Mul => s::mul, Op::Div => s::div, Op::Mod => s::modulo, Op::Pow => s::pow };
        return coerce_bin(c, a, b, sym, false);
    } };
    if op == Op::Mod && y == 0.0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
    Ok(c.float_new(match op {
        Op::Add => x + y, Op::Sub => x - y, Op::Mul => x * y, Op::Div => x / y,
        Op::Mod => fmod_ruby(x, y),
        Op::Pow => {
            if x < 0.0 && y != y.round() { return Ok(crate::builtins::complex::polar_pi(c, (-x).powf(y), y)); }
            x.powf(y)
        }
    }))
}
cfa!(flo_plus, |c, a, blk| flo_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Add));
cfa!(flo_minus, |c, a, blk| flo_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Sub));
cfa!(flo_mul, |c, a, blk| flo_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Mul));
cfa!(flo_div, |c, a, blk| flo_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Div));
cfa!(flo_mod, |c, a, blk| flo_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Mod));
cfa!(flo_pow, |c, a, blk| flo_arith(c, a.recv().v(c), a.arg(0).v(c), Op::Pow));
cfa!(flo_uminus, |c, a, blk| Ok(c.float_new(-float_val(a.recv().v(c)))));
fn flo_cmp_val(c: &mut Ctx, a: Value, b: Value) -> Result<Option<std::cmp::Ordering>, Esc> {
    let x = float_val(a);
    if is_integer(b) { return Ok(int_cmp_val(c, b, a)?.map(|o| o.reverse())); }
    match c.num_to_f64(b) { Some(y) => Ok(x.partial_cmp(&y)), None => Ok(None) }
}
cfa!(flo_eq, |c, a, blk| {
    if let Some(_) = c.num_to_f64(a.arg(0).v(c)) { return Ok(Value::bool(flo_cmp_val(c, a.recv().v(c), a.arg(0).v(c))? == Some(std::cmp::Ordering::Equal))); }
    let r = funcall(c, a.arg(0).v(c), s::eq, &[a.recv().v(c)], std::ptr::null())?; Ok(Value::bool(r.truthy()))
});
cfa!(flo_eql, |c, a, blk| Ok(Value::bool(is_float(a.arg(0).v(c)) && float_val(a.arg(0).v(c)) == float_val(a.recv().v(c)))));
cfa!(flo_cmp, |c, a, blk| {
    let x = float_val(a.recv().v(c));
    if x.is_infinite() && a.arg(0).v(c).is_heap() && !is_float(a.arg(0).v(c)) && !is_bignum(a.arg(0).v(c)) && respond_to(c, a.arg(0).v(c), intern(b"infinite?"), true) {
        let r = funcall(c, a.arg(0).v(c), intern(b"infinite?"), &[], std::ptr::null())?;
        if !r.truthy() { return Ok(Value::fix(if x > 0.0 { 1 } else { -1 })); }
        // flo_cmp: both infinite; equal when the signs agree (rb_cmpint of infinite?)
        let j = if r.is_fixnum() { r.as_fix().signum() } else { c.park(1, |c, p| {
            p.set(0, r);
            Ok(if funcall(c, p.get(0), s::gt, &[Value::fix(0)], std::ptr::null())?.truthy() { 1 }
               else if funcall(c, p.get(0), s::lt, &[Value::fix(0)], std::ptr::null())?.truthy() { -1 } else { 0 })
        })? };
        return Ok(Value::fix(if x > 0.0 { if j > 0 { 0 } else { 1 } } else if j < 0 { 0 } else { -1 }));
    }
    match flo_cmp_val(c, a.recv().v(c), a.arg(0).v(c))? {
        Some(o) => Ok(Value::fix(o as i64)),
        None => if c.num_to_f64(a.arg(0).v(c)).is_none() && a.arg(0).v(c).is_heap() && respond_to(c, a.arg(0).v(c), s::coerce, true) { coerce_bin(c, a.recv().v(c), a.arg(0).v(c), s::cmp, false) } else { Ok(NIL) },
    }
});
fn flo_rel(c: &mut Ctx, s: Value, b: Value, f: fn(std::cmp::Ordering) -> bool, op: Sym) -> RV {
    match flo_cmp_val(c, s, b)? {
        Some(o) => Ok(Value::bool(f(o))),
        None => if c.num_to_f64(b).is_some() { Ok(FALSE) } else { coerce_bin(c, s, b, op, true) },
    }
}
cfa!(flo_lt, |c, a, blk| flo_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_lt(), s::lt));
cfa!(flo_le, |c, a, blk| flo_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_le(), s::le));
cfa!(flo_gt, |c, a, blk| flo_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_gt(), s::gt));
cfa!(flo_ge, |c, a, blk| flo_rel(c, a.recv().v(c), a.arg(0).v(c), |o| o.is_ge(), s::ge));
cfa!(flo_to_s, |c, a, blk| { let v = c.str_new(float_to_s(float_val(a.recv().v(c))).as_bytes()); c.rstring_mut(v).set_enc(ENC_ASCII); Ok(v) });
fn check_finite(c: &mut Ctx, f: f64) -> Result<(), Esc> {
    if f.is_nan() || f.is_infinite() { return err(c, c.vm().c_float_domain_error.get(), float_to_s(f)); }
    Ok(())
}
cfa!(flo_to_i, |c, a, blk| { let f = float_val(a.recv().v(c)); check_finite(c, f)?; Ok(f64_to_int(c, f)) });
cfa!(flo_abs, |c, a, blk| Ok(c.float_new(float_val(a.recv().v(c)).abs())));
cfa!(flo_nan, |c, a, blk| Ok(Value::bool(float_val(a.recv().v(c)).is_nan())));
cfa!(flo_infinite, |c, a, blk| { let f = float_val(a.recv().v(c)); Ok(if f.is_infinite() { Value::fix(if f > 0.0 { 1 } else { -1 }) } else { NIL }) });
cfa!(flo_finite, |c, a, blk| Ok(Value::bool(float_val(a.recv().v(c)).is_finite())));
cfa!(flo_zero, |c, a, blk| Ok(Value::bool(float_val(a.recv().v(c)) == 0.0)));
cfa!(flo_positive, |c, a, blk| Ok(Value::bool(float_val(a.recv().v(c)) > 0.0)));
cfa!(flo_negative, |c, a, blk| Ok(Value::bool(float_val(a.recv().v(c)) < 0.0)));
cfa!(flo_divmod, |c, a, blk| {
    let x = float_val(a.recv().v(c));
    let Some(y) = c.num_to_f64(a.arg(0).v(c)) else { return coerce_bin(c, a.recv().v(c), a.arg(0).v(c), s::divmod, false) };
    let (q, m) = flodivmod(c, x, y)?;
    check_finite(c, q)?;
    let q = f64_to_int(c, q);
    Ok(pair_after_v(c, q, move |c| c.float_new(m)))
});
/// CRuby's flodivmod
fn flodivmod(c: &mut Ctx, x: f64, y: f64) -> Result<(f64, f64), Esc> {
    if y.is_nan() { return Ok((y, y)); }
    if y == 0.0 { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
    let mut m = if x == 0.0 || (y.is_infinite() && !x.is_infinite()) { x } else { x % y };
    let mut d = if x.is_infinite() && !y.is_infinite() { x } else { ((x - m) / y).round() };
    if y * m < 0.0 { m += y; d -= 1.0; }
    Ok((d, m))
}
cfa!(flo_coerce, |c, a, blk| { let y = rb_float(c, a.arg(0).v(c))?; let y = c.float_new(y); Ok(c.ary_new_from(&[y, a.recv().v(c)])) });
cfa!(flo_hash, |c, a, blk| { let f = float_val(a.recv().v(c)); let b = if f == 0.0 { 0 } else { f.to_bits() }; Ok(Value::fix((crate::astrust::hash_u64(b) >> 2) as i64)) });

// ---- Float rounding: ports of CRuby's round_half_* / rb_float_floor / rb_float_ceil -------------

fn frexp_exp(x: f64) -> i32 { if x == 0.0 || !x.is_finite() { 0 } else { crate::builtins::rational::frexp(x).1 as i32 } }
fn float_round_overflow(nd: i64, binexp: i32) -> bool { nd >= (15 + 2) - (if binexp > 0 { binexp / 4 } else { binexp / 3 - 1 }) as i64 }
fn float_round_underflow(nd: i64, binexp: i32) -> bool { nd < -(if binexp > 0 { binexp / 3 + 1 } else { binexp / 4 }) as i64 }
fn c_round(x: f64) -> f64 { x.round() }
fn round_half_up(x: f64, s: f64) -> f64 {
    let xs = x * s;
    let mut f = c_round(xs);
    if s == 1.0 { return f; }
    if x > 0.0 { if (f + 0.5) / s <= x { f += 1.0; } f } else { if (f - 0.5) / s >= x { f -= 1.0; } f }
}
fn round_half_down(x: f64, s: f64) -> f64 {
    let xs = x * s;
    let mut f = c_round(xs);
    if x > 0.0 { if (f - 0.5) / s >= x { f -= 1.0; } f } else { if (f + 0.5) / s <= x { f += 1.0; } f }
}
fn round_half_even(x: f64, s: f64) -> f64 {
    let u = x.trunc(); let v = x - u;
    let us = u * s; let vs = v * s;
    let r;
    if x > 0.0 {
        let f = vs.floor(); let uf = us + f; let mut d = vs - f;
        if d > 0.5 { d = 1.0; } else if d == 0.5 || (uf + 0.5) / s <= x { d = uf % 2.0; } else { d = 0.0; }
        r = f + d;
    } else if x < 0.0 {
        let f = vs.ceil(); let uf = us + f; let mut d = f - vs;
        if d > 0.5 { d = 1.0; } else if d == 0.5 || (uf - 0.5) / s >= x { d = (-uf) % 2.0; } else { d = 0.0; }
        r = f - d;
    } else { r = x; }
    us + r
}
fn round_by_mode(x: f64, s: f64, half: u8) -> f64 { match half { 1 => round_half_even(x, s), 2 => round_half_down(x, s), _ => round_half_up(x, s) } }
fn dbl2ival(c: &mut Ctx, f: f64) -> RV { check_finite(c, f)?; Ok(f64_to_int(c, f)) }
fn flo_by_rational(c: &mut Ctx, f: f64, nd: i64, mode: u8, half: u8) -> RV {
    let r = crate::builtins::rational::float_to_r(c, f)?;
    let x = crate::builtins::rational::rat_round_nd(c, r, nd, mode, half);
    Ok(c.float_new(if is_integer(x) { crate::builtins::rational::int_to_f(c, x) } else { crate::builtins::rational::rat_to_f(c, x) }))
}
#[inline]
fn flo_ndigits(c: &mut Ctx, a: &[Value], kw_ok: bool) -> Result<i64, Esc> {
    // only round takes half:; floor / ceil / truncate see the keywords as one more argument
    let pos = if kw_ok { kw_split(c, a).0 } else { a };
    if pos.len() > 1 { return arg_err(c, format!("wrong number of arguments (given {}, expected 0..1)", pos.len())); }
    match pos.first() {
        None => Ok(0),
        Some(&v) => num_to_int32(c, v),
    }
}
fn flo_floor_nd(c: &mut Ctx, s: Value, nd: i64) -> RV {
    let x = float_val(s);
    if x == 0.0 { return Ok(if nd > 0 { s } else { Value::fix(0) }); }
    if nd > 0 {
        let be = frexp_exp(x);
        if float_round_overflow(nd, be) { return Ok(s); }
        if x > 0.0 && float_round_underflow(nd, be) { return Ok(c.float_new(0.0)); }
        if nd >= 15 { return flo_by_rational(c, x, nd, b'f', 0); }
        let f = 10f64.powi(nd as i32);
        let mul = (x * f).floor();
        let mut res = (mul + 1.0) / f;
        if res > x { res = mul / f; }
        return Ok(c.float_new(res));
    }
    let i = dbl2ival(c, x.floor())?;
    if nd < 0 { return round_int(c, i, &[Value::fix(nd)], b'f'); }
    Ok(i)
}
fn flo_ceil_nd(c: &mut Ctx, s: Value, nd: i64) -> RV {
    let x = float_val(s);
    if x == 0.0 { return Ok(if nd > 0 { s } else { Value::fix(0) }); }
    if nd > 0 {
        let be = frexp_exp(x);
        if float_round_overflow(nd, be) { return Ok(s); }
        if x < 0.0 && float_round_underflow(nd, be) { return Ok(c.float_new(0.0)); }
        if nd >= 15 { return flo_by_rational(c, x, nd, b'c', 0); }
        let f = 10f64.powi(nd as i32);
        return Ok(c.float_new((x * f).ceil() / f));
    }
    let i = dbl2ival(c, x.ceil())?;
    if nd < 0 { return round_int(c, i, &[Value::fix(nd)], b'c'); }
    Ok(i)
}
cfa!(flo_round, |c, a, blk| {
    let nd = flo_ndigits(c, &a.vals(c), true)?;
    let half = round_half_mode(c, &a.vals(c))?;
    let x = float_val(a.recv().v(c));
    if x == 0.0 { return Ok(if nd > 0 { a.recv().v(c) } else { Value::fix(0) }); }
    if nd < 0 {
        let i = dbl2ival(c, x.trunc())?;
        // this frame's keywords, if any, go on with nd
        let kw = kw_arg(c, &a.vals(c));
        let args = [Value::fix(nd), kw.unwrap_or(NIL)];
        return round_int(c, i, &args[..1 + kw.is_some() as usize], b'r');
    }
    if nd == 0 { return dbl2ival(c, round_by_mode(x, 1.0, half)); }
    if x.is_finite() {
        let be = frexp_exp(x);
        if float_round_overflow(nd, be) { return Ok(a.recv().v(c)); }
        if float_round_underflow(nd, be) { return Ok(c.float_new(0.0)); }
        if nd >= 15 { return flo_by_rational(c, x, nd, b'r', half); }
        let f = 10f64.powi(nd as i32);
        return Ok(c.float_new(round_by_mode(x, f, half) / f));
    }
    Ok(a.recv().v(c))
});
cfa!(flo_floor, |c, a, blk| { let nd = if a.len() == 0 { 0 } else { flo_ndigits(c, &a.vals(c), false)? }; flo_floor_nd(c, a.recv().v(c), nd) });
cfa!(flo_ceil, |c, a, blk| { let nd = if a.len() == 0 { 0 } else { flo_ndigits(c, &a.vals(c), false)? }; flo_ceil_nd(c, a.recv().v(c), nd) });
cfa!(flo_truncate, |c, a, blk| {
    let nd = if a.len() == 0 { 0 } else { flo_ndigits(c, &a.vals(c), false)? };
    if float_val(a.recv().v(c)).is_sign_negative() { flo_ceil_nd(c, a.recv().v(c), nd) } else { flo_floor_nd(c, a.recv().v(c), nd) }
});
cfa!(flo_next_float, |c, a, blk| { let f = float_val(a.recv().v(c)); Ok(c.float_new(next_after(f, f64::INFINITY))) });
cfa!(flo_prev_float, |c, a, blk| { let f = float_val(a.recv().v(c)); Ok(c.float_new(next_after(f, f64::NEG_INFINITY))) });
fn next_after(f: f64, dir: f64) -> f64 {
    if f.is_nan() { return f; }
    if f == dir { return f; }
    if f == 0.0 { return if dir > 0.0 { f64::from_bits(1) } else { -f64::from_bits(1) }; }
    let b = f.to_bits();
    let nb = if (dir > f) == (f > 0.0) { b + 1 } else { b - 1 };
    f64::from_bits(nb)
}

// ---- Numeric (generic) -----------------------------------------------------------------------

/// CRuby's ruby_float_step_size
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
        if beg < end { if d < end { n += 1.0; } } else if beg > end { if d > end { n += 1.0; } }
    } else {
        if n < 0.0 { return 0.0; }
        n = (n + err).floor();
    }
    n + 1.0
}
/// The loop of `s.step(lim, st)` with three fixnums and st != 0; None: another case.
#[inline(always)]
pub fn num_step_loop(c: &mut Ctx, s: Value, lim: Value, st: Value, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> Option<RV> {
    if !s.is_fixnum() || !lim.is_fixnum() || !st.is_fixnum() || st == Value::fix(0) { return None; }
    let (mut i, d, e) = (s.as_fix(), st.as_fix(), lim.as_fix());
    let s0 = i;
    // the count of steps first: one test per step, whichever the direction (|i|, |d|, |e| < 2^62: no overflow)
    let mut n = if d > 0 { if i > e { 0 } else { (e - i) / d + 1 } } else if i < e { 0 } else { (i - e) / -d + 1 };
    while n > 0 { if let Err(e) = y(c, &[Value::fix(i)]) { return Some(Err(e)); } i += d; n -= 1; }
    Some(Ok(Value::fix(s0)))
}
cfa!(num_step, |c, a, blk| {
    let slf = a.recv();
    let kw = kw_arg(c, &a.vals(c));
    let npos = a.len() - kw.is_some() as usize;
    if npos > 2 { return arg_err(c, format!("wrong number of arguments (given {}, expected 0..2)", npos)); }
    // 0 lim, 1 st, 2 the keyword hash
    c.park(3, |c, p| {
        p.set(0, if npos > 0 { a.arg(0).v(c) } else { NIL });
        p.set(1, if npos > 1 { a.arg(1).v(c) } else { NIL });
        if let Some(h) = kw {
            p.set(2, h);
            let mut unknown = vec![];
            crate::hash::hash_each(c, p.get(2), |c, k, _| { if k != sym_value("to") && k != sym_value("by") { unknown.push(inspect_str(c, k)?); } Ok(()) })?;
            if !unknown.is_empty() { return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", "))); }
            if let Some(v) = crate::hash::hash_get_opt(c, p.get(2), sym_value("to"))? { if npos > 0 { return arg_err(c, "to is given twice"); } p.set(0, v); }
            if let Some(v) = crate::hash::hash_get_opt(c, p.get(2), sym_value("by"))? { if npos > 1 { return arg_err(c, "step is given twice"); } p.set(1, v); }
        }
        // num_step_check_fix_args: a positional nil step is an error (by: nil is the default)
        if npos > 1 && a.arg(1).v(c) == NIL { return type_err(c, "step must be numeric"); }
        if p.get(1) == NIL { p.set(1, Value::fix(1)); }
        // rb_equal(step, 0): Integer#== once redefined
        else if p.get(1) == Value::fix(0) || ((!p.get(1).is_fixnum() || crate::rt::redef(crate::rt::R_INT_EQ)) && funcall(c, p.get(1), s::eq, &[Value::fix(0)], std::ptr::null())?.truthy()) { return arg_err(c, "step can't be 0"); }
        let numc = c.vm().c_numeric.get();
        let numeric = |c: &Ctx, v: Value| v.is_fixnum() || is_float(v) || is_kind_of(c, v, numc);
        if blk.is_null() {
            if (p.get(0) == NIL || numeric(c, p.get(0))) && numeric(c, p.get(1)) { return crate::builtins::enumerator::arith_seq_from(c, slf.v(c), slf.v(c), p.get(0), p.get(1), false, s::step, &a.vals(c)); }
            // a non-Numeric limit or step: a plain Enumerator (numeric.c num_step)
            let sz = size_proc(c, step_size, slf.v(c));
            return crate::builtins::enumerator::enum_for(c, slf.v(c), s::step, &[p.get(0), p.get(1)], sz);
        }
        // num_step_negative_p: `step > 0` decides the direction (and rejects e.g. a String step)
        if !numeric(c, p.get(1)) {
            // num_step_negative_p: rb_check_funcall(step, :>, 0); a step without it is coerce_failed
            if !crate::vm::respond_to(c, p.get(1), s::gt, true) { let k = class_path(c, real_class_of(c, p.get(1))); return type_err(c, format!("0 can't be coerced into {}", k)); }
            funcall(c, p.get(1), s::gt, &[Value::fix(0)], std::ptr::null())?;
        }
        else if p.get(1).is_fixnum() && crate::rt::redef(crate::rt::R_INT_LT | crate::rt::R_INT_EQ) {
            // num_step_negative_p asks `step > 0` once Integer#< is redefined, then num_step's own rb_equal(step, 0)
            if crate::rt::redef(crate::rt::R_INT_LT) { funcall(c, p.get(1), s::gt, &[Value::fix(0)], std::ptr::null())?; }
            if crate::rt::redef(crate::rt::R_INT_EQ) { funcall(c, p.get(1), s::eq, &[Value::fix(0)], std::ptr::null())?; }
        }
        // an infinite Float limit in the step's direction is an endless Integer walk; the other direction is empty
        if slf.v(c).is_fixnum() && p.get(1).is_fixnum() && is_float(p.get(0)) && float_val(p.get(0)).is_infinite() {
            if (float_val(p.get(0)) > 0.0) != (p.get(1).as_fix() > 0) { return Ok(slf.v(c)); }
            p.set(0, NIL);
        }
        if slf.v(c).is_fixnum() && p.get(1).is_fixnum() && (p.get(0).is_fixnum() || p.get(0) == NIL) {
            let (mut i, d) = (slf.v(c).as_fix(), p.get(1).as_fix());
            if p.get(0) == NIL {
                loop { yield1(c, blk, Value::fix(i))?; i += d; if !Value::fixable(i) { break; } }
                let from = c.int_from_i64(i);
                return num_step_generic(c, slf, from, p.slot(0), p.slot(1), blk);
            }
            let mut bl = BlockLoop::new(c, blk, 1);
            if let Some(r) = num_step_loop(c, slf.v(c), p.get(0), p.get(1), &mut |c, y| bl.step(c, y)) { return r; }
        }
        if (is_float(slf.v(c)) || is_float(p.get(0)) || is_float(p.get(1))) && !crate::builtins::complex::is_complex(c, p.get(1)) {
            let x = to_f(c, slf.v(c))?; let d = to_f(c, p.get(1))?;
            let l = if p.get(0) == NIL { if d < 0.0 { f64::NEG_INFINITY } else { f64::INFINITY } } else { to_f(c, p.get(0))? };
            let n = float_step_size(x, l, d, false);
            // ruby_float_step: an infinite step yields self once
            if d.is_infinite() {
                if n != 0.0 { let fv = c.float_new(x); yield1(c, blk, fv)?; }
                return Ok(slf.v(c));
            }
            let mut i = 0.0;
            while i < n {
                let mut v = i * d + x;
                if if d >= 0.0 { l < v } else { v < l } { v = l; }
                let fv = c.float_new(v);
                yield1(c, blk, fv)?;
                i += 1.0;
            }
            return Ok(slf.v(c));
        }
        num_step_generic(c, slf, slf.v(c), p.slot(0), p.slot(1), blk)
    })
});
/// num_step_size: num_step_negative_p (`step > 0`) first
fn step_size(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV { a.with_vals(c, |c, d, a| {
    // 0 d, 1 lim, 2 st
    c.park(3, |c, p| {
        p.set(0, d); p.set(1, a[0]); p.set(2, a[1]);
        let st = p.get(2);
        let neg = if is_integer(st) && !crate::rt::redef(crate::rt::R_INT_LT) { if st.is_fixnum() { st.as_fix() < 0 } else { c.big(st).neg } }
            else if respond_to(c, p.get(2), s::gt, true) { !funcall(c, p.get(2), s::gt, &[Value::fix(0)], std::ptr::null())?.truthy() } else { return coerce_fail(c, p.get(2), Value::fix(0), false) };
        let lim = if p.get(1) == NIL { c.float_new(if neg { f64::NEG_INFINITY } else { f64::INFINITY }) } else { p.get(1) };
        interval_step_size(c, p.get(0), lim, p.get(2), false)
    })
}) }
fn num_step_generic(c: &mut Ctx, s: impl Rooted, from: Value, lim: impl Rooted, st: impl Rooted, b: Blk) -> RV {
    // the counter parked first: `from` is a fresh value
    c.park(1, |c, q| {
        q.set(0, from);
        let neg = lim.v(c) != NIL && funcall(c, st.v(c), s::lt, &[Value::fix(0)], std::ptr::null())?.truthy();
        loop {
            if lim.v(c) != NIL {
                let done = funcall(c, q.get(0), if neg { s::lt } else { s::gt }, &[lim.v(c)], std::ptr::null())?;
                if done.truthy() { break; }
            }
            yield1(c, b, q.get(0))?;
            let n = funcall(c, q.get(0), s::plus, &[st.v(c)], std::ptr::null())?;
            q.set(0, n);
        }
        Ok(s.v(c))
    })
}
cfa!(num_integer_p, |_c, a, blk| Ok(FALSE));
cfa!(num_zero_p, |c, a, blk| { let r = funcall(c, a.recv().v(c), s::eq, &[Value::fix(0)], std::ptr::null())?; Ok(Value::bool(r.truthy())) });
cfa!(num_nonzero_p, |c, a, blk| { let r = funcall(c, a.recv().v(c), s::zero_p, &[], std::ptr::null())?; Ok(if r.truthy() { NIL } else { a.recv().v(c) }) });
cfa!(num_positive_p, |c, a, blk| if is_integer(a.recv().v(c)) { int_positive::call(c, a.recv().v(c), &a.vals(c), Blk::NONE) } else { funcall(c, a.recv().v(c), s::gt, &[Value::fix(0)], std::ptr::null()) });
cfa!(num_negative_p, |c, a, blk| if is_integer(a.recv().v(c)) { int_negative::call(c, a.recv().v(c), &a.vals(c), Blk::NONE) } else { funcall(c, a.recv().v(c), s::lt, &[Value::fix(0)], std::ptr::null()) });
cfa!(num_abs, |c, a, blk| { let neg = funcall(c, a.recv().v(c), s::lt, &[Value::fix(0)], std::ptr::null())?; if neg.truthy() { funcall(c, a.recv().v(c), s::uminus, &[], std::ptr::null()) } else { Ok(a.recv().v(c)) } });
cfa!(num_uplus, |c, a, blk| Ok(a.recv().v(c)));
// num_clone: Numerics are immutable; freeze: false cannot be honoured
cfa!(num_clone, |c, a, blk| {
    if let Some(h) = kw_arg(c, &a.vals(c)) {
        if let Some(v) = crate::hash::hash_get_opt(c, h, sym_value("freeze"))? {
            if v != NIL && v != TRUE && v != FALSE { let i = class_path(c, real_class_of(c, v)); return arg_err(c, format!("unexpected value for freeze: {}", i)); }
            if v == FALSE { return arg_err(c, format!("can't unfreeze {}", class_path(c, real_class_of(c, a.recv().v(c))))); }
        }
    }
    Ok(a.recv().v(c))
});
cfa!(num_uminus, |c, a, blk| {
    let r = funcall(c, Value::fix(0), s::coerce, &[a.recv().v(c)], std::ptr::null());
    match r { Ok(r) if is_array(r) => { let x = c.ary_get(r, 0); funcall(c, x, s::minus, &[c.ary_get(r, 1)], std::ptr::null()) }
              _ => { c.esc = EscKind::None; let z = Value::fix(0); funcall(c, z, s::minus, &[a.recv().v(c)], std::ptr::null()) } }
});
cfa!(num_coerce, |c, a, blk| {
    if real_class_of(c, a.recv().v(c)) == real_class_of(c, a.arg(0).v(c)) { return Ok(c.ary_new_from(&[a.arg(0).v(c), a.recv().v(c)])); }
    let x = rb_float(c, a.arg(0).v(c))?; let y = rb_float(c, a.recv().v(c))?;
    let x = c.float_new(x);
    Ok(pair_after_v(c, x, move |c| c.float_new(y)))
});
cfa!(num_floor, |c, a, blk| { let f = rb_float(c, a.recv().v(c))?; let f = c.float_new(f); flo_floor::call(c, f, &a.vals(c), Blk::NONE) });
cfa!(num_ceil, |c, a, blk| { let f = rb_float(c, a.recv().v(c))?; let f = c.float_new(f); flo_ceil::call(c, f, &a.vals(c), Blk::NONE) });
cfa!(num_round, |c, a, blk| { let f = rb_float(c, a.recv().v(c))?; let f = c.float_new(f); flo_round::call(c, f, &a.vals(c), Blk::NONE) });
cfa!(num_truncate, |c, a, blk| { let f = rb_float(c, a.recv().v(c))?; let f = c.float_new(f); flo_truncate::call(c, f, &a.vals(c), Blk::NONE) });
cfa!(num_div, |c, a, blk| {
    if a.arg(0).v(c) == Value::fix(0) || funcall(c, Value::fix(0), s::eq, &[a.arg(0).v(c)], std::ptr::null())?.truthy() { return err(c, c.vm().c_zero_div_error.get(), "divided by 0"); }
    let q = funcall(c, a.recv().v(c), s::div, &[a.arg(0).v(c)], std::ptr::null())?;
    funcall(c, q, intern(b"floor"), &[], std::ptr::null())
});
cfa!(num_modulo, |c, a, blk| {
    let q = funcall(c, a.recv().v(c), intern(b"div"), &[a.arg(0).v(c)], std::ptr::null())?;
    let m = funcall(c, a.arg(0).v(c), s::mul, &[q], std::ptr::null())?;
    funcall(c, a.recv().v(c), s::minus, &[m], std::ptr::null())
});
cfa!(num_divmod, |c, a, blk| {
    let q = funcall(c, a.recv().v(c), intern(b"div"), &[a.arg(0).v(c)], std::ptr::null())?;
    pair_after(c, q, move |c| funcall(c, a.recv().v(c), s::modulo, &[a.arg(0).v(c)], std::ptr::null()))
});
/// [a, b()] with `a` in a slot while b is made.
#[inline(always)]
pub fn pair_after(c: &mut Ctx, a: Value, b: impl FnOnce(&mut Ctx) -> RV) -> RV {
    c.park(1, |c, q| { q.set(0, a); let b = b(c)?; Ok(c.ary_new_from(&[q.get(0), b])) })
}
/// pair_after for a second value that cannot fail (the Result's test changed Float#divmod's code: num_divmod +0.1 %).
#[inline(always)]
pub fn pair_after_v(c: &mut Ctx, a: Value, b: impl FnOnce(&mut Ctx) -> Value) -> Value {
    c.park_low(1, |c, q| { q.set(0, a); let b = b(c); c.ary_new_from(&[q.get(0), b]) })
}
fn cmp_zero(c: &mut Ctx, v: Value, op: Sym) -> Result<bool, Esc> {
    // respond_to may collect
    c.park(1, |c, p| {
        p.set(0, v);
        if !respond_to(c, p.get(0), op, true) { let cn = class_path(c, real_class_of(c, p.get(0))); return arg_err(c, format!("comparison of {} with 0 failed: unable to compare with zero", cn)); }
        Ok(funcall(c, p.get(0), op, &[Value::fix(0)], std::ptr::null())?.truthy())
    })
}
fn neg_int_p(c: &mut Ctx, v: Value) -> Result<bool, Esc> {
    if is_integer(v) { return Ok(if v.is_fixnum() { v.as_fix() < 0 } else { c.big(v).neg }); }
    cmp_zero(c, v, s::lt)
}
fn pos_int_p(c: &mut Ctx, v: Value) -> Result<bool, Esc> {
    if is_integer(v) { return Ok(if v.is_fixnum() { v.as_fix() > 0 } else { !c.big(v).neg }); }
    cmp_zero(c, v, s::gt)
}
cfa!(num_remainder, |c, a, blk| {
    // 0 x, 1 y, 2 z
    c.park(3, |c, p| {
        p.set(0, a.recv().v(c)); p.set(1, a.arg(0).v(c));
        if !is_kind_of(c, p.get(1), c.vm().c_numeric.get()) && !is_numeric(p.get(1)) {
            if !(p.get(1).is_heap() && respond_to(c, p.get(1), s::coerce, true)) { return coerce_fail(c, p.get(0), p.get(1), false); }
            let r = funcall(c, p.get(1), s::coerce, &[p.get(0)], std::ptr::null())?;
            if !is_array(r) || c.ary_len(r) != 2 { return type_err(c, "coerce must return [x, y]"); }
            p.set(0, c.ary_get(r, 0)); p.set(1, c.ary_get(r, 1));
        }
        let z = funcall(c, p.get(0), s::modulo, &[p.get(1)], std::ptr::null())?;
        p.set(2, z);
        let zz = funcall(c, p.get(2), s::eq, &[Value::fix(0)], std::ptr::null())?.truthy();
        if !zz && ((neg_int_p(c, p.get(0))? && pos_int_p(c, p.get(1))?) || (pos_int_p(c, p.get(0))? && neg_int_p(c, p.get(1))?)) {
            if is_float(p.get(1)) && float_val(p.get(1)).is_infinite() { return Ok(p.get(0)); }
            return funcall(c, p.get(2), s::minus, &[p.get(1)], std::ptr::null());
        }
        Ok(p.get(2))
    })
});
cfa!(num_fdiv, |c, a, blk| { let x = to_f(c, a.recv().v(c))?; let y = to_f(c, a.arg(0).v(c))?; Ok(c.float_new(x / y)) });
cfa!(num_quo, |c, a, blk| {
    if crate::builtins::complex::is_complex(c, a.recv().v(c)) { return funcall(c, a.recv().v(c), s::div, &[a.arg(0).v(c)], std::ptr::null()); }
    if is_float(a.arg(0).v(c)) { let x = to_f(c, a.recv().v(c))?; return Ok(c.float_new(x / float_val(a.arg(0).v(c)))); }
    let r = if is_integer(a.recv().v(c)) { crate::builtins::rational::rat_raw(c, a.recv().v(c), Value::fix(1)) }
        else if crate::builtins::rational::is_rational(c, a.recv().v(c)) { a.recv().v(c) }
        else if respond_to(c, a.recv().v(c), intern(b"to_r"), true) {
            let r = funcall(c, a.recv().v(c), intern(b"to_r"), &[], std::ptr::null())?;
            if !crate::builtins::rational::is_rational(c, r) { let cn = class_path(c, real_class_of(c, a.recv().v(c))); return type_err(c, format!("can't convert {} into Rational ({}#to_r gives {})", cn, cn, class_path(c, real_class_of(c, r)))); }
            r
        } else { return type_err(c, format!("can't convert {} into Rational", class_path(c, real_class_of(c, a.recv().v(c))))); };
    funcall(c, r, s::div, &[a.arg(0).v(c)], std::ptr::null())
});
cfa!(num_to_int, |c, a, blk| funcall(c, a.recv().v(c), s::to_i, &[], std::ptr::null()));
cfa!(num_numerator, |c, a, blk| { let r = funcall(c, a.recv().v(c), intern(b"to_r"), &[], std::ptr::null())?; funcall(c, r, intern(b"numerator"), &[], std::ptr::null()) });
cfa!(num_denominator, |c, a, blk| { let r = funcall(c, a.recv().v(c), intern(b"to_r"), &[], std::ptr::null())?; funcall(c, r, intern(b"denominator"), &[], std::ptr::null()) });
// num_sadded: Numerics have no singleton methods
cfa!(num_sadded, |c, a, blk| {
    let mid = if a.arg(0).v(c).is_sym() { a.arg(0).v(c).as_sym() } else { return type_err(c, "can't define singleton") };
    let k = singleton_class(c, a.recv().v(c));
    funcall(c, k, intern(b"remove_method"), &[a.arg(0).v(c)], std::ptr::null())?;
    type_err(c, format!("can't define singleton method \"{}\" for {}", crate::symbol::sym_str(mid), class_path(c, real_class_of(c, a.recv().v(c)))))
});
cfa!(num_real_p, |_c, a, blk| Ok(TRUE));
cfa!(num_finite_p, |_c, a, blk| Ok(TRUE));
cfa!(num_infinite_p, |_c, a, blk| Ok(NIL));
cfa!(num_eql, |c, a, blk| {
    if is_integer(a.recv().v(c)) { return int_eql::call(c, a.recv().v(c), &a.vals(c), Blk::NONE); }
    if real_class_of(c, a.recv().v(c)) != real_class_of(c, a.arg(0).v(c)) { return Ok(FALSE); }
    funcall(c, a.recv().v(c), s::eq, &[a.arg(0).v(c)], std::ptr::null())
});
cfa!(num_i, |c, a, blk| funcall(c, c.vm().main_obj.get(), intern(b"Complex"), &[Value::fix(0), a.recv().v(c)], std::ptr::null()));
cfa!(num_to_c, |c, a, blk| funcall(c, c.vm().main_obj.get(), intern(b"Complex"), &[a.recv().v(c), Value::fix(0)], std::ptr::null()));
cfa!(num_real, |c, a, blk| Ok(a.recv().v(c)));
cfa!(num_imag, |_c, a, blk| Ok(Value::fix(0)));
cfa!(num_conj, |c, a, blk| Ok(a.recv().v(c)));
cfa!(num_rect, |c, a, blk| Ok(c.ary_new_from(&[a.recv().v(c), Value::fix(0)])));
cfa!(num_arg, |c, a, blk| { let neg = funcall(c, a.recv().v(c), s::lt, &[Value::fix(0)], std::ptr::null())?; Ok(if neg.truthy() { c.float_new(std::f64::consts::PI) } else { Value::fix(0) }) });

/// Float constants that are not flonums: defined by builtins::init, which may allocate at boot.
pub const FLOAT_CONSTS: [(&str, f64); 5] = [("INFINITY", f64::INFINITY), ("NAN", f64::NAN), ("EPSILON", f64::EPSILON), ("MAX", f64::MAX), ("MIN", f64::MIN_POSITIVE)];
/// Defines the methods of Numeric `n`, Integer `k` and Float `f`.
pub fn init(c: &mut Ctx, n: Value, k: Value, f: Value) {
    define_cfunc(c, n, "step", num_step, -1);
    define_cfunc(c, n, "floor", num_floor, -1);
    define_cfunc(c, n, "ceil", num_ceil, -1);
    define_cfunc(c, n, "round", num_round, -1);
    define_cfunc(c, n, "truncate", num_truncate, -1);
    define_cfunc(c, n, "integer?", num_integer_p, 0);
    define_cfunc(c, n, "zero?", num_zero_p, 0);
    define_cfunc(c, n, "nonzero?", num_nonzero_p, 0);
    define_cfunc(c, n, "positive?", num_positive_p, 0);
    define_cfunc(c, n, "negative?", num_negative_p, 0);
    define_cfunc(c, n, "abs", num_abs, 0);
    define_cfunc(c, n, "magnitude", num_abs, 0);
    define_cfunc(c, n, "+@", num_uplus, 0);
    define_cfunc(c, n, "dup", num_uplus, 0);
    define_cfunc(c, n, "clone", num_clone, -1);
    define_cfunc(c, n, "-@", num_uminus, 0);
    define_cfunc(c, n, "coerce", num_coerce, 1);
    define_cfunc(c, n, "div", num_div, 1);
    define_cfunc(c, n, "modulo", num_modulo, 1);
    define_cfunc(c, n, "%", num_modulo, 1);
    define_cfunc(c, n, "divmod", num_divmod, 1);
    define_cfunc(c, n, "fdiv", num_fdiv, 1);
    define_cfunc(c, n, "remainder", num_remainder, 1);
    define_cfunc(c, n, "quo", num_quo, 1);
    define_cfunc(c, n, "to_int", num_to_int, 0);
    define_cfunc(c, n, "numerator", num_numerator, 0);
    define_cfunc(c, n, "denominator", num_denominator, 0);
    define_cfunc(c, n, "singleton_method_added", num_sadded, 1);
    define_cfunc(c, n, "real?", num_real_p, 0);
    define_cfunc(c, n, "finite?", num_finite_p, 0);
    define_cfunc(c, n, "infinite?", num_infinite_p, 0);
    define_cfunc(c, n, "eql?", num_eql, 1);
    // num_cmp: 0 for the same object, else nil
    define_cfunc(c, n, "<=>", |_c, s, a, _b| Ok(if s.get() == a[0].get() { Value::fix(0) } else { NIL }), 1);
    define_cfunc(c, n, "i", num_i, 0);
    define_cfunc(c, n, "to_c", num_to_c, 0);
    define_cfunc(c, n, "real", num_real, 0);
    define_cfunc(c, n, "imaginary", num_imag, 0);
    define_cfunc(c, n, "conjugate", num_conj, 0);
    crate::builtins::object::alias_builtin(c, n, "imag", "imaginary");
    crate::builtins::object::alias_builtin(c, n, "conj", "conjugate");
    define_cfunc(c, n, "rectangular", num_rect, 0);
    define_cfunc(c, n, "rect", num_rect, 0);
    define_cfunc(c, n, "arg", num_arg, 0);
    define_cfunc(c, n, "angle", num_arg, 0);
    define_cfunc(c, n, "phase", num_arg, 0);

    let d = |c: &mut Ctx, nm: &str, f: CFunc, a: i32| define_cfunc(c, k, nm, f, a);
    d(c, "+", int_plus, 1); d(c, "-", int_minus, 1); d(c, "*", int_mul, 1); d(c, "/", int_div, 1); d(c, "%", int_mod, 1);
    d(c, "modulo", int_mod, 1); d(c, "**", int_pow_m, 1); d(c, "pow", int_pow_m, -1); d(c, "-@", int_uminus, 0);
    d(c, "~", int_not, 0); d(c, "&", int_and, 1); d(c, "|", int_or, 1); d(c, "^", int_xor, 1); d(c, "<<", int_lshift, 1); d(c, ">>", int_rshift, 1);
    d(c, "[]", int_aref, -1); d(c, "==", int_eq, 1); d(c, "===", int_eq, 1); d(c, "<=>", int_cmp, 1);
    d(c, "<", int_lt, 1); d(c, "<=", int_le, 1); d(c, ">", int_gt, 1); d(c, ">=", int_ge, 1); d(c, "abs", int_abs, 0); crate::builtins::object::alias_builtin(c, k, "magnitude", "abs");
    d(c, "to_s", int_to_s, -1); crate::builtins::object::alias_builtin(c, k, "inspect", "to_s"); d(c, "to_f", int_to_f, 0); d(c, "to_i", int_to_i, 0); d(c, "to_int", int_to_i, 0);
    d(c, "chr", int_chr, -1); d(c, "ord", int_ord, 0); d(c, "times", int_times, 0); d(c, "upto", int_upto, 1); d(c, "downto", int_downto, 1);
    d(c, "succ", int_succ, 0); d(c, "next", int_succ, 0); d(c, "pred", int_pred, 0); d(c, "zero?", int_zero, 0); d(c, "even?", int_even, 0);
    d(c, "odd?", int_odd, 0); d(c, "divmod", int_divmod, 1);
    d(c, "div", int_idiv, 1); d(c, "fdiv", int_fdiv, 1); d(c, "remainder", int_remainder, 1); d(c, "gcd", int_gcd, 1); d(c, "lcm", int_lcm, 1);
    d(c, "round", int_round, -1); d(c, "floor", int_floor, -1); d(c, "ceil", int_ceil, -1); d(c, "truncate", int_truncate, -1);
    d(c, "digits", int_digits, -1); d(c, "bit_length", int_bit_length, 0); d(c, "size", int_size, 0);
    d(c, "coerce", int_coerce, 1); d(c, "allbits?", int_allbits, 1); d(c, "anybits?", int_anybits, 1); d(c, "nobits?", int_nobits, 1);
    d(c, "integer?", int_integer_p, 0); d(c, "ceildiv", int_ceildiv, 1); d(c, "gcdlcm", int_gcdlcm, 1);
    define_singleton_cfunc(c, k, "sqrt", int_s_sqrt, 1);
    define_singleton_cfunc(c, k, "try_convert", int_s_try_convert, 1);
    // rb_cmpint for the prelude's Comparable#==
    let im = c.vm().m_internal.get();
    define_singleton_cfunc(c, im, "__cmpint", |c, _s, a, _b| Ok(Value::fix(crate::builtins::array_methods::cmp_result(c, a[0].get(), NIL, NIL)?)), 1);
    // rb_undef_method(CLASS_OF(rb_cInteger / rb_cFloat), "new")
    for kk in [k, f] { let sk = singleton_class(c, kk); define_method_me(c, sk, s::new, new_me(s::new, sk, VISI_PUBLIC, MKind::Undef)); }

    let d = |c: &mut Ctx, nm: &str, fun: CFunc, a: i32| define_cfunc(c, f, nm, fun, a);
    d(c, "+", flo_plus, 1); d(c, "-", flo_minus, 1); d(c, "*", flo_mul, 1); d(c, "/", flo_div, 1); d(c, "%", flo_mod, 1); d(c, "modulo", flo_mod, 1);
    d(c, "**", flo_pow, 1); d(c, "-@", flo_uminus, 0); d(c, "==", flo_eq, 1); d(c, "===", flo_eq, 1); d(c, "eql?", flo_eql, 1);
    d(c, "<=>", flo_cmp, 1); d(c, "<", flo_lt, 1); d(c, "<=", flo_le, 1); d(c, ">", flo_gt, 1); d(c, ">=", flo_ge, 1);
    d(c, "to_s", flo_to_s, 0); crate::builtins::object::alias_builtin(c, f, "inspect", "to_s"); d(c, "to_i", flo_to_i, 0); d(c, "to_int", flo_to_i, 0);
    d(c, "abs", flo_abs, 0); crate::builtins::object::alias_builtin(c, f, "magnitude", "abs"); d(c, "nan?", flo_nan, 0); d(c, "infinite?", flo_infinite, 0); d(c, "finite?", flo_finite, 0);
    d(c, "zero?", flo_zero, 0); d(c, "positive?", flo_positive, 0); d(c, "negative?", flo_negative, 0); d(c, "divmod", flo_divmod, 1);
    d(c, "coerce", flo_coerce, 1); d(c, "hash", flo_hash, 0); d(c, "round", flo_round, -1); d(c, "floor", flo_floor, -1);
    d(c, "ceil", flo_ceil, -1); d(c, "truncate", flo_truncate, -1); d(c, "next_float", flo_next_float, 0); d(c, "prev_float", flo_prev_float, 0);
    d(c, "to_f", |_c, s, _a, _b| Ok(s.get()), 0);
    d(c, "fdiv", flo_div, 1);
    d(c, "quo", flo_div, 1);
    for (nm, v) in [("DIG", 15), ("MANT_DIG", 53), ("MAX_EXP", 1024), ("MIN_EXP", -1021), ("MAX_10_EXP", 308), ("MIN_10_EXP", -307), ("RADIX", 2)] {
        const_set(c, f, intern(nm.as_bytes()), Value::fix(v));
    }
}
