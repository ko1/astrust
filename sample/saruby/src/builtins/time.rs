// Time: exact nanoseconds since the epoch (Integer or Rational), plus a zone mode.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::args::{Arg, Args, Rooted};
use crate::bignum::*;
use crate::slots::Slot;
use crate::cfa;
use crate::builtins::kernel::*;
use crate::builtins::rational::*;
use crate::string::expect_str;
use crate::symbol::{intern, s};
use crate::object::*;
use crate::value::*;
use crate::vm::*;
use std::cmp::Ordering;

pub const LOCAL: u8 = 0;
pub const UTC: u8 = 1;
pub const FIXED: u8 = 2;
pub const ZONE: u8 = 3;

/// LOCAL with `off` set: the system zone's offset / abbreviation / dst cached as CRuby's vtm (tm_got)
#[derive(Clone, Copy)]
pub struct RTime { pub w: Value, pub mode: u8, pub off: Value, pub zone: Value, pub dst: bool, pub init: bool }
impl RData for RTime {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.w); m.visit(&mut self.off); m.visit(&mut self.zone); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

const NS: i64 = 1_000_000_000;
fn ns() -> Value { Value::fix(NS) }
/// The state of Time `v`, by value (recipe pattern 15).
/// Its Values are valid only until the next `&mut Ctx` call: read what a later GC point needs again.
fn rt(c: &Ctx, v: Value) -> RTime { *c.data::<RTime>(v).expect("a Time") }
/// An immediate or a Slot, as one kind of root (an offset the caller may hold in either).
#[derive(Clone, Copy)]
enum Sx<'a> { I(Value), S(&'a Slot) }
impl Rooted for Sx<'_> { fn v(self, _: &Ctx) -> Value { match self { Sx::I(v) => v, Sx::S(s) => s.get() } } }
fn imm(v: Value) -> Sx<'static> { debug_assert!(!v.is_heap()); Sx::I(v) }
fn rt_mut(c: &mut Ctx, v: Value) -> &mut RTime { c.data_mut::<RTime>(v).expect("a Time") }
fn is_time(c: &Ctx, v: Value) -> bool { c.data::<RTime>(v).is_some() }
fn new_time(c: &mut Ctx, klass: Value, w: Value, mode: u8, off: Value) -> Value {
    c.alloc_with(klass, move || Body::Data(Box::new(RTime { w, mode, off, zone: NIL, dst: false, init: true })))
}
/// whole seconds of w (ns); a Fixnum w allocates nothing
fn secs_of(c: &mut Ctx, w: Value) -> Value {
    if w.is_fixnum() { return Value::fix(w.as_fix().div_euclid(NS)); }
    let x = ex_div(c, w, ns()); ex_floor(c, x)
}
/// a new Time at w in the same zone mode as src (zone objects are asked again)
fn copy_time(c: &mut Ctx, klass: Value, src: impl Rooted, w: Value) -> RV {
    let s = rt(c, src.v(c));
    let t = new_time(c, klass, w, s.mode, if s.mode == LOCAL { NIL } else { s.off });
    // src's zone read again: the Time allocation moved what the copy held
    if s.mode != ZONE { return Ok(t); }
    // t parked across the zone's calls (zone_localtime), then read again
    c.park(1, |c, p| { p.set(0, t); zone_localtime(c, p.get(0), rt(c, src.v(c)).zone)?; Ok(p.get(0)) })
}

// ---- timezone objects (local_to_utc / utc_to_local protocol) ---------------------------------

/// maybe_tzobj_p: anything but nil, an Integer or a String may be a zone object
fn maybe_tzobj_p(z: Value) -> bool { z != NIL && !is_integer(z) && !is_string(z) }
/// extract_time: the UTC seconds of a value returned by #local_to_utc
fn extract_time(c: &mut Ctx, v: Value) -> RV {
    if is_time(c, v) { let w = rt(c, v).w; return Ok(secs_of(c, w)); }
    let r = funcall(c, v, s::to_i, &[], std::ptr::null())?;
    crate::builtins::numeric_methods::rb_to_int(c, r)
}
/// extract_vtm: the wall clock seconds (as if UTC) of a value returned by #utc_to_local
fn extract_vtm(c: &mut Ctx, v: impl Rooted) -> RV {
    if is_time(c, v.v(c)) {
        let s = secs_of(c, rt(c, v.v(c)).w);
        return Ok(if rt(c, v.v(c)).mode == FIXED { ex_add(c, s, rt(c, v.v(c)).off) } else { s });
    }
    if is_integer(v.v(c)) { return Ok(v.v(c)); }
    let r = funcall(c, v.v(c), s::to_i, &[], std::ptr::null())?;
    crate::builtins::numeric_methods::rb_to_int(c, r)
}
fn zone_dst(c: &mut Ctx, zone: Value, tm: Value) -> Result<bool, Esc> {
    let Some(r) = crate::string::check_funcall_args(c, zone, intern(b"dst?"), &[tm])? else { return Ok(false) };
    Ok(r.truthy())
}
/// zone_localtime: t (whose w is UTC) to zone mode by zone.utc_to_local; false when zone has none
// slots: t zone secs tm local off (the zone's methods are Ruby calls)
fn zone_localtime(c: &mut Ctx, t: Value, zone: Value) -> Result<bool, Esc> {
    c.park(6, |c, p| {
        p.set(0, t); p.set(1, zone);
        p.set(2, secs_of(c, rt(c, p.get(0)).w));
        let w = ex_mul(c, p.get(2), ns());
        p.set(3, new_time(c, c.vm().c_time.get(), w, UTC, NIL));
        let Some(local) = crate::string::check_funcall_args(c, p.get(1), intern(b"utc_to_local"), &[p.get(3)])? else { return Ok(false) };
        p.set(4, local);
        let ls = extract_vtm(c, p.slot(4))?;
        p.set(5, ex_sub(c, ls, p.get(2)));
        validate_off(c, p.slot(5))?;
        let dst = zone_dst(c, p.get(1), p.get(3))?;
        let (off, zone) = (p.get(5), p.get(1));
        let r = rt_mut(c, p.get(0)); r.mode = ZONE; r.off = off; r.zone = zone; r.dst = dst;
        Ok(true)
    })
}
/// zone_timelocal: wall clock seconds l (+ subsec) in zone -> t by zone.local_to_utc; false when zone has none
// slots: t zone l sub tm u off
fn zone_timelocal(c: &mut Ctx, t: Value, zone: Value, l: Value, sub: Value) -> Result<bool, Esc> {
    c.park(7, |c, p| {
        p.set(0, t); p.set(1, zone); p.set(2, l); p.set(3, sub);
        let w = ex_mul(c, p.get(2), ns());
        p.set(4, new_time(c, c.vm().c_time.get(), w, UTC, NIL));
        let Some(utc) = crate::string::check_funcall_args(c, p.get(1), intern(b"local_to_utc"), &[p.get(4)])? else { return Ok(false) };
        p.set(5, extract_time(c, utc)?);
        p.set(6, ex_sub(c, p.get(2), p.get(5)));
        validate_off(c, p.slot(6))?;
        let dst = zone_dst(c, p.get(1), p.get(4))?;
        let x = ex_add(c, p.get(5), p.get(3)); let w = ex_mul(c, x, ns());
        let (off, zone) = (p.get(6), p.get(1));
        let r = rt_mut(c, p.get(0)); r.w = w; r.mode = ZONE; r.off = off; r.zone = zone; r.dst = dst;
        Ok(true)
    })
}
/// find_timezone: the class's .find_timezone(zone), or nil
fn find_timezone(c: &mut Ctx, t: impl Rooted, zone: impl Rooted) -> RV {
    let k = real_class_of(c, t.v(c));
    Ok(crate::string::check_funcall_args(c, k, intern(b"find_timezone"), &[zone.v(c)])?.unwrap_or(NIL))
}
/// the system zone's offset, dst and name cached in a LOCAL time (t is rooted by the caller)
fn cache_local(c: &mut Ctx, t: impl Rooted) {
    let r = rt(c, t.v(c));
    if r.mode != LOCAL || r.off != NIL { return; }
    let (o, d, z) = local_info(secs_floor(c, r.w));
    let zs = c.str_new_enc(z.as_bytes(), crate::object::ENC_ASCII);
    let r = rt_mut(c, t.v(c)); r.off = Value::fix(o); r.dst = d; r.zone = zs;
}
/// cache_local of a Time just made: parked meanwhile, and read again from its slot
fn cache_local_new(c: &mut Ctx, t: Value) -> Value {
    c.park_low(1, |c, p| { p.set(0, t); cache_local(c, p.slot(0)); p.get(0) })
}
/// (seconds, nanoseconds) of a Time (subnanosecond part dropped)
pub fn time_to_ns(c: &mut Ctx, v: Value) -> Option<(i64, i64)> {
    if !is_time(c, v) { return None; }
    let w = ex_floor(c, rt(c, v).w);
    let n: i128 = if w.is_fixnum() { w.as_fix() as i128 } else { return None };
    Some((n.div_euclid(NS as i128) as i64, n.rem_euclid(NS as i128) as i64))
}

// ---- calendar -------------------------------------------------------------------------------

fn days_from_civil(y: i128, m: i128, d: i128) -> i128 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}
fn civil_from_days(z: i128) -> (i128, i128, i128) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}
fn leap(y: i128) -> bool { y % 4 == 0 && (y % 100 != 0 || y % 400 == 0) }

/// `off` is a Fixnum, or nil when the offset is the Time's own `off` (vtm_off reads it: it may be a heap Value)
struct Vtm { year: i128, mon: i64, mday: i64, hour: i64, min: i64, sec: i64, wday: i64, yday: i64, isdst: bool, off: Value, zone: Option<String> }
fn vtm_off(c: &Ctx, t: impl Rooted, v: &Vtm) -> Value { if v.off == NIL { rt(c, t.v(c)).off } else { v.off } }

const CYCLE: i128 = 12622780800; // seconds in 400 Gregorian years
/// (gmtoff, isdst, abbreviation) of the system zone at UTC second t.
fn local_info(t: i128) -> (i64, bool, String) {
    let mut s2 = t;
    if !(-(1i128 << 40)..(1i128 << 40)).contains(&t) { s2 = 946684800 + (t - 946684800).rem_euclid(CYCLE); }
    crate::builtins::sys::local_tm(s2 as i64)
}
fn secs_floor(c: &mut Ctx, w: Value) -> i128 {
    if w.is_fixnum() { return w.as_fix().div_euclid(NS) as i128; }
    let f = secs_of(c, w);
    if f.is_fixnum() { f.as_fix() as i128 } else { c.to_big(f).to_string_radix(10).parse::<i128>().unwrap_or(if isneg(c, f) { i128::MIN / 4 } else { i128::MAX / 4 }) }
}
fn int_of(c: &mut Ctx, v: i128) -> Value { c.int_from_i128(v) }
fn i128_of(c: &Ctx, v: Value) -> i128 { if v.is_fixnum() { v.as_fix() as i128 } else { c.to_big(v).to_string_radix(10).parse::<i128>().unwrap_or(0) } }

// t's w and off are read from its Time where used (secs_floor allocates for a Rational w, and so do the sums)
fn vtm_of(c: &mut Ctx, t: impl Rooted) -> Vtm {
    let r = rt(c, t.v(c));
    let (off, isdst, zone) = match r.mode {
        UTC => (Value::fix(0), false, Some("UTC".to_string())),
        FIXED => (NIL, false, if is_string(r.zone) { Some(String::from_utf8_lossy(c.str_bytes(r.zone)).into_owned()) } else { None }),
        ZONE => (NIL, r.dst, None),
        _ if r.off != NIL => (NIL, r.dst, Some(String::from_utf8_lossy(c.str_bytes(r.zone)).into_owned())),
        _ => { let (o, d, z) = local_info(secs_floor(c, r.w)); (Value::fix(o), d, Some(z)) }
    };
    let v = Vtm { year: 0, mon: 0, mday: 0, hour: 0, min: 0, sec: 0, wday: 0, yday: 0, isdst, off, zone };
    let s = if rt(c, t.v(c)).w.is_fixnum() && vtm_off(c, t, &v).is_fixnum() {
        rt(c, t.v(c)).w.as_fix().div_euclid(NS) as i128 + vtm_off(c, t, &v).as_fix() as i128
    } else {
        let secs = ex_div(c, rt(c, t.v(c)).w, ns());
        let x = ex_add(c, secs, vtm_off(c, t, &v)); let local = ex_floor(c, x);
        i128_of(c, local)
    };
    let days = s.div_euclid(86400); let rem = s.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    let yday = days - days_from_civil(y, 1, 1) + 1;
    Vtm { year: y, mon: m as i64, mday: d as i64, hour: (rem / 3600) as i64, min: (rem / 60 % 60) as i64, sec: (rem % 60) as i64,
          wday: (days + 4).rem_euclid(7) as i64, yday: yday as i64, ..v }
}
fn timegm_fields(year: i128, mon: i64, mday: i64, hour: i64, min: i64, sec: i64) -> i128 {
    days_from_civil(year, mon as i128, mday as i128) * 86400 + hour as i128 * 3600 + min as i128 * 60 + sec as i128
}
/// local wall-clock seconds (as if UTC) -> UTC seconds
fn local_to_utc(l: i128, isdst: Option<bool>) -> i128 {
    let a = local_info(l - 86400).0 as i128;
    let b = local_info(l + 86400).0 as i128;
    if a == b { return l - a; }
    let ta = l - a; let tb = l - b;
    let (ia, ib) = (local_info(ta), local_info(tb));
    let va = ia.0 as i128 == a; let vb = ib.0 as i128 == b;
    if let Some(d) = isdst {
        if va && ia.1 == d && !(vb && ib.1 == d) { return ta; }
        if vb && ib.1 == d && !(va && ia.1 == d) { return tb; }
        if va && vb { return if d { ta.min(tb) } else { ta.max(tb) }; }
    }
    match (va, vb) { (true, true) => ta.max(tb), (true, false) => ta, (false, true) => tb, _ => ta }
}

// ---- conversions ----------------------------------------------------------------------------

/// CRuby's num_exact: Integer/Rational (canonical), Float exactly, else to_r / to_int.
fn num_exact(c: &mut Ctx, v: Value) -> RV {
    if is_integer(v) { return Ok(v); }
    if is_rational(c, v) { return Ok(ex_canon(c, v)); }
    if is_float(v) { let r = float_to_r(c, float_val(v))?; return Ok(ex_canon(c, r)); }
    crate::args::rooted(c, v, |c, v| num_exact_obj(c, v))
}
/// the object cases of num_exact: v is read again after each call into Ruby
fn num_exact_obj(c: &mut Ctx, v: impl Rooted) -> RV {
    if v.v(c) != NIL && !is_string(v.v(c)) && v.v(c).is_heap() {
        // rb_check_funcall: a respond_to_missing? / method_missing (a delegator) answers too
        if let Some(r) = crate::string::check_funcall(c, v.v(c), intern(b"to_r"))? {
            let ok = crate::args::rooted(c, r, |c, rr| -> RV {
                // to_int availability rejects non-Numeric objects that have a to_r (String, Time)
                if !funcall(c, v.v(c), s::respond_to_p, &[Value::sym(s::to_int), TRUE], std::ptr::null())?.truthy() { return Ok(UNDEF); }
                let r = rr.v(c);
                if is_integer(r) { return Ok(r); }
                if is_rational(c, r) { return Ok(ex_canon(c, r)); }
                Ok(UNDEF)
            })?;
            if ok != UNDEF { return Ok(ok); }
        } else if let Some(r) = crate::string::check_funcall(c, v.v(c), s::to_int)? {
            if is_integer(r) { return Ok(r); }
        }
    }
    let cn = if v.v(c) == NIL { "nil".to_string() } else if v.v(c) == TRUE { "true".to_string() } else if v.v(c) == FALSE { "false".to_string() } else { class_path(c, real_class_of(c, v.v(c))) };
    type_err(c, format!("can't convert {} into an exact number", cn))
}
fn str_to_inum(c: &mut Ctx, v: Value) -> RV {
    // v parked: the error message inspects it after the parse allocated
    c.park(1, |c, p| {
        p.set(0, v);
        let b = c.str_bytes(p.get(0)).to_vec();
        if !b.contains(&0) { if let Some(x) = crate::string::str_to_inum(c, &b, 10, true) { return Ok(x); } }
        let ins = inspect_str(c, p.get(0))?;
        arg_err(c, format!("invalid value for Integer(): {}", ins))
    })
}
fn obj2int(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    let v = if is_string(v) { str_to_inum(c, v)? } else { v };
    let i = crate::builtins::numeric_methods::num_to_long(c, v)?;
    if i < i32::MIN as i64 || i > i32::MAX as i64 { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'int'", i, if i < 0 { "small" } else { "big" })); }
    Ok(i)
}
fn obj2ubits(c: &mut Ctx, v: Value, bits: u32) -> Result<i64, Esc> {
    let i = obj2int(c, v)? as i32 as u32;
    if i & ((1u32 << bits) - 1) != i { return arg_err(c, "argument out of range"); }
    Ok(i as i64)
}
fn obj2vint(c: &mut Ctx, v: Value) -> RV { if is_string(v) { str_to_inum(c, v) } else { crate::builtins::numeric_methods::to_integer(c, v) } }
/// sec field and exact subsecond (fraction of a second); the subsecond is fresh: the caller roots it at once
fn obj2subsec(c: &mut Ctx, v: Value) -> Result<(i64, Value), Esc> {
    if v.is_fixnum() { return Ok((obj2ubits(c, v, 6)?, Value::fix(0))); }
    if is_string(v) { let i = str_to_inum(c, v)?; return Ok((obj2ubits(c, i, 6)?, Value::fix(0))); }
    // slots: x floor sub
    c.park(3, |c, p| {
        p.set(0, num_exact(c, v)?);
        p.set(1, ex_floor(c, p.get(0)));
        p.set(2, ex_sub(c, p.get(0), p.get(1)));
        let s2 = obj2ubits(c, p.get(1), 6)?;
        Ok((s2, p.get(2)))
    })
}
const MONTHS: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
fn month_arg(c: &mut Ctx, v: Value) -> Result<i64, Esc> {
    if v.is_fixnum() { return obj2ubits(c, v, 4); }
    // slots: v, its to_str
    c.park(2, |c, p| {
        p.set(0, v);
        if is_string(v) { p.set(1, v); } else if v.is_heap() && respond_to(c, v, s::to_str, true) { p.set(1, funcall(c, v, s::to_str, &[], std::ptr::null())?); }
        if is_string(p.get(1)) {
            let b = c.str_bytes(p.get(1));
            if b.len() == 3 { for (i, m) in MONTHS.iter().enumerate() { if m.as_bytes()[..3].eq_ignore_ascii_case(b) { return Ok(i as i64 + 1); } } }
            return obj2ubits(c, p.get(1), 4);
        }
        obj2ubits(c, p.get(0), 4)
    })
}

/// The calendar fields of Time.new / Time.local; the subsecond (an exact number, maybe heap) is in a slot of the caller's.
struct Fields { year: i128, mon: i64, mday: i64, hour: i64, min: i64, sec: i64, isdst: Option<bool> }
fn validate(c: &mut Ctx, a: &Fields, sub: impl Rooted) -> Result<(), Esc> {
    if a.mon < 1 || a.mon > 12 { return arg_err(c, "mon out of range"); }
    if a.mday < 1 || a.mday > 31 { return arg_err(c, "mday out of range"); }
    if a.hour < 0 || a.hour > 24 { return arg_err(c, "hour out of range"); }
    if a.min < 0 || a.min > if a.hour == 24 { 0 } else { 59 } { return arg_err(c, "min out of range"); }
    if a.sec < 0 || a.sec > if a.hour == 24 { 0 } else { 60 } { return arg_err(c, "sec out of range"); }
    if ex_cmp(c, sub.v(c), Value::fix(0)) == Ordering::Less || ex_cmp(c, sub.v(c), Value::fix(1)) != Ordering::Less { return arg_err(c, "subsecx out of range"); }
    Ok(())
}
fn normalize_mday(a: &mut Fields) {
    match a.mon {
        2 => { let m2 = if leap(a.year) { 29 } else { 28 }; if a.mday > m2 { a.mday -= m2; a.mon += 1; } }
        4 | 6 | 9 | 11 => if a.mday == 31 { a.mon += 1; a.mday = 1; },
        _ => {}
    }
}
fn year_i128(c: &mut Ctx, y: Value) -> Result<i128, Esc> {
    let y = obj2vint(c, y)?;
    if y.is_fixnum() { return Ok(y.as_fix() as i128); }
    match c.to_big(y).to_string_radix(10).parse::<i128>() { Ok(v) if v.abs() < (1i128 << 100) => Ok(v), _ => err(c, c.vm().c_range_error.get(), "year too big") }
}
/// Time.local / Time.utc argument forms; the subsecond is left in `sub`
fn time_arg(c: &mut Ctx, argv: Args, sub: &Slot) -> Result<Fields, Esc> {
    let n = argv.len();
    // the 10-argument form is sec, min, hour, mday, mon, year, wday, yday, isdst, zone
    if n != 10 && (n == 0 || n > 8) { return arg_err(c, format!("wrong number of arguments (given {}, expected 1..8)", n)); }
    let isdst = if n == 10 { Some(argv.arg(8).v(c).truthy()) } else { None };
    // field i (year, mon, mday, hour, min, sec, usec): nil and absent are the same
    let at = |i: usize| -> Option<Arg<'_>> { if n == 10 { if i < 6 { Some(argv.arg(5 - i)) } else { None } } else { argv.get(i) } };
    let nz = |c: &Ctx, i: usize| at(i).filter(|x| x.v(c) != NIL);
    let year = year_i128(c, at(0).map_or(NIL, |x| x.v(c)))?;
    let mon = match nz(c, 1) { None => 1, Some(x) => month_arg(c, x.v(c))? };
    let mday = match nz(c, 2) { None => 1, Some(x) => obj2ubits(c, x.v(c), 5)? };
    let mut a = Fields { year, mon, mday, hour: 0, min: 0, sec: 0, isdst };
    sub.set(Value::fix(0));
    normalize_mday(&mut a);
    a.hour = match nz(c, 3) { None => 0, Some(x) => obj2ubits(c, x.v(c), 5)? };
    a.min = match nz(c, 4) { None => 0, Some(x) => obj2ubits(c, x.v(c), 6)? };
    if nz(c, 6).is_some() && n == 7 {
        a.sec = match nz(c, 5) { None => 0, Some(x) => obj2ubits(c, x.v(c), 6)? };
        let u = at(6).map_or(NIL, |x| x.v(c));
        let u = if is_string(u) { str_to_inum(c, u)? } else { num_exact(c, u)? };
        sub.set(ex_div(c, u, Value::fix(1_000_000)));
    } else if let Some(x) = nz(c, 5) {
        let (s2, sb) = obj2subsec(c, x.v(c))?; a.sec = s2; sub.set(sb);
    }
    validate(c, &a, sub)?;
    Ok(a)
}
/// off and sub are rooted by the caller
fn args_to_w(c: &mut Ctx, a: &Fields, sub: impl Rooted, off: Option<impl Rooted>) -> Value {
    let l = timegm_fields(a.year, a.mon, a.mday, a.hour, a.min, a.sec);
    // the seconds allocate only for a huge year or a Rational offset
    let fix_secs = l.unsigned_abs() < 1 << 60 && off.is_none_or(|o| o.v(c).is_fixnum());
    if fix_secs && sub.v(c).is_fixnum() {
        let secs = match off { Some(o) => l - o.v(c).as_fix() as i128, None => local_to_utc(l, a.isdst) };
        return c.int_from_i128((secs + sub.v(c).as_fix() as i128) * NS as i128);
    }
    let secs = match off { Some(o) => { let x = int_of(c, l); ex_sub(c, x, o.v(c)) } None => int_of(c, local_to_utc(l, a.isdst)) };
    let x = ex_add(c, secs, sub.v(c)); ex_mul(c, x, ns())
}
fn t_mk(c: &mut Ctx, klass: Value, a: Args, utc: bool) -> RV {
    c.park(1, |c, p| {
        let f = time_arg(c, a, p.slot(0))?;
        if utc { let w = args_to_w(c, &f, p.slot(0), Some(imm(Value::fix(0)))); Ok(new_time(c, klass, w, UTC, NIL)) }
        else { let w = args_to_w(c, &f, p.slot(0), None::<Sx>); let t = new_time(c, klass, w, LOCAL, NIL); Ok(cache_local_new(c, t)) }
    })
}
cfa!(t_local, |c, a, _b| t_mk(c, a.recv().v(c), a, false));
cfa!(t_utc_s, |c, a, _b| t_mk(c, a.recv().v(c), a, true));

enum Off { Utc, Fixed(Value) }
/// CRuby's utc_offset_arg: None when not an offset spec.
fn utc_offset_arg(c: &mut Ctx, v: Value) -> Result<Option<Off>, Esc> {
    if is_integer(v) { return Ok(Some(Off::Fixed(v))); }
    if is_string(v) || (v.is_heap() && !is_kind_of(c, v, c.vm().c_numeric.get()) && respond_to(c, v, s::to_str, true)) {
        let sv = if is_string(v) { v } else { funcall(c, v, s::to_str, &[], std::ptr::null())? };
        let b = c.str_bytes(sv).to_vec();
        if b.contains(&0) { return null_byte_err(c); }   // StringValueCStr
        return Ok(utc_offset_bytes(&b));
    }
    if v == NIL { return Ok(None); }
    Ok(Some(Off::Fixed(num_exact(c, v)?)))
}
/// utc_offset_arg of a String's bytes (a Fixed offset is a Fixnum)
fn utc_offset_bytes(b: &[u8]) -> Option<Off> {
    let d2 = |i: usize| -> Option<i64> { if i + 1 < b.len() && b[i].is_ascii_digit() && b[i + 1].is_ascii_digit() { Some(((b[i] - b'0') * 10 + (b[i + 1] - b'0')) as i64) } else { None } };
    let (mut min, mut sec) = (None, None);
    match b.len() {
        1 => {
            let ch = b[0];
            if ch == b'Z' { return Some(Off::Utc); }
            let n = if (b'A'..=b'I').contains(&ch) { (ch - b'A' + 1) as i64 } else if (b'K'..=b'M').contains(&ch) { (ch - b'A') as i64 } else if (b'N'..=b'Y').contains(&ch) { b'M' as i64 - ch as i64 } else { return None };
            return Some(Off::Fixed(Value::fix(n * 3600)));
        }
        3 => { if b.eq_ignore_ascii_case(b"UTC") { return Some(Off::Utc); } }
        7 => { sec = Some(5); min = Some(3); }
        5 => { min = Some(3); }
        9 => { if b[6] != b':' || b[3] != b':' { return None; } sec = Some(7); min = Some(4); }
        6 => { if b[3] != b':' { return None; } min = Some(4); }
        _ => return None,
    }
    let mut n = 0;
    if let Some(si) = sec { match d2(si) { Some(x) if b[si] <= b'5' => n += x, _ => return None } }
    if let Some(mi) = min { match d2(mi) { Some(x) if b[mi] <= b'5' => n += x * 60, _ => return None } }
    if b[0] != b'+' && b[0] != b'-' { return None; }
    match d2(1) { Some(x) => n += x * 3600, None => return None }
    if b[0] == b'-' { if n == 0 { return Some(Off::Utc); } n = -n; }
    Some(Off::Fixed(Value::fix(n)))
}
#[cold] #[inline(never)]
fn null_byte_err<T>(c: &mut Ctx) -> Result<T, Esc> { arg_err(c, "string contains null byte") }
fn invalid_utc_offset<T>(c: &mut Ctx, v: Value) -> Result<T, Esc> {
    let s2 = if is_string(v) { inspect_str(c, v)? } else { inspect_str(c, v)? };
    arg_err(c, format!("\"+HH:MM\", \"-HH:MM\", \"UTC\" or \"A\"..\"I\",\"K\"..\"Z\" expected for utc_offset: {}", s2.trim_matches('"')))
}
fn validate_off(c: &mut Ctx, o: impl Rooted) -> Result<(), Esc> {
    if ex_cmp(c, o.v(c), Value::fix(-86400)) != Ordering::Greater || ex_cmp(c, o.v(c), Value::fix(86400)) != Ordering::Less { return arg_err(c, "utc_offset out of range"); }
    Ok(())
}
/// apply an `in:` / zone argument to an existing time
fn zonelocal(c: &mut Ctx, t: impl Rooted, zone: impl Rooted) -> Result<(), Esc> {
    if maybe_tzobj_p(zone.v(c)) && zone_localtime(c, t.v(c), zone.v(c))? { return Ok(()); }
    match utc_offset_arg(c, zone.v(c))? {
        Some(Off::Utc) => set_mode(c, t.v(c), UTC, NIL),
        // the offset (maybe a Rational) parked while it is validated
        Some(Off::Fixed(o)) => c.park(1, |c, p| { p.set(0, o); validate_off(c, p.slot(0))?; set_mode(c, t.v(c), FIXED, p.get(0)); Ok(()) })?,
        None => {
            let z = find_timezone(c, t, zone)?;
            if z == NIL { return invalid_utc_offset(c, zone.v(c)); }
            set_mode(c, t.v(c), UTC, NIL);
            if !zone_localtime(c, t.v(c), z)? { return invalid_utc_offset(c, zone.v(c)); }
        }
    }
    Ok(())
}

fn now_w(c: &mut Ctx) -> Value {
    let d = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    c.int_from_i128(d.as_secs() as i128 * NS as i128 + d.subsec_nanos() as i128)
}
cfa!(t_now, |c, a, _b| {
    let w = now_w(c);
    let t = new_time(c, a.recv().v(c), w, LOCAL, NIL);
    match a.kw(c) { Some(kw) => in_zone(c, t, kw), None => Ok(t) }
});
/// a new Time t with the `in:` of keywords h applied (t parked across the zone's calls)
#[cold]
#[inline(never)]
fn in_zone(c: &mut Ctx, t: Value, h: impl Rooted) -> RV {
    // slots: t, the zone
    c.park(2, |c, p| {
        p.set(0, t);
        if let Some(z) = crate::hash::hash_get_opt(c, h.v(c), sym_value("in"))? { if z != NIL { p.set(1, z); zonelocal(c, p.slot(0), p.slot(1))?; } }
        Ok(p.get(0))
    })
}
fn get_scale(c: &mut Ctx, unit: Value) -> Result<i64, Esc> {
    if unit.is_sym() {
        match crate::symbol::sym_str(unit.as_sym()).as_str() {
            "millisecond" => return Ok(1000), "usec" | "microsecond" => return Ok(1_000_000), "nsec" | "nanosecond" => return Ok(NS), _ => {}
        }
    }
    let ts = to_s_value(c, unit)?;
    let ins = String::from_utf8_lossy(c.str_bytes(ts)).into_owned();
    arg_err(c, format!("unexpected unit: {}", ins))
}
cfa!(t_at, |c, a, _b| {
    let (a, kw) = a.kw_split(c);
    a.check_argc(c, 1, 3)?;
    let klass = a.recv();
    let t = if a.len() >= 2 {
        let scale = get_scale(c, a.get(2).map_or(sym_value("microsecond"), |u| u.v(c)))?;
        let (x, y) = (a.arg(0), a.arg(1));
        let fw = match (x.v(c).is_fixnum(), y.v(c).is_fixnum()) {
            (true, true) => { let sw = y.v(c).as_fix() as i128 * NS as i128; if sw % scale as i128 == 0 { Some(x.v(c).as_fix() as i128 * NS as i128 + sw / scale as i128) } else { None } }
            _ => None,
        };
        // Fixnum parts: the only allocation is w's (a Bignum past 2116) and the Time
        if let Some(w) = fw { let w = c.int_from_i128(w); new_time(c, klass.v(c), w, LOCAL, NIL) } else {
        // slots: x sub xw (num_exact makes a Rational of a Float)
        c.park(3, |c, p| {
            p.set(0, num_exact(c, x.v(c))?); p.set(1, num_exact(c, y.v(c))?);
            p.set(2, ex_mul(c, p.get(0), ns()));
            let sw = ex_mul(c, p.get(1), ns()); let sw = ex_div(c, sw, Value::fix(scale));
            let w = ex_add(c, p.get(2), sw);
            Ok(new_time(c, klass.v(c), w, LOCAL, NIL))
        })?
        }
    } else if is_time(c, a.arg(0).v(c)) {
        copy_time(c, klass.v(c), a.arg(0), rt(c, a.arg(0).v(c)).w)?
    } else {
        let x = num_exact(c, a.arg(0).v(c))?;
        let w = ex_mul(c, x, ns()); new_time(c, klass.v(c), w, LOCAL, NIL)
    };
    match kw { Some(kw) => in_zone(c, t, kw), None => Ok(t) }
});

/// a Fixnum, or a Rational of Fixnums: ex_cmp on it allocates nothing
fn small_exact(c: &Ctx, v: Value) -> bool { v.is_fixnum() || (is_rational(c, v) && { let (n, d) = rat_parts(c, v); n.is_fixnum() && d.is_fixnum() }) }
/// An offset for init_vtm_done: none (the system zone), UTC, or a fixed one.
#[derive(Clone, Copy)]
enum DoneOff<'a> { Local, Utc, Fixed(Sx<'a>) }
/// `zone` (nil, :dst / :std, an offset String, a zone object), `sub` and `slf` are rooted by the caller
fn init_vtm(c: &mut Ctx, slf: impl Rooted, mut a: Fields, sub: impl Rooted, zone: impl Rooted) -> RV {
    // no zone object, a Fixnum offset and a small subsecond: nothing new crosses a GC point
    a.isdst = None;
    let quick = if !small_exact(c, sub.v(c)) { None }
        else if zone.v(c) == NIL { Some(DoneOff::Local) }
        else if zone.v(c) == sym_value("dst") { a.isdst = Some(true); Some(DoneOff::Local) }
        else if zone.v(c) == sym_value("std") { a.isdst = Some(false); Some(DoneOff::Local) }
        else if is_string(zone.v(c)) { utc_offset_bytes(c.str_bytes(zone.v(c))).map(|o| match o { Off::Utc => DoneOff::Utc, Off::Fixed(v) => DoneOff::Fixed(imm(v)) }) }
        else { None };
    match quick {
        Some(off) => init_vtm_done(c, slf, a, sub, off),
        None => init_vtm_p(c, slf, a, sub, zone),
    }
}
/// the fields a (validated here) at offset off into slf
fn init_vtm_done(c: &mut Ctx, slf: impl Rooted, a: Fields, sub: impl Rooted, off: DoneOff) -> RV {
    validate(c, &a, sub)?;
    let (mode, o) = match off {
        DoneOff::Utc => (UTC, Some(imm(Value::fix(0)))),
        DoneOff::Fixed(o) => { validate_off(c, o)?; (FIXED, Some(o)) }
        DoneOff::Local => (LOCAL, None),
    };
    let w = args_to_w(c, &a, sub, o);
    rt_mut(c, slf.v(c)).w = w;
    rt_mut(c, slf.v(c)).mode = mode;
    rt_mut(c, slf.v(c)).off = match o { Some(o) if mode == FIXED => o.v(c), _ => NIL };
    cache_local(c, slf);
    Ok(slf.v(c))
}
fn init_vtm_p(c: &mut Ctx, slf: impl Rooted, mut a: Fields, sub: impl Rooted, zone: impl Rooted) -> RV {
    // slots: an offset or a zone object's result (the zone's methods are Ruby calls), the wall clock seconds
    c.park(2, |c, p| {
        a.isdst = None;
        let mut off = false; let mut utc = false;
        if zone.v(c) != NIL {
            if zone.v(c) == sym_value("dst") { a.isdst = Some(true); }
            else if zone.v(c) == sym_value("std") { a.isdst = Some(false); }
            else if maybe_tzobj_p(zone.v(c)) {
                validate(c, &a, sub)?;
                p.set(1, int_of(c, timegm_fields(a.year, a.mon, a.mday, a.hour, a.min, a.sec)));
                if zone_timelocal(c, slf.v(c), zone.v(c), p.get(1), sub.v(c))? { return Ok(slf.v(c)); }
                match utc_offset_arg(c, zone.v(c))? {
                    Some(Off::Utc) => utc = true,
                    Some(Off::Fixed(o)) => { p.set(0, o); off = true; }
                    None => {
                        let z = find_timezone(c, slf, zone)?;
                        if z == NIL || !zone_timelocal(c, slf.v(c), z, p.get(1), sub.v(c))? { return invalid_utc_offset(c, zone.v(c)); }
                        return Ok(slf.v(c));
                    }
                }
            }
            else {
                match utc_offset_arg(c, zone.v(c))? {
                    Some(Off::Utc) => utc = true,
                    Some(Off::Fixed(o)) => { p.set(0, o); off = true; }
                    None => {
                        let z = find_timezone(c, slf, zone)?;
                        if z == NIL { return invalid_utc_offset(c, zone.v(c)); }
                        p.set(0, z);
                        validate(c, &a, sub)?;
                        let l = int_of(c, timegm_fields(a.year, a.mon, a.mday, a.hour, a.min, a.sec));
                        if !zone_timelocal(c, slf.v(c), p.get(0), l, sub.v(c))? { return invalid_utc_offset(c, zone.v(c)); }
                        return Ok(slf.v(c));
                    }
                }
            }
        }
        init_vtm_done(c, slf, a, sub, if utc { DoneOff::Utc } else if off { DoneOff::Fixed(Sx::S(p.slot(0))) } else { DoneOff::Local })
    })
}
fn parse_err<T>(c: &mut Ctx, s2: Value) -> Result<T, Esc> { let ins = inspect_str(c, s2)?; arg_err(c, format!("can't parse: {}", ins)) }
fn init_parse(c: &mut Ctx, slf: impl Rooted, sv: impl Rooted, zone: impl Rooted, prec: Option<usize>) -> RV {
    // slots: the subsecond
    c.park(1, |c, p| init_parse_in(c, slf, sv, zone, prec, p.slot(0)))
}
fn init_parse_in(c: &mut Ctx, slf: impl Rooted, sv: impl Rooted, zone: impl Rooted, prec: Option<usize>, sub: &Slot) -> RV {
    if !crate::builtins::encoding::ascii_compat(c.str_enc(sv.v(c))) { return arg_err(c, "time string should have ASCII compatible encoding"); }
    let b = c.str_bytes(sv.v(c)).to_vec();
    let sp = |x: u8| matches!(x, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    if !b.is_empty() && (sp(b[0]) || sp(b[b.len() - 1])) { return parse_err(c, sv.v(c)); }
    let mut i = 0;
    let neg = if i < b.len() && (b[i] == b'-' || b[i] == b'+') { i += 1; b[0] == b'-' } else { false };
    let ds = i; while i < b.len() && b[i].is_ascii_digit() { i += 1; }
    if i == ds { return parse_err(c, sv.v(c)); }
    let nd = i - ds;
    if nd < 4 { let t = String::from_utf8_lossy(&b[..i]).into_owned(); return arg_err(c, format!("year must be 4 or more digits: {}", t)); }
    let yv: i128 = String::from_utf8_lossy(&b[ds..i]).parse().unwrap_or(0);
    let year = if neg { -yv } else { yv };
    let (mut mon, mut mday, mut hour, mut min, mut sec) = (-1i64, -1i64, -1i64, -1i64, -1i64);
    let two = |c: &mut Ctx, i: &mut usize, name: &str| -> Result<i64, Esc> {
        let p = *i + 1; let len = b.len() - p;
        if len < 2 || !b[p].is_ascii_digit() || !b[p + 1].is_ascii_digit() || (len > 2 && b[p + 2].is_ascii_digit()) {
            let mut m = format!("two digits {} is expected", name);
            if b[p - 1] == b'-' || b[p - 1] == b':' { m.push_str(&format!(" after '{}'", b[p - 1] as char)); }
            let e = (p + len.min(10)).min(b.len());
            m.push_str(&format!(": {}", String::from_utf8_lossy(&b[p - 1..e])));
            return arg_err(c, m);
        }
        *i = p + 2;
        Ok(((b[p] - b'0') * 10 + (b[p + 1] - b'0')) as i64)
    };
    let peek = |i: usize, ch: u8| i < b.len() && b[i] == ch;
    let mut have_sub = false;
    if i < b.len() {
        loop {
            if !peek(i, b'-') { break; }
            mon = two(c, &mut i, "mon")?; if mon > 15 { return arg_err(c, "mon out of range"); }
            if !peek(i, b'-') { break; }
            mday = two(c, &mut i, "mday")?; if mday > 31 { return arg_err(c, "mday out of range"); }
            if !peek(i, b' ') && !peek(i, b'T') { break; }
            let tp = i + 1;
            if !(i + 1 < b.len() && b[i + 1].is_ascii_digit()) { break; }
            let part = |i: usize| String::from_utf8_lossy(&b[tp..(i + 1).min(b.len())]).into_owned();
            hour = two(c, &mut i, "hour")?; if hour > 31 { return arg_err(c, "hour out of range"); }
            if peek(i, b'.') { return arg_err(c, format!("fraction hour is not supported: {}", part(i))); }
            if !peek(i, b':') { return arg_err(c, format!("missing min part: {}", part(i))); }
            min = two(c, &mut i, "min")?; if min > 63 { return arg_err(c, "min out of range"); }
            if peek(i, b'.') { return arg_err(c, format!("fraction min is not supported: {}", part(i))); }
            if !peek(i, b':') { return arg_err(c, format!("missing sec part: {}", part(i))); }
            sec = two(c, &mut i, "sec")?; if sec > 63 { return arg_err(c, "sec out of range"); }
            if peek(i, b'.') {
                i += 1;
                let st = i; let mut n = 0;
                while i < b.len() && b[i].is_ascii_digit() && prec.map(|p| n < p).unwrap_or(true) { i += 1; n += 1; }
                if n == 0 { let e = (i + 1).min(b.len()); return arg_err(c, format!("subsecond expected after dot: {}", String::from_utf8_lossy(&b[tp..e]))); }
                let digits = String::from_utf8_lossy(&b[st..i]).into_owned();
                // the digits' value is in the slot while 10**n is made
                sub.set(c.big_to_value(BigInt::parse(&digits, 10).unwrap()));
                let p = ipow(c, Value::fix(10), n as u64);
                sub.set(ex_div(c, sub.get(), p));
                have_sub = true;
                while i < b.len() && b[i].is_ascii_digit() { i += 1; }
            }
            break;
        }
        while i < b.len() && sp(b[i]) { i += 1; }
        let zs = i; while i < b.len() && !sp(b[i]) { i += 1; }
        let ze = i; while i < b.len() && sp(b[i]) { i += 1; }
        if i < b.len() { return arg_err(c, format!("can't parse at: {}", String::from_utf8_lossy(&b[i..]))); }
        if ze == zs && hour == -1 { return arg_err(c, "no time information"); }
        if !have_sub { sub.set(Value::fix(0)); }
        let a = Fields { year, mon: if mon < 0 { 1 } else { mon }, mday: if mday < 0 { 1 } else { mday }, hour: hour.max(0), min: min.max(0), sec: sec.max(0), isdst: None };
        if ze == zs { return init_vtm(c, slf, a, sub, zone); }
        // an offset in the string is read from its bytes; a zone name needs a String
        if small_exact(c, sub.get()) { if let Some(off) = utc_offset_bytes(&b[zs..ze]) { return init_vtm_done(c, slf, a, sub, match off { Off::Utc => DoneOff::Utc, Off::Fixed(v) => DoneOff::Fixed(imm(v)) }); } }
        return c.park(1, |c, p| { p.set(0, c.str_new(&b[zs..ze])); init_vtm(c, slf, a, sub, p.slot(0)) });
    }
    sub.set(Value::fix(0));
    let a = Fields { year, mon: 1, mday: 1, hour: 0, min: 0, sec: 0, isdst: None };
    init_vtm(c, slf, a, sub, zone)
}
#[cold] #[inline(never)]
fn already_init(c: &mut Ctx, v: Value) -> RV { let k = class_path(c, real_class_of(c, v)); type_err(c, format!("already initialized {}", k)) }
cfa!(t_initialize, |c, a, _b| {
    { let t = rt_mut(c, a.recv().v(c)); if t.init { let v = a.recv().v(c); return already_init(c, v); } t.init = true; }
    let (a, kw) = a.kw_split(c);
    if a.len() > 7 { return arg_err(c, format!("wrong number of arguments (given {}, expected 0..7)", a.len())); }
    // slots: the zone (the sixth argument or `in:`), a String's to_str / the subsecond
    c.park(2, |c, p| {
        p.set(0, a.get(6).map_or(NIL, |z| z.v(c)));
        let mut prec = Some(9usize);
        if let Some(h) = kw {
            if let Some(z) = crate::hash::hash_get_opt(c, h.v(c), sym_value("in"))? {
                if p.get(0) != NIL { return arg_err(c, "timezone argument given as positional and keyword arguments"); }
                p.set(0, z);
            }
            if let Some(pv) = crate::hash::hash_get_opt(c, h.v(c), sym_value("precision"))? { prec = if pv == NIL { None } else { { let n = crate::builtins::numeric_methods::num_to_long(c, pv)?; if n < 0 { None } else { Some(n as usize) } } }; }
        }
        if a.is_empty() {
            let w = now_w(c);
            let t = rt_mut(c, a.recv().v(c)); t.w = w; t.mode = LOCAL; t.off = NIL;
            if p.get(0) != NIL { zonelocal(c, a.recv(), p.slot(0))?; }
            return Ok(a.recv().v(c));
        }
        if a.len() == 1 && (is_string(a.arg(0).v(c)) || (a.arg(0).v(c).is_heap() && !is_integer(a.arg(0).v(c)) && respond_to(c, a.arg(0).v(c), s::to_str, true))) {
            if is_string(a.arg(0).v(c)) { return init_parse(c, a.recv(), a.arg(0), p.slot(0), prec); }
            p.set(1, funcall(c, a.arg(0).v(c), s::to_str, &[], std::ptr::null())?);
            return init_parse(c, a.recv(), p.slot(1), p.slot(0), prec);
        }
        // field i: nil and absent are the same
        let nz = |c: &Ctx, i: usize| a.get(i).filter(|x| x.v(c) != NIL);
        let year = year_i128(c, a.get(0).map_or(NIL, |x| x.v(c)))?;
        let mon = match nz(c, 1) { None => 1, Some(x) => month_arg(c, x.v(c))? };
        let mday = match nz(c, 2) { None => 1, Some(x) => obj2ubits(c, x.v(c), 5)? };
        let hour = match nz(c, 3) { None => 0, Some(x) => obj2ubits(c, x.v(c), 5)? };
        let min = match nz(c, 4) { None => 0, Some(x) => obj2ubits(c, x.v(c), 6)? };
        let sec = match nz(c, 5) { None => { p.set(1, Value::fix(0)); 0 } Some(x) => { let (s2, sb) = obj2subsec(c, x.v(c))?; p.set(1, sb); s2 } };
        let mut args = Fields { year, mon, mday, hour, min, sec, isdst: None };
        normalize_mday(&mut args);
        init_vtm(c, a.recv(), args, p.slot(1), p.slot(0))
    })
});

// ---- accessors ------------------------------------------------------------------------------

macro_rules! vf { ($n:ident, |$c:ident, $v:ident, $t:ident| $e:expr) => { cfa!($n, |$c, a, _b| { let $t = a.recv(); let $v = vtm_of($c, $t); Ok($e) }); }; }
vf!(t_year, |c, v, t| int_of(c, v.year)); vf!(t_month, |c, v, t| Value::fix(v.mon)); vf!(t_day, |c, v, t| Value::fix(v.mday));
vf!(t_hour, |c, v, t| Value::fix(v.hour)); vf!(t_min, |c, v, t| Value::fix(v.min)); vf!(t_sec, |c, v, t| Value::fix(v.sec));
vf!(t_wday, |c, v, t| Value::fix(v.wday)); vf!(t_yday, |c, v, t| Value::fix(v.yday)); vf!(t_isdst, |c, v, t| Value::bool(v.isdst));
vf!(t_utc_offset, |c, v, t| vtm_off(c, t, &v));
macro_rules! wd { ($n:ident, $d:expr) => { cfa!($n, |c, a, _b| { Ok(Value::bool(vtm_of(c, a.recv()).wday == $d)) }); }; }
wd!(t_sunday, 0); wd!(t_monday, 1); wd!(t_tuesday, 2); wd!(t_wednesday, 3); wd!(t_thursday, 4); wd!(t_friday, 5); wd!(t_saturday, 6);
/// Time#zone
fn zone_val(c: &mut Ctx, t: impl Rooted) -> Value {
    if rt(c, t.v(c)).mode == ZONE { return rt(c, t.v(c)).zone; }
    let v = vtm_of(c, t);
    match v.zone { Some(z) => c.str_new_enc(z.as_bytes(), crate::object::ENC_ASCII), None => NIL }
}
cfa!(t_zone, |c, a, _b| { Ok(zone_val(c, a.recv())) });
cfa!(t_to_i, |c, a, _b| { Ok(secs_of(c, rt(c, a.recv().v(c)).w)) });
fn w_to_f(c: &mut Ctx, w: Value) -> f64 { if is_integer(w) { int_to_f(c, w) / 1e9 } else { let x = ex_div(c, w, ns()); ex_to_f(c, x) } }
cfa!(t_to_f, |c, a, _b| { let f = w_to_f(c, rt(c, a.recv().v(c)).w); Ok(c.float_new(f)) });
cfa!(t_to_r, |c, a, _b| {
    let r = ex_div(c, rt(c, a.recv().v(c)).w, ns());
    Ok(if is_integer(r) { rat_raw(c, r, Value::fix(1)) } else { r })
});
/// the nanoseconds past the second (fresh: the caller uses it at once)
fn subns(c: &mut Ctx, t: impl Rooted) -> Value { ex_mod(c, rt(c, t.v(c)).w, ns()) }
fn subsec_val(c: &mut Ctx, t: impl Rooted) -> Value { let n = subns(c, t); ex_div(c, n, ns()) }
cfa!(t_usec, |c, a, _b| { let n = subns(c, a.recv()); let u = ex_div(c, n, Value::fix(1000)); Ok(ex_floor(c, u)) });
cfa!(t_nsec, |c, a, _b| { let n = subns(c, a.recv()); Ok(ex_floor(c, n)) });
cfa!(t_subsec, |c, a, _b| { Ok(subsec_val(c, a.recv())) });
cfa!(t_utc_p, |c, a, _b| { Ok(Value::bool(rt(c, a.recv().v(c)).mode == UTC)) });

// ---- zone changes ---------------------------------------------------------------------------

fn modify(c: &mut Ctx, v: Value) -> Result<(), Esc> { check_frozen(c, v) }
fn set_mode(c: &mut Ctx, t: Value, mode: u8, off: Value) { let r = rt_mut(c, t); r.mode = mode; r.off = off; r.zone = NIL; r.dst = false; }
cfa!(t_utc, |c, a, _b| {
    if rt(c, a.recv().v(c)).mode != UTC { modify(c, a.recv().v(c))?; }
    set_mode(c, a.recv().v(c), UTC, NIL); Ok(a.recv().v(c))
});
cfa!(t_getutc, |c, a, _b| { let k = real_class_of(c, a.recv().v(c)); Ok(new_time(c, k, rt(c, a.recv().v(c)).w, UTC, NIL)) });
cfa!(t_localtime, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    if let Some(z) = a.get(0) { if z.v(c) != NIL {
        modify(c, a.recv().v(c))?;
        zonelocal(c, a.recv(), z)?;
        return Ok(a.recv().v(c));
    } }
    // time_localtime: a LOCAL time keeps what it has
    if rt(c, a.recv().v(c)).mode != LOCAL { modify(c, a.recv().v(c))?; set_mode(c, a.recv().v(c), LOCAL, NIL); }
    cache_local(c, a.recv());
    Ok(a.recv().v(c))
});
cfa!(t_getlocal, |c, a, b| {
    // time_dup, then localtime
    let n = dup_data(c, a.recv().v(c))?.expect("a Time");
    c.park(1, |c, p| { p.set(0, n); t_localtime::slots(c, p.slot(0), a.slots(), b)?; Ok(p.get(0)) })
});

// ---- arithmetic / comparison ----------------------------------------------------------------

/// slf + sign * o seconds; `o` is read at once (the first call), slf after
fn time_add(c: &mut Ctx, slf: impl Rooted, o: Value, sign: i64) -> RV {
    let x = num_exact(c, o)?;
    let d = ex_mul(c, x, ns());
    let w = if sign > 0 { ex_add(c, rt(c, slf.v(c)).w, d) } else { ex_sub(c, rt(c, slf.v(c)).w, d) };
    copy_time(c, c.vm().c_time.get(), slf, w)
}
cfa!(t_plus, |c, a, _b| {
    if is_time(c, a.arg(0).v(c)) { return type_err(c, "time + time?"); }
    time_add(c, a.recv(), a.arg(0).v(c), 1)
});
cfa!(t_minus, |c, a, _b| {
    if is_time(c, a.arg(0).v(c)) { let d = ex_sub(c, rt(c, a.recv().v(c)).w, rt(c, a.arg(0).v(c)).w); let f = w_to_f(c, d); return Ok(c.float_new(f)); }
    time_add(c, a.recv(), a.arg(0).v(c), -1)
});
cfa!(t_cmp, |c, a, _b| {
    let o = a.arg(0);
    if is_time(c, o.v(c)) { return Ok(Value::fix(ex_cmp(c, rt(c, a.recv().v(c)).w, rt(c, o.v(c)).w) as i64)); }
    // rb_invcmp: -(o <=> self)
    // (the recursion guard: a String's <=> asks back, which is nil)
    if !crate::builtins::kernel::rec_enter(c, a.recv().v(c), s::cmp)? { return Ok(NIL); }
    let r = crate::string::check_funcall_args(c, o.v(c), s::cmp, &[a.recv().v(c)]);
    crate::builtins::kernel::rec_leave(c, a.recv().v(c), s::cmp);
    let Some(r) = r? else { return Ok(NIL) };
    if r == NIL { return Ok(NIL); }
    let n = crate::builtins::array_methods::cmp_result(c, r, o.v(c), a.recv().v(c))?;
    Ok(Value::fix(-n.signum()))
});
cfa!(t_eql, |c, a, _b| {
    if !is_time(c, a.arg(0).v(c)) { return Ok(FALSE); }
    let eq = ex_cmp(c, rt(c, a.recv().v(c)).w, rt(c, a.arg(0).v(c)).w) == Ordering::Equal;
    Ok(Value::bool(eq && is_integer(rt(c, a.recv().v(c)).w) == is_integer(rt(c, a.arg(0).v(c)).w)))
});
cfa!(t_hash, |c, a, _b| { let h = crate::hash::key_hash(c, rt(c, a.recv().v(c)).w)?; Ok(Value::fix((h >> 2) as i64)) });
/// the denominator of the rounding step; a fresh Value
fn ndigits_den(c: &mut Ctx, a: Args) -> RV {
    a.check_argc(c, 0, 1)?;
    match a.get(0) {
        None => Ok(Value::fix(1)),
        Some(v) if v.v(c) == NIL => Ok(Value::fix(1)),
        Some(v) => {
            let nd = crate::builtins::numeric_methods::num_to_long(c, v.v(c))?;
            if nd < 0 { return arg_err(c, "negative ndigits given"); }
            if nd == 0 { return Ok(Value::fix(1)); }
            if (nd as u64).saturating_mul(4) > 1u64 << 34 { return arg_err(c, "exponent is too large"); }
            let p = ipow(c, Value::fix(10), nd as u64);
            Ok(rat_raw(c, Value::fix(1), p))
        }
    }
}
// slots: den v (x = w / ns is made after den, h after v)
fn t_round_impl(c: &mut Ctx, a: Args, mode: u8) -> RV {
    let den = ndigits_den(c, a)?;
    let slf = a.recv();
    c.park(2, |c, p| {
        p.set(0, den);
        let x = ex_div(c, rt(c, slf.v(c)).w, ns());
        p.set(1, ex_mod(c, x, p.get(0)));
        let up = |c: &mut Ctx| { let d = ex_sub(c, p.get(0), p.get(1)); time_add(c, slf, d, 1) };
        match mode {
            b'f' => time_add(c, slf, p.get(1), -1),
            b'c' => { if ex_cmp(c, p.get(1), Value::fix(0)) == Ordering::Equal { time_add(c, slf, p.get(1), 1) } else { up(c) } }
            _ => { let h = ex_div(c, p.get(0), Value::fix(2)); if ex_cmp(c, p.get(1), h) == Ordering::Less { time_add(c, slf, p.get(1), -1) } else { up(c) } }
        }
    })
}
cfa!(t_round, |c, a, _b| t_round_impl(c, a, b'r'));
cfa!(t_floor, |c, a, _b| t_round_impl(c, a, b'f'));
cfa!(t_ceil, |c, a, _b| t_round_impl(c, a, b'c'));

// ---- formatting -----------------------------------------------------------------------------

fn off_secs_rounded(c: &mut Ctx, t: impl Rooted, v: &Vtm) -> i64 {
    if vtm_off(c, t, v).is_fixnum() { return vtm_off(c, t, v).as_fix(); }
    // Rational#round: half away from zero; the Time's off is read where used, |off| parked while 1/2 is made
    let neg = ex_cmp(c, vtm_off(c, t, v), Value::fix(0)) == Ordering::Less;
    let f = c.park_low(1, |c, p| {
        p.set(0, if neg { ex_sub(c, Value::fix(0), vtm_off(c, t, v)) } else { vtm_off(c, t, v) });
        let half = rat_raw(c, Value::fix(1), Value::fix(2));
        let x = ex_add(c, p.get(0), half);
        ex_floor(c, x)
    });
    let f = if f.is_fixnum() { f.as_fix() } else { 0 };
    if neg { -f } else { f }
}
fn weeknumber(v: &Vtm, first: i64) -> i64 {
    let mut wday = v.wday;
    if first == 1 { wday = if wday == 0 { 6 } else { wday - 1 }; }
    ((v.yday - 1 + 7 - wday) / 7).max(0)
}
fn iso_week(v: &Vtm) -> (i128, i64) {
    let isow = if v.wday == 0 { 7 } else { v.wday };
    let w = (v.yday - isow + 10) / 7;
    let weeks = |y: i128| -> i64 {
        let p = |y: i128| (y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400)).rem_euclid(7);
        if p(y) == 4 || p(y - 1) == 3 { 53 } else { 52 }
    };
    if w < 1 { (v.year - 1, weeks(v.year - 1)) } else if w > weeks(v.year) { (v.year + 1, 1) } else { (v.year, w) }
}
/// strftime's result: bytes in `enc` (the format's, or what a %Z zone name makes it).
struct Out { b: Vec<u8>, enc: u8, max: usize }
impl Out {
    fn push(&mut self, ch: char) { let mut t = [0u8; 4]; self.b.extend_from_slice(ch.encode_utf8(&mut t).as_bytes()); }
    fn push_str(&mut self, s: &str) { self.b.extend_from_slice(s.as_bytes()); }
}
fn fmt_num(out: &mut Out, v: i128, def_pad: u8, def_prec: usize, left: bool, padding: u8, precision: i64) {
    let prec = if left { 1 } else if precision <= 0 { def_prec } else { precision as usize };
    let zero = padding == b'0' || (padding == 0 && def_pad == b'0');
    let s = v.abs().to_string();
    let neg = v < 0;
    let len = s.len() + neg as usize;
    if zero {
        if neg { out.push('-'); }
        for _ in len..prec { out.push('0'); }
        out.push_str(&s);
    } else {
        for _ in len..prec { out.push(' '); }
        if neg { out.push('-'); }
        out.push_str(&s);
    }
}
fn strftime_into(c: &mut Ctx, out: &mut Out, tm: impl Rooted, v: &Vtm, fmt: &[u8]) -> Result<(), Esc> {
    let gmt = rt(c, tm.v(c)).mode == UTC;
    let mut i = 0;
    while i < fmt.len() {
        if fmt[i] != b'%' {
            let st = i; while i < fmt.len() && fmt[i] != b'%' { i += 1; }
            out.b.extend_from_slice(&fmt[st..i]); continue;
        }
        let sp = i;
        let (mut precision, mut left, mut upper, mut lower, mut chcase, mut padding, mut colons) = (-1i64, false, false, false, false, 0u8, 0usize);
        let mut tp: Option<Vec<u8>> = None;
        loop {
            i += 1;
            if i >= fmt.len() { return arg_err(c, format!("invalid format: {}", String::from_utf8_lossy(fmt))); }
            let ch = fmt[i];
            macro_rules! num { ($val:expr, $dp:expr, $prec:expr) => {{ fmt_num(out, $val as i128, $dp, $prec, left, padding, precision); break; }} }
            macro_rules! sub { ($f:expr) => {{
                let mut sbuf = Out { b: vec![], enc: out.enc, max: out.max }; strftime_into(c, &mut sbuf, tm, v, $f)?;
                let mut sbuf = sbuf.b;
                if upper { sbuf.make_ascii_uppercase(); } else if lower { sbuf.make_ascii_lowercase(); }
                if precision > sbuf.len() as i64 { for _ in 0..(precision as usize - sbuf.len()) { out.push(if padding != 0 { padding as char } else { ' ' }); } }
                out.b.extend_from_slice(&sbuf); break;
            }} }
            let flag_ok = precision <= 0;
            // strftime_size_limit: the buffer may not grow past it (ERANGE); '-' pads nothing (except %N %L %z and the composites)
            if precision > 0 && b"aAbBhcdHIjmMpPsSUwWxDXTyYzZn%tekrRlvCVuGgLNF".contains(&ch) && (!left || b"NLzcxDXTrRvF".contains(&ch))
                && precision as u64 >= (out.max - out.b.len().min(out.max)) as u64 { return Err(strf_range(c, fmt)); }
            match ch {
                b'%' => { tp = Some(b"%".to_vec()); break; }
                b'a' => { if chcase { upper = true; } tp = Some(DAYS[v.wday as usize].as_bytes()[..3].to_vec()); break; }
                b'A' => { if chcase { upper = true; } tp = Some(DAYS[v.wday as usize].as_bytes().to_vec()); break; }
                b'b' | b'h' => { if chcase { upper = true; } tp = Some(MONTHS[v.mon as usize - 1].as_bytes()[..3].to_vec()); break; }
                b'B' => { if chcase { upper = true; } tp = Some(MONTHS[v.mon as usize - 1].as_bytes().to_vec()); break; }
                b'c' => sub!(b"%a %b %e %H:%M:%S %Y"),
                b'd' => num!(v.mday, b'0', 2),
                b'H' => num!(v.hour, b'0', 2),
                b'I' => num!(if v.hour % 12 == 0 { 12 } else { v.hour % 12 }, b'0', 2),
                b'j' => num!(v.yday, b'0', 3),
                b'm' => num!(v.mon, b'0', 2),
                b'M' => num!(v.min, b'0', 2),
                b'p' | b'P' => {
                    if (ch == b'p' && chcase) || (ch == b'P' && !chcase && !upper) { upper = false; lower = true; }
                    tp = Some(if v.hour < 12 { b"AM".to_vec() } else { b"PM".to_vec() }); break;
                }
                b's' => { let sx = secs_floor(c, rt(c, tm.v(c)).w); num!(sx, b'0', 1) }
                b'S' => num!(v.sec, b'0', 2),
                b'U' => num!(weeknumber(v, 0), b'0', 2),
                b'w' => num!(v.wday, b'0', 1),
                b'W' => num!(weeknumber(v, 1), b'0', 2),
                b'x' | b'D' => sub!(b"%m/%d/%y"),
                b'X' | b'T' => sub!(b"%H:%M:%S"),
                b'y' => num!(v.year.rem_euclid(100), b'0', 2),
                b'Y' => num!(v.year, b'0', if v.year >= 0 { 4 } else { 5 }),
                b'z' => {
                    let mut off = if gmt { 0 } else { off_secs_rounded(c, tm, v) };
                    let sign = if off < 0 || (gmt && left) { off = -off; -1 } else { 1 };
                    let p = match colons {
                        0 => if precision <= 5 { 2 } else { precision - 3 },
                        1 => if precision <= 6 { 2 } else { precision - 4 },
                        2 => if precision <= 9 { 2 } else { precision - 7 },
                        _ => if off % 3600 == 0 { if precision <= 3 { 2 } else { precision - 1 } } else if off % 60 == 0 { if precision <= 6 { 2 } else { precision - 4 } } else if precision <= 9 { 2 } else { precision - 7 },
                    } as usize;
                    let h = off / 3600;
                    let sg = if sign < 0 { '-' } else { '+' };
                    if padding == b' ' {
                        let body = format!("{}{}", sg, h);
                        for _ in body.len()..p + 1 { out.push(' '); }
                        out.push_str(&body);
                    } else {
                        out.push(sg);
                        let hs = h.to_string();
                        for _ in hs.len()..p { out.push('0'); }
                        out.push_str(&hs);
                    }
                    let r = off % 3600;
                    if colons == 3 && r == 0 { break; }
                    if colons >= 1 { out.push(':'); }
                    out.push_str(&format!("{:02}", r / 60));
                    let r2 = r % 60;
                    if colons == 3 && r2 == 0 { break; }
                    if colons >= 2 { out.push_str(&format!(":{:02}", r2)); }
                    break;
                }
                b'Z' => {
                    if chcase { upper = false; lower = true; }
                    let z = if gmt { None } else if rt(c, tm.v(c)).mode == ZONE { zone_abbr(c, tm)? } else { None };
                    tp = Some(match z {
                        Some(z) => zone_for(c, out, z)?,
                        None => if gmt { b"UTC".to_vec() } else { v.zone.clone().unwrap_or_default().into_bytes() },
                    });
                    break;
                }
                b'n' => { tp = Some(b"\n".to_vec()); break; }
                b't' => { tp = Some(b"\t".to_vec()); break; }
                b'e' => num!(v.mday, b' ', 2),
                b'r' => sub!(b"%I:%M:%S %p"),
                b'R' => sub!(b"%H:%M"),
                b'k' => num!(v.hour, b' ', 2),
                b'l' => num!(if v.hour % 12 == 0 { 12 } else { v.hour % 12 }, b' ', 2),
                b'v' => sub!(b"%e-%^b-%4Y"),
                b'C' => num!(v.year.div_euclid(100), b'0', 2),
                b'E' => { if i + 1 < fmt.len() && b"cCxXyY".contains(&fmt[i + 1]) { continue; } tp = Some(fmt[sp..=i].to_vec()); precision = -1; padding = 0; left = false; upper = false; lower = false; break; }
                b'O' => { if i + 1 < fmt.len() && b"deHkIlmMSuUVwWy".contains(&fmt[i + 1]) { continue; } tp = Some(fmt[sp..=i].to_vec()); precision = -1; padding = 0; left = false; upper = false; lower = false; break; }
                b'V' => num!(iso_week(v).1, b'0', 2),
                b'u' => num!(if v.wday == 0 { 7 } else { v.wday }, b'0', 1),
                b'G' => { let y = iso_week(v).0; num!(y, b'0', if y >= 0 { 4 } else { 5 }) }
                b'g' => num!(iso_week(v).0.rem_euclid(100), b'0', 2),
                b'L' | b'N' => {
                    let w = if ch == b'L' { 3 } else { 9 };
                    let p = if precision <= 0 { w } else { precision as usize };
                    let n = subsec_digits(c, tm, p);
                    let s2 = istr(c, n);
                    for _ in s2.len()..p { out.push('0'); }
                    out.push_str(&s2);
                    break;
                }
                b'F' => sub!(b"%Y-%m-%d"),
                b'-' if flag_ok => { left = true; padding = 0; precision = 0; }
                b'^' if flag_ok => { upper = true; }
                b'#' if flag_ok => { chcase = true; }
                b'_' if flag_ok => { padding = b' '; }
                b':' => {
                    let mut k = 1;
                    let mut ok = false;
                    while k <= 3 { if i + k >= fmt.len() { break; } if fmt[i + k] == b'z' { ok = true; break; } if fmt[i + k] != b':' { break; } k += 1; }
                    if !ok { tp = Some(fmt[sp..=i].to_vec()); precision = -1; padding = 0; left = false; upper = false; lower = false; break; }
                    colons = k; i += k - 1;
                }
                b'0'..=b'9' => {
                    if ch == b'0' { padding = b'0'; }
                    let st = i; while i < fmt.len() && fmt[i].is_ascii_digit() { i += 1; }
                    match String::from_utf8_lossy(&fmt[st..i]).parse::<i64>() {
                        Ok(w) if w <= i32::MAX as i64 => { precision = w; i -= 1; }
                        // strftime.c: a width over INT_MAX is not a width; the spec is copied up to its first digit
                        _ => { i = st; tp = Some(fmt[sp..=st].to_vec()); precision = -1; padding = 0; left = false; upper = false; lower = false; break; }
                    }
                }
                _ => { tp = Some(fmt[sp..=i].to_vec()); precision = -1; padding = 0; left = false; upper = false; lower = false; break; }
            }
        }
        i += 1;
        if let Some(mut s2) = tp {
            if !left && precision > s2.len() as i64 { for _ in 0..(precision as usize - s2.len()) { out.push(if padding != 0 { padding as char } else { ' ' }); } }
            if upper { s2.make_ascii_uppercase(); } else if lower { s2.make_ascii_lowercase(); }
            out.b.extend_from_slice(&s2);
        }
    }
    Ok(())
}
/// floor(subsecond * 10**p)
fn subsec_digits(c: &mut Ctx, t: impl Rooted, p: usize) -> Value {
    if rt(c, t.v(c)).w.is_fixnum() && p <= 9 { return Value::fix(rt(c, t.v(c)).w.as_fix().rem_euclid(NS) / 10i64.pow(9 - p as u32)); }
    // 10**p parked while the subsecond is made
    c.park_low(1, |c, s| {
        s.set(0, ipow(c, Value::fix(10), p as u64));
        let sub = subsec_val(c, t);
        let x = ex_mul(c, sub, s.get(0));
        ex_floor(c, x)
    })
}
/// %Z of a zone object (4.0.10): the result takes the name's encoding when compatible, else the name is
/// converted to the format's encoding (undef / invalid replaced).
fn zone_for(c: &mut Ctx, out: &mut Out, z: Value) -> Result<Vec<u8>, Esc> {
    use crate::builtins::encoding as en;
    let (zb, ze) = (c.str_bytes(z).to_vec(), c.str_enc(z));
    let (oa, za) = (out.b.is_ascii(), zb.is_ascii());
    let compat = if ze == out.enc || za { Some(out.enc) } else if oa && en::ascii_compat(out.enc) { Some(ze) } else { None };
    match compat {
        Some(e) if en::ascii_compat(e) => { out.enc = e; Ok(zb) }
        _ => {
            let fl = crate::builtins::econv::UNDEF_REPLACE | crate::builtins::econv::INVALID_REPLACE;
            crate::builtins::transcode::convert_bytes(c, &zb, ze, out.enc, fl, &Default::default())
        }
    }
}
/// the zone object's (or String's) name for %Z, as a fresh String; the zone is read from t where used
fn zone_abbr(c: &mut Ctx, t: impl Rooted) -> Result<Option<Value>, Esc> {
    // slots: a UTC copy of t (passed to the zone), the zone's answer
    c.park(2, |c, p| {
        if is_string(rt(c, t.v(c)).zone) { p.set(1, rt(c, t.v(c)).zone); }
        else {
            p.set(0, new_time(c, c.vm().c_time.get(), rt(c, t.v(c)).w, UTC, NIL));
            let r = if respond_to(c, rt(c, t.v(c)).zone, intern(b"abbr"), true) { funcall(c, rt(c, t.v(c)).zone, intern(b"abbr"), &[p.get(0)], std::ptr::null())? }
            else if respond_to(c, rt(c, t.v(c)).zone, intern(b"strftime"), true) { { let f = c.str_new(b"%Z"); funcall(c, rt(c, t.v(c)).zone, intern(b"strftime"), &[f, p.get(0)], std::ptr::null())? } }
            else if respond_to(c, rt(c, t.v(c)).zone, s::name, true) { funcall(c, rt(c, t.v(c)).zone, s::name, &[], std::ptr::null())? } else { NIL };
            p.set(1, r);
        }
        let sv = funcall(c, p.get(1), s::to_s, &[], std::ptr::null())?;
        Ok(if is_string(sv) { Some(sv) } else { None })
    })
}
#[cold]
fn strf_range(c: &mut Ctx, fmt: &[u8]) -> Esc { crate::builtins::exception::raise_errno_plain(c, 34, &String::from_utf8_lossy(fmt)) }
fn strf_enc(c: &mut Ctx, slf: impl Rooted, fmt: &[u8], enc: u8) -> Result<Out, Esc> {
    let v = vtm_of(c, slf);
    let max = fmt.len().saturating_mul(1024 * 1024).max(1024);
    let mut out = Out { b: vec![], enc, max };
    strftime_into(c, &mut out, slf, &v, fmt)?;
    Ok(out)
}
fn strf(c: &mut Ctx, slf: impl Rooted, fmt: &[u8]) -> Result<String, Esc> {
    let o = strf_enc(c, slf, fmt, crate::object::ENC_UTF8)?;
    Ok(String::from_utf8_lossy(&o.b).into_owned())
}
cfa!(t_strftime, |c, a, _b| {
    let f = expect_str(c, a.arg(0).v(c))?;
    let fb = c.str_bytes(f).to_vec();
    let enc = c.str_enc(f);
    if !crate::builtins::encoding::ascii_compat(enc) { return arg_err(c, "format should have ASCII compatible encoding"); }
    if fb.is_empty() && c.vm().verbose.get() == TRUE { crate::builtins::kernel::gvar_warn(c, "strftime called with empty format string", false)?; }
    let o = strf_enc(c, a.recv(), &fb, enc)?;
    Ok(c.str_new_enc(&o.b, o.enc))
});
fn ascii(c: &mut Ctx, s2: String) -> Value { c.str_new_enc(s2.as_bytes(), crate::object::ENC_ASCII) }
cfa!(t_to_s, |c, a, _b| {
    let f: &[u8] = if rt(c, a.recv().v(c)).mode == UTC { b"%Y-%m-%d %H:%M:%S UTC" } else { b"%Y-%m-%d %H:%M:%S %z" };
    let s2 = strf(c, a.recv(), f)?; Ok(ascii(c, s2))
});
cfa!(t_ctime, |c, a, _b| { let s2 = strf(c, a.recv(), b"%a %b %e %H:%M:%S %Y")?; Ok(ascii(c, s2)) });
cfa!(t_inspect, |c, a, _b| {
    let t = a.recv();
    let mut s2 = strf(c, t, b"%Y-%m-%d %H:%M:%S")?;
    let sub = subns(c, t);
    if sub == Value::fix(0) {}
    else if sub.is_fixnum() { let f = format!(".{:09}", sub.as_fix()); s2.push_str(f.trim_end_matches('0')); }
    else { s2.push(' '); let x = ex_div(c, sub, ns()); s2.push_str(&ex_to_s(c, x)); }
    if rt(c, t.v(c)).mode == UTC { s2.push_str(" UTC"); }
    else {
        let v = vtm_of(c, t);
        let mut off = off_secs_rounded(c, t, &v);
        let sign = if off < 0 { off = -off; '-' } else { '+' };
        s2.push_str(&format!(" {}{:02}{:02}", sign, off / 3600, off / 60 % 60));
        if off % 60 != 0 { s2.push_str(&format!("{:02}", off % 60)); }
    }
    Ok(ascii(c, s2))
});
cfa!(t_to_a, |c, a, _b| {
    let v = vtm_of(c, a.recv());
    // the zone name parked while the year (a Bignum when large) and the Array are made
    c.park(1, |c, p| {
        p.set(0, zone_val(c, a.recv()));
        let y = int_of(c, v.year);
        Ok(c.ary_from_vec(vec![Value::fix(v.sec), Value::fix(v.min), Value::fix(v.hour), Value::fix(v.mday), Value::fix(v.mon), y, Value::fix(v.wday), Value::fix(v.yday), Value::bool(v.isdst), p.get(0)]))
    })
});
cfa!(t_deconstruct_keys, |c, a, _b| {
    let v = vtm_of(c, a.recv());
    let keys = ["year", "month", "day", "yday", "wday", "hour", "min", "sec", "subsec", "dst", "zone"];
    let want = a.arg(0);
    if want.v(c) != NIL && !is_array(want.v(c)) { let cn = class_name_for_err(c, want.v(c)); return type_err(c, format!("wrong argument type {} (expected Array or nil)", cn)); }
    // the requested keys in their order
    let order: Vec<&str> = if want.v(c) == NIL { keys.to_vec() } else {
        c.ary(want.v(c)).to_vec().into_iter().filter_map(|w| keys.iter().copied().find(|k| sym_value(k) == w)).collect()
    };
    // the Hash parked while its values are made
    c.park(1, |c, p| {
        p.set(0, c.hash_new());
        for k in order {
            let ks = sym_value(k);
            let val = match k {
                "year" => int_of(c, v.year), "month" => Value::fix(v.mon), "day" => Value::fix(v.mday), "yday" => Value::fix(v.yday), "wday" => Value::fix(v.wday),
                "hour" => Value::fix(v.hour), "min" => Value::fix(v.min), "sec" => Value::fix(v.sec), "subsec" => subsec_val(c, a.recv()),
                "dst" => Value::bool(v.isdst), _ => zone_val(c, a.recv()),
            };
            crate::hash::hash_set(c, p.get(0), ks, val)?;
        }
        Ok(p.get(0))
    })
});
cfa!(t_xmlschema, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    let fd = if a.is_empty() { 0 } else { crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?.max(0) as usize };
    let t = a.recv(); let v = vtm_of(c, t);
    let mut s2 = String::new();
    if v.year < 0 { s2.push_str(&format!("-{:04}", -v.year)); } else { s2.push_str(&format!("{:04}", v.year)); }
    s2.push_str(&format!("-{:02}-{:02}T{:02}:{:02}:{:02}", v.mon, v.mday, v.hour, v.min, v.sec));
    if fd > 0 {
        s2.push('.');
        let n = subsec_digits(c, t, fd);
        let d = istr(c, n);
        for _ in d.len()..fd { s2.push('0'); }
        s2.push_str(&d);
    }
    if rt(c, t.v(c)).mode == UTC { s2.push('Z'); }
    else {
        let mut off = off_secs_rounded(c, t, &v);
        let sign = if off < 0 { off = -off; '-' } else { '+' };
        off /= 60;
        s2.push_str(&format!("{}{:02}:{:02}", sign, off / 60, off % 60));
    }
    Ok(ascii(c, s2))
});
/// mload_zone: a loaded Time's zone name, as Class.find_timezone's zone or kept as the name
pub fn mload_zone(c: &mut Ctx, t: Value, zone: Value) -> Result<(), Esc> {
    // slots: t, zone, find_timezone's answer
    c.park(3, |c, p| {
        p.set(0, t); p.set(1, zone);
        let z = match find_timezone(c, p.slot(0), p.slot(1)) {
            Ok(z) => z,
            Err(e) => { if c.esc == EscKind::Raise && is_kind_of(c, c.esc_val, c.vm().c_standard_error.get()) { c.esc = EscKind::None; NIL } else { return Err(e); } }
        };
        p.set(2, z);
        if z != NIL && !is_string(z) { zone_localtime(c, p.get(0), p.get(2))?; return Ok(()); }
        // the name: find_timezone's String, else the zone as given
        let name = if is_string(p.get(2)) { p.slot(2) } else { p.slot(1) };
        if !is_string(name.get()) { return Ok(()); }
        let m = rt(c, p.get(0)).mode;
        if m == LOCAL { cache_local(c, p.slot(0)); rt_mut(c, p.get(0)).zone = name.get(); return Ok(()); }
        if m == FIXED { rt_mut(c, p.get(0)).zone = name.get(); }
        Ok(())
    })
}
cfa!(t_init_copy, |c, a, _b| {
    if a.recv().v(c) == a.arg(0).v(c) { return Ok(a.recv().v(c)); }
    modify(c, a.recv().v(c))?;
    let Some(&o) = c.data::<RTime>(a.arg(0).v(c)) else { return type_err(c, "initialize_copy should take same class object") };
    *rt_mut(c, a.recv().v(c)) = o;
    Ok(a.recv().v(c))
});

pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if !is_time(c, v) { return Ok(None); }
    // v parked: the copy's zone is read from it after the allocation
    c.park(1, |c, p| {
        p.set(0, v);
        let t = rt(c, p.get(0));
        let n = new_time(c, real_class_of(c, p.get(0)), t.w, t.mode, t.off);
        let (zone, dst) = (rt(c, p.get(0)).zone, t.dst);
        let r = rt_mut(c, n); r.zone = zone; r.dst = dst;
        Ok(Some(n))
    })
}
pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    if crate::builtins::inherits(c, klass, c.vm().c_time.get()) { let t = new_time(c, klass, Value::fix(0), LOCAL, NIL); rt_mut(c, t).init = false; return Ok(Some(t)); }
    Ok(None)
}
/// Boot: defines Time (returned).
pub fn init(c: &mut Ctx) -> Value {
    let vmr = c.vm();
    let k = define_class(c, "Time", vmr.c_object.get());
    class_set_alloc(c, k, AllocKind::None);
    include_module(c, k, vmr.m_comparable.get());
    define_singleton_cfunc(c, k, "now", t_now, -1);
    define_singleton_cfunc(c, k, "at", t_at, -1);
    define_singleton_cfunc(c, k, "local", t_local, -1);
    define_singleton_cfunc(c, k, "utc", t_utc_s, -1);
    let ks = singleton_class(c, k);
    crate::builtins::object::alias_builtin(c, ks, "mktime", "local");
    crate::builtins::object::alias_builtin(c, ks, "gm", "utc");
    define_private_cfunc(c, k, "initialize", t_initialize, -1);
    define_private_cfunc(c, k, "initialize_copy", t_init_copy, 1);
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, k, n, f, a);
    d(c, "to_f", t_to_f, 0); d(c, "to_i", t_to_i, 0); d(c, "to_r", t_to_r, 0); d(c, "tv_sec", t_to_i, 0); d(c, "usec", t_usec, 0); d(c, "tv_usec", t_usec, 0);
    d(c, "nsec", t_nsec, 0); d(c, "tv_nsec", t_nsec, 0); d(c, "subsec", t_subsec, 0); d(c, "-", t_minus, 1); d(c, "+", t_plus, 1);
    d(c, "<=>", t_cmp, 1); d(c, "eql?", t_eql, 1); d(c, "hash", t_hash, 0); d(c, "year", t_year, 0); d(c, "month", t_month, 0); d(c, "mon", t_month, 0);
    d(c, "day", t_day, 0); d(c, "mday", t_day, 0); d(c, "hour", t_hour, 0); d(c, "min", t_min, 0); d(c, "sec", t_sec, 0); d(c, "wday", t_wday, 0); d(c, "yday", t_yday, 0);
    d(c, "isdst", t_isdst, 0); d(c, "dst?", t_isdst, 0); d(c, "zone", t_zone, 0);
    d(c, "utc_offset", t_utc_offset, 0); d(c, "gmt_offset", t_utc_offset, 0); d(c, "gmtoff", t_utc_offset, 0); d(c, "utc", t_utc, 0); d(c, "gmtime", t_utc, 0);
    d(c, "getutc", t_getutc, 0); d(c, "getgm", t_getutc, 0); d(c, "localtime", t_localtime, -1); d(c, "getlocal", t_getlocal, -1);
    d(c, "utc?", t_utc_p, 0); d(c, "gmt?", t_utc_p, 0); d(c, "strftime", t_strftime, 1); d(c, "to_s", t_to_s, 0); d(c, "inspect", t_inspect, 0);
    d(c, "ctime", t_ctime, 0); d(c, "asctime", t_ctime, 0); d(c, "to_a", t_to_a, 0); d(c, "deconstruct_keys", t_deconstruct_keys, 1);
    d(c, "round", t_round, -1); d(c, "floor", t_floor, -1); d(c, "ceil", t_ceil, -1); d(c, "xmlschema", t_xmlschema, -1); crate::builtins::object::alias_builtin(c, k, "iso8601", "xmlschema");
    d(c, "sunday?", t_sunday, 0); d(c, "monday?", t_monday, 0); d(c, "tuesday?", t_tuesday, 0); d(c, "wednesday?", t_wednesday, 0);
    d(c, "thursday?", t_thursday, 0); d(c, "friday?", t_friday, 0); d(c, "saturday?", t_saturday, 0);
    k
}
