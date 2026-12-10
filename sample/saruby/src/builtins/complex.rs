// Complex: real/imag are arbitrary real Numerics (Integer, Float, Rational, ...).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::args::Rooted;
use crate::builtins::kernel::*;
use crate::builtins::rational::*;
use crate::heap::obj_set_flags;
use crate::symbol::{intern, s};
use crate::object::*;
use crate::value::*;
use crate::vm::*;
use crate::cfa;

pub struct RComplex { pub re: Value, pub im: Value }
impl RData for RComplex {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.re); m.visit(&mut self.im); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

pub fn is_complex(c: &Ctx, v: Value) -> bool { c.data::<RComplex>(v).is_some() }
pub fn cpx_parts(c: &Ctx, v: Value) -> (Value, Value) { let r = c.data::<RComplex>(v).expect("a Complex"); (r.re, r.im) }
pub fn cpx_raw(c: &mut Ctx, re: Value, im: Value) -> Value {
    let k = c.vm().c_complex.get();
    let v = c.alloc_with(k, move || Body::Data(Box::new(RComplex { re, im })));
    obj_set_flags(v, FL_FROZEN);
    v
}
fn nul() -> Blk<'static> { Blk::NONE }

// ---- generic helpers (CRuby's f_add & co. with their shortcuts) -----------------------------

fn fz(v: Value) -> bool { v == Value::fix(0) }
// complex.c's shortcuts hold while the receiver's operator is the builtin (rb_method_basic_definition_p)
fn op_redef(x: Value, int_bit: u64, flo_bit: u64) -> bool {
    (is_integer(x) && crate::rt::redef(int_bit)) || (is_float(x) && crate::rt::redef(flo_bit))
}
fn f_add(c: &mut Ctx, x: Value, y: Value) -> RV {
    if op_redef(x, crate::rt::R_INT_PLUS, crate::rt::R_FLO_PLUS) { return funcall(c, x, s::plus, &[y], nul()); }
    if is_integer(x) { if fz(x) { return Ok(y); } if fz(y) { return Ok(x); } }
    else if (is_float(x) || is_rational(c, x)) && fz(y) { return Ok(x); }
    if x.is_fixnum() && y.is_fixnum() { return Ok(iadd(c, x, y)); }
    funcall(c, x, s::plus, &[y], nul())
}
fn f_sub(c: &mut Ctx, x: Value, y: Value) -> RV {
    if op_redef(x, crate::rt::R_INT_MINUS, crate::rt::R_FLO_MINUS) { return funcall(c, x, s::minus, &[y], nul()); }
    if fz(y) && (is_integer(x) || is_float(x) || is_rational(c, x)) { return Ok(x); }
    if x.is_fixnum() && y.is_fixnum() { return Ok(isub(c, x, y)); }
    funcall(c, x, s::minus, &[y], nul())
}
fn f_mul(c: &mut Ctx, x: Value, y: Value) -> RV {
    if op_redef(x, crate::rt::R_INT_MUL, crate::rt::R_FLO_MUL) { return funcall(c, x, s::mul, &[y], nul()); }
    if fz(y) && is_integer(x) { return Ok(Value::fix(0)); }
    if y == Value::fix(1) { return Ok(x); }
    if fz(x) && is_integer(y) { return Ok(Value::fix(0)); }
    if x == Value::fix(1) { return Ok(y); }
    if x.is_fixnum() && y.is_fixnum() { return Ok(imul(c, x, y)); }
    funcall(c, x, s::mul, &[y], nul())
}
fn f_quo(c: &mut Ctx, x: Value, y: Value) -> RV {
    if is_integer(x) || is_rational(c, x) {
        if is_float(y) { let d = float_val(y); let f = to_f64(c, x)?; return Ok(c.float_new(f / d)); }
        if is_integer(y) || is_rational(c, y) {
            // y parked: the Rational for x is allocated first
            return c.park(1, |c, p| { p.set(0, y); let xr = if is_integer(x) { rat_raw(c, x, Value::fix(1)) } else { x }; rat_div_v(c, xr, p.get(0)) });
        }
    }
    if is_float(x) && (is_integer(y) || is_float(y) || is_rational(c, y)) { let fx = float_val(x); let f = to_f64(c, y)?; return Ok(c.float_new(fx / f)); }
    funcall(c, x, intern(b"quo"), &[y], nul())
}
fn f_fdiv(c: &mut Ctx, x: Value, y: Value) -> RV { funcall(c, x, intern(b"fdiv"), &[y], nul()) }
fn f_neg(c: &mut Ctx, x: Value) -> RV {
    if is_integer(x) { return Ok(ineg(c, x)); }
    if is_float(x) { return Ok(c.float_new(-float_val(x))); }
    funcall(c, x, s::uminus, &[], nul())
}
fn f_abs(c: &mut Ctx, x: Value) -> RV {
    if is_integer(x) { return Ok(iabs(c, x)); }
    if is_float(x) { return Ok(c.float_new(float_val(x).abs())); }
    funcall(c, x, intern(b"abs"), &[], nul())
}
pub fn f_zero_p(c: &mut Ctx, x: Value) -> Result<bool, Esc> {
    if is_integer(x) { return Ok(fz(x)); }
    if is_float(x) { return Ok(float_val(x) == 0.0); }
    if is_rational(c, x) { return Ok(iszero(rat_parts(c, x).0)); }
    Ok(funcall(c, x, s::eq, &[Value::fix(0)], nul())?.truthy())
}
fn exact_zero(c: &Ctx, x: Value) -> bool { fz(x) || (is_rational(c, x) && iszero(rat_parts(c, x).0)) }
fn f_eqeq(c: &mut Ctx, x: Value, y: Value) -> Result<bool, Esc> {
    if x.is_fixnum() && y.is_fixnum() { return Ok(x == y); }
    Ok(funcall(c, x, s::eq, &[y], nul())?.truthy())
}
fn f_negative_p(c: &mut Ctx, x: Value) -> Result<bool, Esc> {
    if is_integer(x) { return Ok(isneg(c, x)); }
    if is_float(x) { return Ok(float_val(x) < 0.0); }
    if is_rational(c, x) { return Ok(isneg(c, rat_parts(c, x).0)); }
    Ok(funcall(c, x, s::lt, &[Value::fix(0)], nul())?.truthy())
}
fn f_signbit(c: &mut Ctx, x: Value) -> Result<bool, Esc> {
    if is_float(x) { let f = float_val(x); return Ok(!f.is_nan() && f.is_sign_negative()); }
    f_negative_p(c, x)
}
/// real (non-Complex) Numeric?
fn f_real_p(c: &mut Ctx, x: Value) -> Result<bool, Esc> {
    if is_integer(x) || is_float(x) || is_rational(c, x) { return Ok(true); }
    if is_complex(c, x) { return Ok(false); }
    Ok(funcall(c, x, intern(b"real?"), &[], nul())?.truthy())
}
fn k_numeric(c: &Ctx, x: Value) -> bool { is_integer(x) || is_float(x) || is_kind_of(c, x, c.vm().c_numeric.get()) }
fn rat_canon(c: &Ctx, x: Value) -> Value { if is_rational(c, x) { let (n, d) = rat_parts(c, x); if d == Value::fix(1) { return n; } } x }
fn to_f64(c: &mut Ctx, x: Value) -> Result<f64, Esc> { crate::builtins::numeric_methods::to_f(c, x) }

fn real_check(c: &mut Ctx, x: Value) -> RV {
    if is_integer(x) || is_float(x) || is_rational(c, x) { return Ok(x); }
    // x parked: f_zero_p / f_real_p may call Ruby
    c.park(1, |c, p| {
        p.set(0, x);
        if is_complex(c, p.get(0)) { let im = cpx_parts(c, p.get(0)).1; if f_zero_p(c, im)? { return Ok(cpx_parts(c, p.get(0)).0); } }
        if !k_numeric(c, p.get(0)) || !f_real_p(c, p.get(0))? { return type_err(c, "not a real"); }
        Ok(p.get(0))
    })
}
fn canonicalize(c: &mut Ctx, re: Value, im: Value) -> RV {
    let (rc, ic) = (is_complex(c, re), is_complex(c, im));
    if !rc && !ic { return Ok(cpx_raw(c, re, im)); }
    // 0 re, 1 im, 2 the new real part
    c.park(3, |c, p| {
        p.set(0, re); p.set(1, im);
        match (rc, ic) {
            (false, true) => { let ii = cpx_parts(c, p.get(1)).1; let r = f_sub(c, p.get(0), ii)?; p.set(2, r); let ir = cpx_parts(c, p.get(1)).0; let i = f_add(c, Value::fix(0), ir)?; Ok(cpx_raw(c, p.get(2), i)) }
            (true, false) => { let ri = cpx_parts(c, p.get(0)).1; let i = f_add(c, ri, p.get(1))?; let rr = cpx_parts(c, p.get(0)).0; Ok(cpx_raw(c, rr, i)) }
            _ => {
                let (rr, ii) = (cpx_parts(c, p.get(0)).0, cpx_parts(c, p.get(1)).1);
                let r = f_sub(c, rr, ii)?; p.set(2, r);
                let (ri, ir) = (cpx_parts(c, p.get(0)).1, cpx_parts(c, p.get(1)).0);
                let i = f_add(c, ri, ir)?;
                Ok(cpx_raw(c, p.get(2), i))
            }
        }
    })
}

pub fn polar(c: &mut Ctx, x: Value, y: Value) -> RV {
    // 0 x, 1 y, 2 the real part, 3 the imaginary part
    c.park(4, |c, p| {
        p.set(0, x); p.set(1, y);
        if f_zero_p(c, p.get(0))? || f_zero_p(c, p.get(1))? { let z = c.float_new(0.0); return Ok(cpx_raw(c, p.get(0), z)); }
        if is_float(p.get(1)) {
            let arg = float_val(p.get(1));
            if arg == std::f64::consts::PI { let re = f_neg(c, p.get(0))?; p.set(2, re); let im = c.float_new(0.0); return Ok(cpx_raw(c, p.get(2), im)); }
            else if arg == std::f64::consts::FRAC_PI_2 { let re = c.float_new(0.0); p.set(2, re); return Ok(cpx_raw(c, p.get(2), p.get(0))); }
            else if arg == -std::f64::consts::FRAC_PI_2 || arg == std::f64::consts::FRAC_PI_2 + std::f64::consts::PI { let re = c.float_new(0.0); p.set(2, re); let im = f_neg(c, p.get(0))?; return Ok(cpx_raw(c, p.get(2), im)); }
            else if is_float(p.get(0)) { let a = float_val(p.get(0)); let re = c.float_new(a * arg.cos()); p.set(2, re); let im = c.float_new(a * arg.sin()); return Ok(cpx_raw(c, p.get(2), im)); }
            else { let sn = c.float_new(arg.sin()); let im = f_mul(c, p.get(0), sn)?; p.set(3, im); let cs = c.float_new(arg.cos()); let re = f_mul(c, p.get(0), cs)?; return Ok(cpx_raw(c, re, p.get(3))); }
        }
        let a = to_f64(c, p.get(1))?;
        let cs = c.float_new(a.cos()); let re = f_mul(c, p.get(0), cs)?; p.set(2, re); let sn = c.float_new(a.sin()); let im = f_mul(c, p.get(0), sn)?;
        canonicalize(c, p.get(2), im)
    })
}
/// abs * exp(i * pi * ang)
pub fn polar_pi(c: &mut Ctx, abs: f64, ang: f64) -> Value {
    let fi = ang.trunc(); let fr = ang - fi;
    let pos = fr == 0.5;
    if pos || fr == -0.5 {
        let h = fi / 2.0;
        let mut a = abs;
        if ((h - h.trunc()) != fr) ^ pos { a = -a; }
        let z = c.float_new(0.0);
        return c.park_low(1, |c, p| { p.set(0, z); let i = c.float_new(a); cpx_raw(c, p.get(0), i) });
    }
    if fr == 0.0 {
        let h = fi / 2.0;
        return c.float_new(if h - h.trunc() != 0.0 { -abs } else { abs });
    }
    let t = std::f64::consts::PI * ang;
    let r = c.float_new(abs * t.cos());
    c.park_low(1, |c, p| { p.set(0, r); let i = c.float_new(abs * t.sin()); cpx_raw(c, p.get(0), i) })
}

// ---- arithmetic ----------------------------------------------------------------------------

fn coerce(c: &mut Ctx, s: Value, o: Value, op: Sym) -> RV { crate::builtins::numeric_methods::coerce_bin(c, s, o, op, false) }

/// plus / minus: `f` on both parts, or on the real part alone for a real operand
fn cpx_addsub(c: &mut Ctx, s: impl Rooted, o: impl Rooted, f: fn(&mut Ctx, Value, Value) -> RV, op: Sym) -> RV {
    if is_complex(c, o.v(c)) {
        return c.park(1, |c, p| {
            let (re, or) = (cpx_parts(c, s.v(c)).0, cpx_parts(c, o.v(c)).0);
            let r = f(c, re, or)?; p.set(0, r);
            let (im, oi) = (cpx_parts(c, s.v(c)).1, cpx_parts(c, o.v(c)).1);
            let i = f(c, im, oi)?;
            Ok(cpx_raw(c, p.get(0), i))
        });
    }
    if k_numeric(c, o.v(c)) && f_real_p(c, o.v(c))? {
        let re = cpx_parts(c, s.v(c)).0;
        let r = f(c, re, o.v(c))?;
        return c.park(1, |c, p| { p.set(0, r); let im = cpx_parts(c, s.v(c)).1; Ok(cpx_raw(c, p.get(0), im)) });
    }
    coerce(c, s.v(c), o.v(c), op)
}
cfa!(cpx_plus, |c, a, blk| cpx_addsub(c, a.recv(), a.arg(0), f_add, s::plus));
cfa!(cpx_minus, |c, a, blk| cpx_addsub(c, a.recv(), a.arg(0), f_sub, s::minus));
fn safe_mul(c: &mut Ctx, a: Value, b: Value, az: bool, bz: bool) -> RV {
    if !az && bz && is_float(a) { let v = float_val(a); if !v.is_nan() { return c.park(1, |c, p| { p.set(0, b); let a2 = c.float_new(if v.is_sign_negative() { -1.0 } else { 1.0 }); f_mul(c, a2, p.get(0)) }); } }
    if !bz && az && is_float(b) { let v = float_val(b); if !v.is_nan() { return c.park(1, |c, p| { p.set(0, a); let b2 = c.float_new(if v.is_sign_negative() { -1.0 } else { 1.0 }); f_mul(c, p.get(0), b2) }); } }
    f_mul(c, a, b)
}
fn comp_mul(c: &mut Ctx, ar: Value, ai: Value, br: Value, bi: Value) -> Result<(Value, Value), Esc> {
    // 0 ar, 1 ai, 2 br, 3 bi, 4 the real part, 5 the first product
    c.park(6, |c, p| {
        p.set(0, ar); p.set(1, ai); p.set(2, br); p.set(3, bi);
        let (arz, aiz, brz, biz) = (f_zero_p(c, p.get(0))?, f_zero_p(c, p.get(1))?, f_zero_p(c, p.get(2))?, f_zero_p(c, p.get(3))?);
        let x = safe_mul(c, p.get(0), p.get(2), arz, brz)?; p.set(5, x); let y = safe_mul(c, p.get(1), p.get(3), aiz, biz)?;
        let re = f_sub(c, p.get(5), y)?; p.set(4, re);
        let x = safe_mul(c, p.get(0), p.get(3), arz, biz)?; p.set(5, x); let y = safe_mul(c, p.get(1), p.get(2), aiz, brz)?;
        let im = f_add(c, p.get(5), y)?;
        Ok((p.get(4), im))
    })
}
fn cpx_mul_v(c: &mut Ctx, s: impl Rooted, o: impl Rooted) -> RV {
    if is_complex(c, o.v(c)) {
        let ((re, im), (or, oi)) = (cpx_parts(c, s.v(c)), cpx_parts(c, o.v(c)));
        let (r, i) = comp_mul(c, re, im, or, oi)?;
        return Ok(cpx_raw(c, r, i));
    }
    // CRuby's binary (gcc) evaluates f_complex_new2's arguments imaginary part first
    if k_numeric(c, o.v(c)) && f_real_p(c, o.v(c))? {
        return c.park(1, |c, p| {
            let im = cpx_parts(c, s.v(c)).1;
            let i = f_mul(c, im, o.v(c))?; p.set(0, i);
            let re = cpx_parts(c, s.v(c)).0;
            let r = f_mul(c, re, o.v(c))?;
            Ok(cpx_raw(c, r, p.get(0)))
        });
    }
    coerce(c, s.v(c), o.v(c), s::mul)
}
cfa!(cpx_mul, |c, a, blk| cpx_mul_v(c, a.recv(), a.arg(0)));
fn f_gt(c: &mut Ctx, x: Value, y: Value) -> Result<bool, Esc> {
    if x.is_fixnum() && y.is_fixnum() { return Ok(x.as_fix() > y.as_fix()); }
    Ok(funcall(c, x, s::gt, &[y], nul())?.truthy())
}
fn divide(c: &mut Ctx, s: impl Rooted, o: impl Rooted, fdiv: bool) -> RV {
    let func = if fdiv { f_fdiv } else { f_quo };
    if is_complex(c, o.v(c)) {
        // 0 ar, 1 ai, 2 br, 3 bi, 4 r, 5 n, 6 x, 7 y, 8 |br|
        return c.park(9, |c, p| {
            let ((ar, ai), (br, bi)) = (cpx_parts(c, s.v(c)), cpx_parts(c, o.v(c)));
            let flo = is_float(ar) || is_float(ai) || is_float(br) || is_float(bi);
            p.set(0, ar); p.set(1, ai); p.set(2, br); p.set(3, bi);
            let abr = f_abs(c, p.get(2))?; p.set(8, abr);
            let abi = f_abs(c, p.get(3))?;
            if f_gt(c, p.get(8), abi)? {
                let r = func(c, p.get(3), p.get(2))?; p.set(4, r);
                let rr = f_mul(c, p.get(4), p.get(4))?; let t = f_add(c, Value::fix(1), rr)?; let n = f_mul(c, p.get(2), t)?; p.set(5, n);
                let t = f_mul(c, p.get(1), p.get(4))?; let t = f_add(c, p.get(0), t)?; let x = func(c, t, p.get(5))?; p.set(6, x);
                let t = f_mul(c, p.get(0), p.get(4))?; let t = f_sub(c, p.get(1), t)?; let y = func(c, t, p.get(5))?; p.set(7, y);
            } else {
                let r = func(c, p.get(2), p.get(3))?; p.set(4, r);
                let rr = f_mul(c, p.get(4), p.get(4))?; let t = f_add(c, Value::fix(1), rr)?; let n = f_mul(c, p.get(3), t)?; p.set(5, n);
                let t = f_mul(c, p.get(0), p.get(4))?; let t = f_add(c, t, p.get(1))?; let x = func(c, t, p.get(5))?; p.set(6, x);
                let t = f_mul(c, p.get(1), p.get(4))?; let t = f_sub(c, t, p.get(0))?; let y = func(c, t, p.get(5))?; p.set(7, y);
            }
            let (x, y) = (p.get(6), p.get(7));
            Ok(if flo { cpx_raw(c, x, y) } else { cpx_raw(c, rat_canon(c, x), rat_canon(c, y)) })
        });
    }
    if k_numeric(c, o.v(c)) && f_real_p(c, o.v(c))? {
        return c.park(1, |c, p| {
            let ar = cpx_parts(c, s.v(c)).0;
            let x = func(c, ar, o.v(c))?; p.set(0, x);
            let ai = cpx_parts(c, s.v(c)).1;
            let y = func(c, ai, o.v(c))?;
            Ok(cpx_raw(c, rat_canon(c, p.get(0)), rat_canon(c, y)))
        });
    }
    coerce(c, s.v(c), o.v(c), if fdiv { intern(b"fdiv") } else { intern(b"quo") })
}
cfa!(cpx_div, |c, a, blk| divide(c, a.recv(), a.arg(0), false));
cfa!(cpx_fdiv, |c, a, blk| divide(c, a.recv(), a.arg(0), true));
cfa!(cpx_uminus, |c, a, blk| {
    let re = cpx_parts(c, a.recv().v(c)).0;
    let r = f_neg(c, re)?;
    c.park(1, |c, p| { p.set(0, r); let im = cpx_parts(c, a.recv().v(c)).1; let i = f_neg(c, im)?; Ok(cpx_raw(c, p.get(0), i)) })
});

fn num_pow(c: &mut Ctx, x: Value, y: Value) -> RV { funcall(c, x, s::pow, &[y], nul()) }
fn zero_for(c: &mut Ctx, x: Value) -> Value { if is_float(x) { c.float_new(0.0) } else if is_rational(c, x) { rat_raw(c, Value::fix(0), Value::fix(1)) } else { Value::fix(0) } }
fn pow_special_angle(c: &mut Ctx, s: impl Rooted, o: Value) -> Result<Option<Value>, Esc> {
    if !is_integer(o) { return Ok(None); }
    // 0 x, 1 zx, 2 a temporary, 3 -imag, 4 o
    c.park(5, |c, p| {
        p.set(4, o);
        let re_of = |c: &Ctx| cpx_parts(c, s.v(c)).0;
        let im_of = |c: &Ctx| cpx_parts(c, s.v(c)).1;
        let mut dir;
        let im = im_of(c);
        if f_zero_p(c, im)? { p.set(0, re_of(c)); dir = 0; }
        else if f_zero_p(c, re_of(c))? { p.set(0, im_of(c)); dir = 2; }
        else if { let (re, im) = (re_of(c), im_of(c)); f_eqeq(c, re, im)? } { p.set(0, re_of(c)); dir = 1; }
        else {
            let im = im_of(c);
            let ni = f_neg(c, im)?; p.set(3, ni);
            let re = re_of(c);
            if f_eqeq(c, re, p.get(3))? { p.set(0, im_of(c)); dir = 3; } else { return Ok(None); }
        }
        if f_negative_p(c, p.get(0))? { let nx = f_neg(c, p.get(0))?; p.set(0, nx); dir += 4; }
        let zx = if dir % 2 == 0 { num_pow(c, p.get(0), p.get(4))? } else {
            let two_x = f_mul(c, Value::fix(2), p.get(0))?;
            let sq = funcall(c, two_x, s::mul, &[p.get(0)], nul())?; p.set(2, sq);
            let half = idiv(c, p.get(4), Value::fix(2));
            let mut z = num_pow(c, p.get(2), half)?;
            if iodd(c, p.get(4)) { z = funcall(c, z, s::mul, &[p.get(0)], nul())?; }
            z
        };
        p.set(1, zx);
        const DIRS: [[i32; 2]; 8] = [[1, 0], [1, 1], [0, 1], [-1, 1], [-1, 0], [-1, -1], [0, -1], [1, -1]];
        let dm = imul(c, Value::fix(dir), p.get(4)); let zd = imod(c, dm, Value::fix(8)).as_fix() as usize;
        let pick = |c: &mut Ctx, k: i32| -> RV { match k { 0 => Ok(zero_for(c, p.get(1))), 1 => Ok(p.get(1)), _ => f_neg(c, p.get(1)) } };
        let zr = pick(c, DIRS[zd][0])?; p.set(2, zr);
        let zi = pick(c, DIRS[zd][1])?;
        Ok(Some(cpx_raw(c, p.get(2), zi)))
    })
}
fn cpx_abs_v(c: &mut Ctx, s: impl Rooted) -> RV {
    let re = cpx_parts(c, s.v(c)).0;
    if f_zero_p(c, re)? {
        let im = cpx_parts(c, s.v(c)).1;
        let a = f_abs(c, im)?;
        let (re, im) = cpx_parts(c, s.v(c));
        return if is_float(re) && !is_float(im) { let f = to_f64(c, a)?; Ok(c.float_new(f)) } else { Ok(a) };
    }
    let im = cpx_parts(c, s.v(c)).1;
    if f_zero_p(c, im)? {
        let re = cpx_parts(c, s.v(c)).0;
        let a = f_abs(c, re)?;
        let (re, im) = cpx_parts(c, s.v(c));
        return if !is_float(re) && is_float(im) { let f = to_f64(c, a)?; Ok(c.float_new(f)) } else { Ok(a) };
    }
    let re = cpx_parts(c, s.v(c)).0;
    let x = to_f64(c, re)?;
    let im = cpx_parts(c, s.v(c)).1;
    let y = to_f64(c, im)?;
    Ok(c.float_new(x.hypot(y)))
}
fn cpx_arg_v(c: &mut Ctx, s: impl Rooted) -> RV {
    let im = cpx_parts(c, s.v(c)).1;
    let y = to_f64(c, im)?;
    let re = cpx_parts(c, s.v(c)).0;
    let x = to_f64(c, re)?;
    Ok(c.float_new(y.atan2(x)))
}
cfa!(cpx_pow, |c, a, blk| {
    let slf = a.recv();
    // the exponent: the Integer of a Rational with denominator 1, the real part of a Complex with an exact zero imaginary part
    let oe = |c: &Ctx| {
        let o = a.arg(0).read(c);
        if is_rational(c, o.v()) && rat_parts(c, o.v()).1 == Value::fix(1) { return rat_parts(c, o.v()).0; }
        if is_complex(c, o.v()) { let (or, oi) = cpx_parts(c, o.v()); if exact_zero(c, oi) { return or; } }
        o.v()
    };
    if k_numeric(c, a.arg(0).v(c)) && exact_zero(c, a.arg(0).v(c)) { return Ok(cpx_raw(c, Value::fix(1), Value::fix(0))); }
    if oe(c) == Value::fix(1) { let (re, im) = cpx_parts(c, slf.v(c)); return Ok(cpx_raw(c, re, im)); }
    let o = oe(c);
    if let Some(r) = pow_special_angle(c, slf, o)? { return Ok(r); }
    if is_complex(c, oe(c)) {
        // 0 or, 1 oi, 2 theta, 3 ln r, 4 exp, 5 a temporary
        return c.park(6, |c, p| {
            let (or, oi) = cpx_parts(c, oe(c)); p.set(0, or); p.set(1, oi);
            let r = cpx_abs_v(c, slf)?; p.set(5, r);
            let theta = cpx_arg_v(c, slf)?; p.set(2, theta);
            let f = to_f64(c, p.get(5))?; let lr = c.float_new(f.ln()); p.set(3, lr);
            let t1 = f_mul(c, p.get(0), p.get(3))?; p.set(5, t1); let t2 = f_mul(c, p.get(1), p.get(2))?; let e = f_sub(c, p.get(5), t2)?;
            let f = to_f64(c, e)?; let nr = c.float_new(f.exp()); p.set(4, nr);
            let t1 = f_mul(c, p.get(2), p.get(0))?; p.set(5, t1); let t2 = f_mul(c, p.get(1), p.get(3))?; let nt = f_add(c, p.get(5), t2)?;
            polar(c, p.get(4), nt)
        });
    }
    if oe(c).is_fixnum() {
        let mut n = oe(c).as_fix();
        // 0 base, 1 xr, 2 xi, 3 zr, 4 zi, 5 a temporary
        return c.park(6, |c, p| {
            p.set(0, slf.v(c));
            if n < 0 { let b = f_quo(c, Value::fix(1), p.get(0))?; p.set(0, b); n = -n; }
            let on = Value::fix(n);
            let (xr0, xi0) = if is_complex(c, p.get(0)) { cpx_parts(c, p.get(0)) } else { (p.get(0), Value::fix(0)) };
            p.set(1, xr0); p.set(2, xi0); p.set(3, xr0); p.set(4, xi0);
            if f_zero_p(c, p.get(2))? { let z = num_pow(c, p.get(3), on)?; p.set(3, z); }
            else if f_zero_p(c, p.get(1))? {
                let z = num_pow(c, p.get(4), on)?; p.set(4, z);
                if n & 2 != 0 { let z = f_neg(c, p.get(4))?; p.set(4, z); }
                if n & 1 == 0 { let (zr, zi) = (p.get(3), p.get(4)); p.set(3, zi); p.set(4, zr); }
            } else {
                n -= 1;
                while n > 0 {
                    while n % 2 == 0 {
                        let a1 = f_mul(c, p.get(1), p.get(1))?; p.set(5, a1);
                        let a2 = f_mul(c, p.get(2), p.get(2))?; let tmp = f_sub(c, p.get(5), a2)?; p.set(5, tmp);
                        let t = f_mul(c, Value::fix(2), p.get(1))?; let xi = f_mul(c, t, p.get(2))?; p.set(2, xi);
                        p.set(1, p.get(5)); n /= 2;
                    }
                    let (r, i) = comp_mul(c, p.get(3), p.get(4), p.get(1), p.get(2))?; p.set(3, r); p.set(4, i);
                    n -= 1;
                }
            }
            Ok(cpx_raw(c, p.get(3), p.get(4)))
        });
    }
    if k_numeric(c, oe(c)) && f_real_p(c, oe(c))? {
        if is_integer(oe(c)) && !oe(c).is_fixnum() && c.vm().verbose.get() != NIL {
            // rb_warn: the Ruby caller's position
            let loc = crate::vm::backtrace_lines(c, 0).first().map(|l| l.split(":in ").next().unwrap_or("").to_string()).unwrap_or_default();
            crate::builtins::kernel::warning_write(c, format!("{}: warning: in a**b, b may be too big\n", loc).as_bytes())?;
        }
        return c.park(3, |c, p| {
            let r = cpx_abs_v(c, slf)?; p.set(0, r);
            let theta = cpx_arg_v(c, slf)?; p.set(1, theta);
            let nr = num_pow(c, p.get(0), oe(c))?; p.set(2, nr);
            let nt = f_mul(c, p.get(1), oe(c))?;
            polar(c, p.get(2), nt)
        });
    }
    coerce(c, slf.v(c), oe(c), s::pow)
});

cfa!(cpx_eq, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if is_complex(c, o.v(c)) {
        let (re, or) = (cpx_parts(c, slf.v(c)).0, cpx_parts(c, o.v(c)).0);
        if !f_eqeq(c, re, or)? { return Ok(FALSE); }
        let (im, oi) = (cpx_parts(c, slf.v(c)).1, cpx_parts(c, o.v(c)).1);
        return Ok(Value::bool(f_eqeq(c, im, oi)?));
    }
    if k_numeric(c, o.v(c)) && f_real_p(c, o.v(c))? {
        let re = cpx_parts(c, slf.v(c)).0;
        if !f_eqeq(c, re, o.v(c))? { return Ok(FALSE); }
        let im = cpx_parts(c, slf.v(c)).1;
        return Ok(Value::bool(f_zero_p(c, im)?));
    }
    let r = funcall(c, o.v(c), s::eq, &[slf.v(c)], nul())?; Ok(Value::bool(r.truthy()))
});
cfa!(cpx_cmp, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if !k_numeric(c, o.v(c)) {
        if o.v(c).is_heap() && respond_to(c, o.v(c), s::coerce, true) && !is_string(o.v(c)) {
            return match funcall(c, o.v(c), s::coerce, &[slf.v(c)], nul()) {
                Ok(r) if is_array(r) && c.ary_len(r) == 2 => { let (x, y) = (c.ary(r)[0], c.ary(r)[1]); funcall(c, x, s::cmp, &[y], nul()) }
                Ok(_) => Ok(NIL), Err(_) => { c.esc = EscKind::None; Ok(NIL) } };
        }
        return Ok(NIL);
    }
    let im = cpx_parts(c, slf.v(c)).1;
    if !f_zero_p(c, im)? { return Ok(NIL); }
    if is_complex(c, o.v(c)) {
        let oi = cpx_parts(c, o.v(c)).1;
        if f_zero_p(c, oi)? { let (re, or) = (cpx_parts(c, slf.v(c)).0, cpx_parts(c, o.v(c)).0); return funcall(c, re, s::cmp, &[or], nul()); }
        return Ok(NIL);
    }
    let re = cpx_parts(c, slf.v(c)).0;
    funcall(c, re, s::cmp, &[o.v(c)], nul())
});
cfa!(cpx_coerce, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if is_complex(c, o.v(c)) { return Ok(c.ary_new_from(&[o.v(c), slf.v(c)])); }
    if k_numeric(c, o.v(c)) && f_real_p(c, o.v(c))? { let x = cpx_raw(c, o.v(c), Value::fix(0)); return Ok(c.ary_new_from(&[x, slf.v(c)])); }
    type_err(c, format!("{} can't be coerced into Complex", class_name_for_err(c, o.v(c))))
});

// ---- accessors / predicates -----------------------------------------------------------------

cfa!(cpx_real, |c, a, blk| Ok(cpx_parts(c, a.recv().v(c)).0));
cfa!(cpx_imag, |c, a, blk| Ok(cpx_parts(c, a.recv().v(c)).1));
cfa!(cpx_abs, |c, a, blk| cpx_abs_v(c, a.recv()));
cfa!(cpx_abs2, |c, a, blk| {
    let re = cpx_parts(c, a.recv().v(c)).0; let x = f_mul(c, re, re)?;
    c.park(1, |c, p| { p.set(0, x); let im = cpx_parts(c, a.recv().v(c)).1; let y = f_mul(c, im, im)?; f_add(c, p.get(0), y) })
});
cfa!(cpx_arg, |c, a, blk| cpx_arg_v(c, a.recv()));
cfa!(cpx_rect, |c, a, blk| { let (re, im) = cpx_parts(c, a.recv().v(c)); Ok(c.ary_new_from(&[re, im])) });
cfa!(cpx_polar_m, |c, a, blk| { let r = cpx_abs_v(c, a.recv())?; crate::builtins::numeric_methods::pair_after(c, r, move |c| cpx_arg_v(c, a.recv())) });
cfa!(cpx_conj, |c, a, blk| {
    let im = cpx_parts(c, a.recv().v(c)).1; let i = f_neg(c, im)?;
    let re = cpx_parts(c, a.recv().v(c)).0; Ok(cpx_raw(c, re, i))
});
cfa!(cpx_real_p, |c, a, blk| Ok(FALSE));
fn f_finite(c: &mut Ctx, x: Value) -> Result<bool, Esc> {
    if is_integer(x) || is_rational(c, x) { return Ok(true); }
    if is_float(x) { return Ok(float_val(x).is_finite()); }
    Ok(funcall(c, x, intern(b"finite?"), &[], nul())?.truthy())
}
fn f_infinite(c: &mut Ctx, x: Value) -> Result<bool, Esc> {
    if is_integer(x) || is_rational(c, x) { return Ok(false); }
    if is_float(x) { return Ok(float_val(x).is_infinite()); }
    Ok(funcall(c, x, intern(b"infinite?"), &[], nul())?.truthy())
}
cfa!(cpx_finite_p, |c, a, blk| {
    let re = cpx_parts(c, a.recv().v(c)).0;
    if !f_finite(c, re)? { return Ok(FALSE); }
    let im = cpx_parts(c, a.recv().v(c)).1; Ok(Value::bool(f_finite(c, im)?))
});
cfa!(cpx_infinite_p, |c, a, blk| {
    let re = cpx_parts(c, a.recv().v(c)).0;
    if f_infinite(c, re)? { return Ok(Value::fix(1)); }
    let im = cpx_parts(c, a.recv().v(c)).1; Ok(if f_infinite(c, im)? { Value::fix(1) } else { NIL })
});
cfa!(cpx_hash, |c, a, blk| {
    let re = cpx_parts(c, a.recv().v(c)).0; let hr = crate::hash::key_hash(c, re)?;
    let im = cpx_parts(c, a.recv().v(c)).1;
    let h = crate::astrust::hash_merge(hr, crate::hash::key_hash(c, im)? ^ 0x436f);
    Ok(Value::fix((h >> 2) as i64))
});
cfa!(cpx_eql, |c, a, blk| {
    let (slf, o) = (a.recv(), a.arg(0));
    if !is_complex(c, o.v(c)) { return Ok(FALSE); }
    let (re, im) = cpx_parts(c, slf.v(c)); let (or, oi) = cpx_parts(c, o.v(c));
    if real_class_of(c, re) != real_class_of(c, or) || real_class_of(c, im) != real_class_of(c, oi) { return Ok(FALSE); }
    cpx_eq::call(c, slf.v(c), &a.vals(c), Blk::NONE)
});

/// x.to_s as a String (rb_String): another class is a TypeError, not a crash on a non-String
fn part_to_s(c: &mut Ctx, x: Value) -> Result<String, Esc> {
    // x parked: the error message names its class after the to_s call
    c.park(1, |c, p| {
        p.set(0, x);
        let v = funcall(c, x, s::to_s, &[], nul())?;
        if !is_string(v) {
            let (k, r) = (class_name_for_err(c, p.get(0)), class_name_for_err(c, v));
            return type_err(c, format!("can't convert {} into String ({}#to_s gives {})", k, k, r));
        }
        Ok(String::from_utf8_lossy(c.str_bytes(v)).into_owned())
    })
}
fn format(c: &mut Ctx, s: impl Rooted, insp: bool) -> Result<String, Esc> {
    let re = cpx_parts(c, s.v(c)).0;
    let mut out = if insp { inspect_str(c, re)? } else { part_to_s(c, re)? };
    let im = cpx_parts(c, s.v(c)).1;
    let neg = f_signbit(c, im)?;
    out.push(if neg { '-' } else { '+' });
    let im = cpx_parts(c, s.v(c)).1;
    let ai = f_abs(c, im)?;
    let t = if insp { inspect_str(c, ai)? } else { part_to_s(c, ai)? };
    out.push_str(&t);
    if !t.as_bytes().last().map(|b| b.is_ascii_digit()).unwrap_or(false) { out.push('*'); }
    out.push('i');
    Ok(out)
}
cfa!(cpx_to_s, |c, a, blk| { let t = format(c, a.recv(), false)?; Ok(c.str_new_enc(t.as_bytes(), if t.is_ascii() { ENC_ASCII } else { ENC_UTF8 })) });
cfa!(cpx_inspect, |c, a, blk| { let t = format(c, a.recv(), true)?; Ok(c.str_new_enc(format!("({})", t).as_bytes(), if t.is_ascii() { ENC_ASCII } else { ENC_UTF8 })) });

fn range_err_conv<T>(c: &mut Ctx, s: impl Rooted, into: &str) -> Result<T, Esc> {
    let t = format(c, s, false)?;
    err(c, c.vm().c_range_error.get(), format!("can't convert {} into {}", t, into))
}
/// k_exact_zero_p: not a Float, and == 0
fn k_exact_zero(c: &mut Ctx, x: Value) -> Result<bool, Esc> { Ok(!is_float(x) && f_zero_p(c, x)?) }
cfa!(cpx_to_i, |c, a, blk| {
    let im = cpx_parts(c, a.recv().v(c)).1;
    if !k_exact_zero(c, im)? { return range_err_conv(c, a.recv(), "Integer"); }
    let re = cpx_parts(c, a.recv().v(c)).0;
    funcall(c, re, s::to_i, &[], nul())
});
cfa!(cpx_to_f, |c, a, blk| {
    let im = cpx_parts(c, a.recv().v(c)).1;
    if !k_exact_zero(c, im)? { return range_err_conv(c, a.recv(), "Float"); }
    let re = cpx_parts(c, a.recv().v(c)).0;
    funcall(c, re, s::to_f, &[], nul())
});
cfa!(cpx_to_r, |c, a, blk| {
    let im = cpx_parts(c, a.recv().v(c)).1;
    if !(is_float(im) && float_val(im) == 0.0) && !k_exact_zero(c, im)? {
        // the imaginary part's #to_r may still be an exact zero
        let im = cpx_parts(c, a.recv().v(c)).1;
        let r = if im.is_heap() && respond_to(c, im, intern(b"to_r"), true) { let im = cpx_parts(c, a.recv().v(c)).1; funcall(c, im, intern(b"to_r"), &[], nul())? } else { NIL };
        if r == NIL || !k_exact_zero(c, r)? { return range_err_conv(c, a.recv(), "Rational"); }
    }
    let re = cpx_parts(c, a.recv().v(c)).0;
    funcall(c, re, intern(b"to_r"), &[], nul())
});
cfa!(cpx_rationalize, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    let im = cpx_parts(c, a.recv().v(c)).1;
    if !k_exact_zero(c, im)? { return range_err_conv(c, a.recv(), "Rational"); }
    let re = cpx_parts(c, a.recv().v(c)).0;
    funcall(c, re, intern(b"rationalize"), &a.vals(c), nul())
});
cfa!(cpx_to_c, |c, a, blk| Ok(a.recv().v(c)));
cfa!(cpx_denominator, |c, a, blk| {
    let re = cpx_parts(c, a.recv().v(c)).0;
    let x = funcall(c, re, intern(b"denominator"), &[], nul())?;
    c.park(1, |c, p| {
        p.set(0, x);
        let im = cpx_parts(c, a.recv().v(c)).1;
        let b = funcall(c, im, intern(b"denominator"), &[], nul())?;
        funcall(c, p.get(0), intern(b"lcm"), &[b], nul())
    })
});
cfa!(cpx_numerator, |c, a, blk| {
    // 0 the common denominator, 1 the real part, 2 the imaginary numerator
    c.park(3, |c, p| {
        let cd = cpx_denominator::call(c, a.recv().v(c), &[], nul())?; p.set(0, cd);
        let re = cpx_parts(c, a.recv().v(c)).0;
        let rn = funcall(c, re, intern(b"numerator"), &[], nul())?; p.set(1, rn);
        let re = cpx_parts(c, a.recv().v(c)).0;
        let rd = funcall(c, re, intern(b"denominator"), &[], nul())?;
        let q = funcall(c, p.get(0), s::div, &[rd], nul())?; let r = f_mul(c, p.get(1), q)?; p.set(1, r);
        let im = cpx_parts(c, a.recv().v(c)).1;
        let inn = funcall(c, im, intern(b"numerator"), &[], nul())?; p.set(2, inn);
        let im = cpx_parts(c, a.recv().v(c)).1;
        let id = funcall(c, im, intern(b"denominator"), &[], nul())?;
        let q = funcall(c, p.get(0), s::div, &[id], nul())?; let i = f_mul(c, p.get(2), q)?;
        Ok(cpx_raw(c, p.get(1), i))
    })
});

// ---- construction ---------------------------------------------------------------------------

cfa!(s_rect, |c, a, blk| {
    a.check_argc(c, 1, 2)?;
    let re = real_check(c, a.arg(0).v(c))?;
    c.park(1, |c, p| {
        p.set(0, re);
        let im = if a.len() > 1 { real_check(c, a.arg(1).v(c))? } else { Value::fix(0) };
        Ok(cpx_raw(c, p.get(0), im))
    })
});
cfa!(s_polar, |c, a, blk| {
    a.check_argc(c, 1, 2)?;
    let abs = real_check(c, a.arg(0).v(c))?;
    c.park(1, |c, p| {
        p.set(0, abs);
        let arg = if a.len() > 1 { real_check(c, a.arg(1).v(c))? } else { Value::fix(0) };
        polar(c, p.get(0), arg)
    })
});
fn is_imag_unit(b: u8) -> bool { matches!(b, b'i' | b'I' | b'j' | b'J') }
/// one real number token at b[i..]: returns value (Integer/Float/Rational) and advances i.
fn read_real(c: &mut Ctx, b: &[u8], i: &mut usize, cut: &mut bool) -> Result<Option<Value>, Esc> {
    let st = *i; let mut j = *i;
    if j < b.len() && (b[j] == b'+' || b[j] == b'-') { j += 1; }
    let body = j;
    let digits = |b: &[u8], j: &mut usize| -> bool { let s0 = *j; while *j < b.len() && (b[*j].is_ascii_digit() || (b[*j] == b'_' && *j > s0 && *j + 1 < b.len() && b[*j + 1].is_ascii_digit())) { *j += 1; } *j > s0 };
    let mut flo = false; let mut rat = false;
    let ip = digits(b, &mut j);
    if j < b.len() && b[j] == b'.' && j + 1 < b.len() && b[j + 1].is_ascii_digit() { j += 1; digits(b, &mut j); flo = true; }
    else if !ip { return Ok(None); }
    let exp = |b: &[u8], j: &mut usize| -> bool {
        if *j + 1 < b.len() && (b[*j] == b'e' || b[*j] == b'E') {
            let mut k = *j + 1; if k < b.len() && (b[k] == b'+' || b[k] == b'-') { k += 1; }
            let s0 = k; while k < b.len() && b[k].is_ascii_digit() { k += 1; }
            if k > s0 { *j = k; return true; }
        }
        false
    };
    if exp(b, &mut j) { flo = true; }
    // "1e+" / "1e-": the dangling exponent is eaten, the value is a Float, and nothing after it is read
    else if j + 1 < b.len() && matches!(b[j], b'e' | b'E') && matches!(b[j + 1], b'+' | b'-') { j += 2; flo = true; *cut = true; }
    if !*cut && j < b.len() && b[j] == b'/' && j + 1 < b.len() && b[j + 1].is_ascii_digit() {
        j += 1; digits(b, &mut j); rat = true; flo = false;   // "1.5/2" is Rational(3, 4)
    }
    let _ = body;
    let j2 = if *cut { j - 2 } else { j };
    let txt: String = b[st..j2].iter().filter(|&&ch| ch != b'_').map(|&ch| ch as char).collect();
    *i = j;
    let v = if flo { c.float_new(txt.parse::<f64>().unwrap_or(0.0)) }
        else if rat { match parse_rational(c, txt.as_bytes(), true, true)? { Some(r) => r, None => return Ok(None) } }
        else { big_to_int(c, &txt) };
    Ok(Some(v))
}
fn big_to_int(c: &mut Ctx, t: &str) -> Value { c.big_to_value(crate::bignum::BigInt::parse(t, 10).unwrap_or(crate::bignum::BigInt::zero())) }
fn ws(b: &[u8], mut i: usize) -> usize { while i < b.len() && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) { i += 1; } i }
/// Returns (value, fully_ok)
fn parse_complex(c: &mut Ctx, b: &[u8]) -> Result<(Value, bool), Esc> {
    let zero = Value::fix(0);
    let mut i = ws(b, 0);
    let sign_unit = |b: &[u8], i: usize| -> Option<(i64, usize)> {
        let mut k = i; let mut sg = 1;
        if k < b.len() && (b[k] == b'+' || b[k] == b'-') { if b[k] == b'-' { sg = -1; } k += 1; }
        if k < b.len() && is_imag_unit(b[k]) { Some((sg, k + 1)) } else { None }
    };
    let fin = |i: usize| ws(b, i) == b.len();
    if let Some((sg, k)) = sign_unit(b, i) { return Ok((cpx_raw(c, zero, Value::fix(sg)), fin(k))); }
    let mut cut = false;
    let Some(n1) = read_real(c, b, &mut i, &mut cut)? else { return Ok((cpx_raw(c, zero, zero), false)) };
    if cut { return Ok((cpx_raw(c, n1, zero), false)); }
    if i < b.len() && is_imag_unit(b[i]) { i += 1; return Ok((cpx_raw(c, zero, n1), fin(i))); }
    // n1 parked while the second number is read
    c.park(1, |c, p| {
        p.set(0, n1);
        if i < b.len() && b[i] == b'@' {
            let mut k = i + 1;
            let mut cut2 = false; let Some(n2) = read_real(c, b, &mut k, &mut cut2)? else { return Ok((cpx_raw(c, p.get(0), zero), false)) };
            let r = polar(c, p.get(0), n2)?;
            return Ok((r, fin(k)));
        }
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            if let Some((sg, k)) = sign_unit(b, i) { return Ok((cpx_raw(c, p.get(0), Value::fix(sg)), fin(k))); }
            let mut k = i;
            let mut cut2 = false; let Some(n2) = read_real(c, b, &mut k, &mut cut2)? else { return Ok((cpx_raw(c, p.get(0), zero), false)) };
            if k < b.len() && !cut2 && is_imag_unit(b[k]) { return Ok((cpx_raw(c, p.get(0), n2), fin(k + 1))); }
            return Ok((cpx_raw(c, p.get(0), zero), false));
        }
        Ok((cpx_raw(c, p.get(0), zero), fin(i)))
    })
}
cfa!(str_to_c, |c, a, blk| {
    let e = c.str_enc(a.recv().v(c));
    if !crate::builtins::encoding::ascii_compat(e) { return err(c, c.vm().c_compat_error.get(), format!("ASCII incompatible encoding: {}", crate::builtins::encoding::enc_name(e))); }
    let b = c.str_bytes(a.recv().v(c)).to_vec();
    Ok(parse_complex(c, &b)?.0)
});
fn str_to_c_strict(c: &mut Ctx, v: Value, raise: bool) -> RV {
    let e = c.str_enc(v);
    if !crate::builtins::encoding::ascii_compat(e) { return err(c, c.vm().c_compat_error.get(), format!("ASCII incompatible encoding: {}", crate::builtins::encoding::enc_name(e))); }
    let b = c.str_bytes(v).to_vec();
    if b.contains(&0) { if raise { return arg_err(c, "string contains null byte"); } return Ok(NIL); }
    // v parked: parsing allocates, and the message names v
    c.park(1, |c, p| {
        p.set(0, v);
        let (r, ok) = parse_complex(c, &b)?;
        if !ok { if !raise { return Ok(NIL); } let ins = inspect_str(c, p.get(0))?; return arg_err(c, format!("invalid value for convert(): {}", ins)); }
        Ok(r)
    })
}
fn convert(c: &mut Ctx, a1: Value, a2: Option<Value>, raise: bool) -> RV {
    if a1 == NIL || a2 == Some(NIL) { if !raise { return Ok(NIL); } return type_err(c, "can't convert nil into Complex"); }
    // 0 a1, 1 a2, 2 the real part
    c.park(3, |c, p| {
        p.set(0, a1);
        let has2 = a2.is_some();
        if let Some(x) = a2 { p.set(1, x); }
        if is_string(p.get(0)) { let r = str_to_c_strict(c, p.get(0), raise)?; if r == NIL { return Ok(NIL); } p.set(0, r); }
        if has2 && is_string(p.get(1)) { let r = str_to_c_strict(c, p.get(1), raise)?; if r == NIL { return Ok(NIL); } p.set(1, r); }
        if is_complex(c, p.get(0)) { let (re, im) = cpx_parts(c, p.get(0)); if exact_zero(c, im) { p.set(0, re); } }
        if has2 && is_complex(c, p.get(1)) { let (re, im) = cpx_parts(c, p.get(1)); if exact_zero(c, im) { p.set(1, re); } }
        if is_complex(c, p.get(0)) && (!has2 || exact_zero(c, p.get(1))) { return Ok(p.get(0)); }
        if !has2 {
            if k_numeric(c, p.get(0)) && !f_real_p(c, p.get(0))? { return Ok(p.get(0)); }
            if !k_numeric(c, p.get(0)) {
                let r: RV = (|| {
                    if p.get(0).is_heap() && respond_to(c, p.get(0), intern(b"to_c"), true) {
                        let r = funcall(c, p.get(0), intern(b"to_c"), &[], nul())?;
                        if is_complex(c, r) { return Ok(r); }
                        let cn = class_name_for_err(c, p.get(0));
                        return type_err(c, format!("can't convert {} into Complex ({}#to_c gives {})", cn, cn, class_name_for_err(c, r)));
                    }
                    type_err(c, format!("can't convert {} into Complex", class_name_for_err(c, p.get(0))))
                })();
                return match r { Err(e) => { if !raise && c.esc == EscKind::Raise { c.esc = EscKind::None; return Ok(NIL); } Err(e) } ok => ok };
            }
        } else {
            if k_numeric(c, p.get(0)) && k_numeric(c, p.get(1)) && (!f_real_p(c, p.get(0))? || !f_real_p(c, p.get(1))?) {
                let iu = cpx_raw(c, Value::fix(0), Value::fix(1));
                let m = funcall(c, p.get(1), s::mul, &[iu], nul())?;
                return funcall(c, p.get(0), s::plus, &[m], nul());
            }
        }
        if has2 { let x = p.get(1); if !raise && !is_integer(x) && !is_float(x) && !is_rational(c, x) { return Ok(NIL); } }
        let re = real_check(c, p.get(0))?; p.set(2, re);
        let im = if has2 { real_check(c, p.get(1))? } else { Value::fix(0) };
        canonicalize(c, p.get(2), im)
    })
}
cfa!(k_complex, |c, a, blk| {
    let (n, raise) = kw_exception(c, &a.vals(c))?;
    let a = a.first_n(n);
    a.check_argc(c, 1, 2)?;
    convert(c, a.arg(0).v(c), a.get(1).map(|x| x.v(c)), raise)
});

// ---- Numeric side ---------------------------------------------------------------------------

cfa!(num_to_c, |c, a, blk| Ok(cpx_raw(c, a.recv().v(c), Value::fix(0))));
cfa!(num_i, |c, a, blk| Ok(cpx_raw(c, Value::fix(0), a.recv().v(c))));
cfa!(num_polar, |c, a, blk| {
    let x = funcall(c, a.recv().v(c), intern(b"abs"), &[], nul())?;
    crate::builtins::numeric_methods::pair_after(c, x, move |c| funcall(c, a.recv().v(c), intern(b"arg"), &[], nul()))
});
cfa!(num_abs2, |c, a, blk| funcall(c, a.recv().v(c), s::mul, &[a.recv().v(c)], nul()));
cfa!(flo_arg, |c, a, blk| {
    let f = float_val(a.recv().v(c));
    if f.is_nan() { return Ok(a.recv().v(c)); }
    Ok(if f.is_sign_negative() { c.float_new(std::f64::consts::PI) } else { Value::fix(0) })
});
cfa!(nil_to_c, |c, a, blk| Ok(cpx_raw(c, Value::fix(0), Value::fix(0))));

/// Boot: defines Complex (returned) and the conversions on the other classes.
pub fn init(c: &mut Ctx) -> Value {
    let vmr = c.vm();
    let k = define_class(c, "Complex", vmr.c_numeric.get());
    class_set_alloc(c, k, AllocKind::None);
    let sk = singleton_class(c, k);
    define_method_me(c, sk, s::new, new_me(s::new, sk, VISI_PUBLIC, MKind::Undef));
    define_singleton_cfunc(c, k, "rect", s_rect, -1);
    define_singleton_cfunc(c, k, "rectangular", s_rect, -1);
    define_singleton_cfunc(c, k, "polar", s_polar, -1);
    let d = |c: &mut Ctx, nm: &str, f: CFunc, ar: i32| define_cfunc(c, k, nm, f, ar);
    d(c, "+", cpx_plus, 1); d(c, "-", cpx_minus, 1); d(c, "*", cpx_mul, 1); d(c, "/", cpx_div, 1); d(c, "quo", cpx_div, 1);
    d(c, "fdiv", cpx_fdiv, 1); d(c, "**", cpx_pow, 1); d(c, "-@", cpx_uminus, 0); d(c, "==", cpx_eq, 1); d(c, "<=>", cpx_cmp, 1);
    d(c, "coerce", cpx_coerce, 1); d(c, "real", cpx_real, 0); d(c, "imaginary", cpx_imag, 0); d(c, "imag", cpx_imag, 0);
    d(c, "abs", cpx_abs, 0); d(c, "magnitude", cpx_abs, 0); d(c, "abs2", cpx_abs2, 0); d(c, "arg", cpx_arg, 0); d(c, "angle", cpx_arg, 0);
    d(c, "phase", cpx_arg, 0); d(c, "rectangular", cpx_rect, 0); d(c, "rect", cpx_rect, 0); d(c, "polar", cpx_polar_m, 0);
    d(c, "conjugate", cpx_conj, 0); d(c, "conj", cpx_conj, 0); d(c, "real?", cpx_real_p, 0); d(c, "finite?", cpx_finite_p, 0);
    d(c, "infinite?", cpx_infinite_p, 0); d(c, "hash", cpx_hash, 0); d(c, "eql?", cpx_eql, 1); d(c, "to_s", cpx_to_s, 0);
    d(c, "inspect", cpx_inspect, 0); d(c, "to_i", cpx_to_i, 0); d(c, "to_f", cpx_to_f, 0); d(c, "to_r", cpx_to_r, 0);
    d(c, "rationalize", cpx_rationalize, -1); d(c, "to_c", cpx_to_c, 0); d(c, "numerator", cpx_numerator, 0);
    d(c, "denominator", cpx_denominator, 0);
    define_private_cfunc(c, k, "marshal_dump", |c, s, _a, _b| { let (re, im) = cpx_parts(c, s.get()); Ok(c.ary_new_from(&[re, im])) }, 0);
    for nm in ["%", "<", "<=", ">", ">=", "between?", "clamp", "div", "divmod", "floor", "ceil", "modulo", "remainder",
               "round", "step", "truncate", "i", "positive?", "negative?"] {
        let id = intern(nm.as_bytes());
        define_method_me(c, k, id, new_me(id, k, VISI_PUBLIC, MKind::Undef));
    }
    let iu = c.alloc(k, Body::Data(Box::new(RComplex { re: Value::fix(0), im: Value::fix(1) })));
    obj_set_flags(iu, FL_FROZEN);
    const_set(c, k, intern(b"I"), iu);
    let n = vmr.c_numeric.get();
    define_cfunc(c, n, "to_c", num_to_c, 0);
    define_cfunc(c, n, "i", num_i, 0);
    define_cfunc(c, n, "polar", num_polar, 0);
    define_cfunc(c, n, "abs2", num_abs2, 0);
    define_cfunc(c, vmr.c_float.get(), "arg", flo_arg, 0);
    define_cfunc(c, vmr.c_float.get(), "angle", flo_arg, 0);
    define_cfunc(c, vmr.c_float.get(), "phase", flo_arg, 0);
    define_cfunc(c, vmr.c_nil.get(), "to_c", nil_to_c, 0);
    define_cfunc(c, vmr.c_string.get(), "to_c", str_to_c, 0);
    define_module_function(c, vmr.m_kernel.get(), "Complex", k_complex, -1);
    k
}
