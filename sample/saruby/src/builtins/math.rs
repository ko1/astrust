// Math, on the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::builtins::kernel::class_name_for_err;
use crate::args::Rooted;
use crate::{cfa, cfa_pairs};
use crate::value::*;
use crate::vm::*;

/// rb_num_to_dbl (Get_Double): Integers and Floats directly, other Numerics by #to_f, the rest a TypeError.
pub fn num_to_dbl(c: &mut Ctx, v: Value) -> Result<f64, Esc> {
    if let Some(f) = c.num_to_f64(v) { return Ok(f); }
    if !v.is_heap() || !is_kind_of(c, v, c.vm().c_numeric.get()) {
        return type_err(c, format!("can't convert {} into Float", class_name_for_err(c, v)));
    }
    let cls = class_name_for_err(c, v);
    let r = funcall(c, v, crate::symbol::s::to_f, &[], std::ptr::null())?;
    if let Some(f) = c.num_to_f64(r).filter(|_| crate::object::is_float(r)) { return Ok(f); }
    type_err(c, format!("can't convert {} into Float ({}#to_f gives {})", cls, cls, class_name_for_err(c, r)))
}
pub fn domain_err<T>(c: &mut Ctx, nm: &str) -> Result<T, Esc> { err(c, c.vm().c_math_domain_error.get(), format!("Numerical argument is out of domain - {}", nm)) }
/// get_double_rshift: a huge positive Bignum as (its top bits as a double, the bits shifted out)
fn dbl_rshift(c: &mut Ctx, v: Value) -> Result<(f64, i64), Esc> {
    if crate::object::is_bignum(v) && !c.big(v).neg {
        let n = c.big(v).bit_length() as i64;
        if n >= 1024 { let sh = n - 53; return Ok((c.big(v).shr(sh as usize).to_f64(), sh)); }
    }
    Ok((num_to_dbl(c, v)?, 0))
}

macro_rules! m1 { ($name:ident, $f:expr, $dom:expr, $nm:expr) => {
    cfa!($name, |c, a, _b| {
        let x = num_to_dbl(c, a.arg(0).v(c))?;
        if !$dom(x) { return domain_err(c, $nm); }
        Ok(c.float_new($f(x)))
    });
}; }
fn any(_: f64) -> bool { true }
m1!(m_sin, f64::sin, any, "sin"); m1!(m_cos, f64::cos, any, "cos"); m1!(m_tan, f64::tan, any, "tan");
m1!(m_asin, f64::asin, |x: f64| (-1.0..=1.0).contains(&x) || x.is_nan(), "asin"); m1!(m_acos, f64::acos, |x: f64| (-1.0..=1.0).contains(&x) || x.is_nan(), "acos");
m1!(m_atan, f64::atan, any, "atan"); m1!(m_exp, f64::exp, any, "exp");
// rb_math_sqrt: a Complex by its absolute value
cfa!(m_sqrt, |c, a, _b| {
    // a zero (-0.0 too) is 0.0
    if !crate::builtins::complex::is_complex(c, a.arg(0).v(c)) {
        let x = num_to_dbl(c, a.arg(0).v(c))?;
        if !(x >= 0.0 || x.is_nan()) { return domain_err(c, "sqrt"); }
        let r = x.sqrt();
        return Ok(c.float_new(if r == 0.0 { 0.0 } else { r }));
    }
    let (re, im) = crate::builtins::complex::cpx_parts(c, a.arg(0).v(c));
    // re / im parked: lt, to_f and abs run Ruby code
    c.park(2, |c, p| {
        p.set(0, re); p.set(1, im);
        let neg = if crate::object::is_float(p.get(1)) { crate::heap::float_val(p.get(1)).is_sign_negative() } else { funcall(c, p.get(1), crate::symbol::s::lt, &[Value::fix(0)], std::ptr::null())?.truthy() };
        let r = num_to_dbl(c, p.get(0))?;
        let av = funcall(c, a.arg(0).v(c), crate::symbol::intern(b"abs"), &[], std::ptr::null())?;
        let d = num_to_dbl(c, av)?;
        let i = ((d - r) / 2.0).sqrt();
        p.set(0, c.float_new(((d + r) / 2.0).sqrt()));
        let y = c.float_new(if neg { -i } else { i });
        Ok(crate::builtins::complex::cpx_raw(c, p.get(0), y))
    })
});
m1!(m_cbrt, f64::cbrt, any, "cbrt"); m1!(m_sinh, f64::sinh, any, "sinh"); m1!(m_cosh, f64::cosh, any, "cosh"); m1!(m_tanh, f64::tanh, any, "tanh");
m1!(m_asinh, f64::asinh, any, "asinh"); m1!(m_acosh, f64::acosh, |x: f64| x >= 1.0 || x.is_nan(), "acosh"); m1!(m_atanh, f64::atanh, |x: f64| (-1.0..=1.0).contains(&x) || x.is_nan(), "atanh");
cfa!(m_log2, |c, a, _b| {
    let (d, n) = dbl_rshift(c, a.arg(0).v(c))?;
    if d < 0.0 { return domain_err(c, "log2"); }
    Ok(c.float_new(if d == 0.0 { f64::NEG_INFINITY } else { d.log2() + n as f64 }))
});
cfa!(m_log10, |c, a, _b| {
    let (d, n) = dbl_rshift(c, a.arg(0).v(c))?;
    if d < 0.0 { return domain_err(c, "log10"); }
    Ok(c.float_new(if d == 0.0 { f64::NEG_INFINITY } else { d.log10() + n as f64 * 2f64.log10() }))
});
/// math_log_split
fn log_split(c: &mut Ctx, v: Value) -> Result<(f64, i64), Esc> {
    let (d, n) = dbl_rshift(c, v)?;
    if d < 0.0 { return domain_err(c, "log"); }
    Ok((d, n))
}
cfa!(m_log, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let (d, n) = log_split(c, a.arg(0).v(c))?;
    if a.len() == 2 {
        let (b, n2) = log_split(c, a.arg(1).v(c))?;
        if d == 0.0 { return Ok(c.float_new(if b != 0.0 { f64::NEG_INFINITY } else { f64::NAN })); }
        if b == 0.0 { return Ok(c.float_new(-0.0)); }
        return Ok(c.float_new(d.log2() / b.log2() + (n - n2) as f64 / b.log2()));
    }
    Ok(c.float_new(if d == 0.0 { f64::NEG_INFINITY } else { d.ln() + n as f64 * std::f64::consts::LN_2 }))
});
cfa!(m_log1p, |c, a, _b| {
    let (d, n) = dbl_rshift(c, a.arg(0).v(c))?;
    if n != 0 {
        let x1 = crate::builtins::numeric_methods::int_plus(c, a.arg(0).v(c), &[Value::fix(1)], Blk::NONE)?;
        let (d, n) = log_split(c, x1)?;
        return Ok(c.float_new(if d == 0.0 { f64::NEG_INFINITY } else { d.ln() + n as f64 * std::f64::consts::LN_2 }));
    }
    if d < -1.0 { return domain_err(c, "log1p"); }
    Ok(c.float_new(if d == -1.0 { f64::NEG_INFINITY } else { d.ln_1p() }))
});
cfa!(m_atan2, |c, a, _b| { let y = num_to_dbl(c, a.arg(0).v(c))?; let x = num_to_dbl(c, a.arg(1).v(c))?; Ok(c.float_new(y.atan2(x))) });
cfa!(m_hypot, |c, a, _b| { let y = num_to_dbl(c, a.arg(0).v(c))?; let x = num_to_dbl(c, a.arg(1).v(c))?; Ok(c.float_new(y.hypot(x))) });
cfa!(m_ldexp, |c, a, _b| {
    let y = num_to_dbl(c, a.arg(0).v(c))?;
    let x = crate::builtins::numeric_methods::num_to_int32(c, a.arg(1).v(c))?;
    Ok(c.float_new(crate::bignum::ldexp(y, x as i32)))
});
cfa!(m_frexp, |c, a, _b| {
    let x = num_to_dbl(c, a.arg(0).v(c))?;
    if x == 0.0 || !x.is_finite() { let f = c.float_new(x); return Ok(c.ary_new_from(&[f, Value::fix(0)])); }
    let e = x.abs().log2().floor() as i32 + 1;
    let f = c.float_new(x / 2f64.powi(e));
    Ok(c.ary_new_from(&[f, Value::fix(e as i64)]))
});

/// Defines the functions and constants of Math `m`.
pub fn init(c: &mut Ctx, m: impl crate::args::Rooted) {
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_module_function(c, m.v(c), n, f, a);
    cfa_pairs!(m_sin, m_cos, m_tan, m_asin, m_acos, m_atan, m_exp, m_sqrt, m_cbrt, m_sinh, m_cosh, m_tanh, m_asinh, m_acosh, m_atanh, m_log2, m_log10, m_log, m_atan2, m_hypot, m_ldexp, m_frexp, m_log1p);
    d(c, "sin", m_sin, 1); d(c, "cos", m_cos, 1); d(c, "tan", m_tan, 1); d(c, "asin", m_asin, 1); d(c, "acos", m_acos, 1); d(c, "atan", m_atan, 1);
    d(c, "exp", m_exp, 1); d(c, "sqrt", m_sqrt, 1); d(c, "cbrt", m_cbrt, 1); d(c, "sinh", m_sinh, 1); d(c, "cosh", m_cosh, 1); d(c, "tanh", m_tanh, 1);
    d(c, "asinh", m_asinh, 1); d(c, "acosh", m_acosh, 1); d(c, "atanh", m_atanh, 1); d(c, "log2", m_log2, 1); d(c, "log10", m_log10, 1); d(c, "log", m_log, -1);
    d(c, "atan2", m_atan2, 2); d(c, "hypot", m_hypot, 2); d(c, "ldexp", m_ldexp, 2); d(c, "frexp", m_frexp, 1); d(c, "log1p", m_log1p, 1);
    // both are flonums: nothing is allocated
    for (nm, v) in [("PI", std::f64::consts::PI), ("E", std::f64::consts::E)] {
        const_set(c, m.v(c), crate::symbol::intern(nm.as_bytes()), Value::flonum(v).expect("a flonum"));
    }
}
