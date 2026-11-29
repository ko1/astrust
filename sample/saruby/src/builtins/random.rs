// Random: MT19937 with CRuby's seeding, real/int/range draws (same numbers for the same seed).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::bignum::*;
use crate::builtins::kernel::*;
use crate::numeric::*;
use crate::object::*;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;
use crate::args::{Args, Fixed, Rooted};
use crate::{cfa, cfa_pairs};

const N: usize = 624;
const M: usize = 397;

#[derive(Clone)]
pub struct Mt { state: [u32; N], next: usize, left: i32 }
impl Mt {
    fn new() -> Mt { Mt { state: [0; N], next: N, left: 1 } }
    fn init_genrand(&mut self, s: u32) {
        self.state[0] = s;
        for j in 1..N { self.state[j] = 1812433253u32.wrapping_mul(self.state[j - 1] ^ (self.state[j - 1] >> 30)).wrapping_add(j as u32); }
        self.left = 1; self.next = N;
    }
    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19650218);
        let (mut i, mut j) = (1usize, 0usize);
        let st = &mut self.state;
        let mut k = N.max(key.len());
        while k > 0 {
            st[i] = (st[i] ^ (st[i - 1] ^ (st[i - 1] >> 30)).wrapping_mul(1664525)).wrapping_add(key[j]).wrapping_add(j as u32);
            i += 1; j += 1;
            if i >= N { st[0] = st[N - 1]; i = 1; }
            if j >= key.len() { j = 0; }
            k -= 1;
        }
        k = N - 1;
        while k > 0 {
            st[i] = (st[i] ^ (st[i - 1] ^ (st[i - 1] >> 30)).wrapping_mul(1566083941)).wrapping_sub(i as u32);
            i += 1;
            if i >= N { st[0] = st[N - 1]; i = 1; }
            k -= 1;
        }
        st[0] = 0x80000000;
    }
    fn next_state(&mut self) {
        let st = &mut self.state;
        let twist = |u: u32, v: u32| (((u & 0x80000000) | (v & 0x7fffffff)) >> 1) ^ if v & 1 != 0 { 0x9908b0df } else { 0 };
        for p in 0..N - M { st[p] = st[p + M] ^ twist(st[p], st[p + 1]); }
        for p in N - M..N - 1 { st[p] = st[p + M - N] ^ twist(st[p], st[p + 1]); }
        st[N - 1] = st[M - 1] ^ twist(st[N - 1], st[0]);
        self.left = N as i32; self.next = 0;
    }
    pub fn genrand_int32(&mut self) -> u32 {
        self.left -= 1;
        if self.left <= 0 { self.next_state(); }
        let mut y = self.state[self.next]; self.next += 1;
        y ^= y >> 11; y ^= (y << 7) & 0x9d2c5680; y ^= (y << 15) & 0xefc60000; y ^= y >> 18;
        y
    }
}

const DBL_REDUCE_SCALE: f64 = 1.0 / 9007199254740992.0;
fn pair_to_real_excl(a: u32, b: u32) -> f64 { ((a >> 5) as f64 * 67108864.0 + (b >> 6) as f64) * DBL_REDUCE_SCALE }
fn pair_to_real_incl(a: u32, b: u32) -> f64 {
    let x = ((a as u128) << 32) | b as u128;
    let m = (1u128 << 53) | 1;
    ((x * m) >> 64) as u64 as f64 * DBL_REDUCE_SCALE
}

pub struct RRandom { pub mt: Mt, pub seed: Value }
impl RData for RRandom {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.seed); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

fn default_rnd(c: &Ctx) -> Value { c.vm().default_random.get() }
fn rr(c: &mut Ctx, v: Value) -> &mut RRandom { c.data_mut::<RRandom>(v).expect("a Random") }

/// The generator behind ob: a Random instance, the Random class (default), or None.
fn get_rnd(c: &Ctx, ob: Value) -> Option<Value> {
    if ob == NIL || ob == c.vm().c_random.get() { return Some(default_rnd(c)); }
    if c.data::<RRandom>(ob).is_some() { return Some(ob); }
    None
}

fn fill_random_words(n: usize) -> Vec<u32> {
    let mut buf = vec![0u8; n * 4];
    // SecureRandom asks for a few bytes at a time: read 4 KiB per open (no fd kept, so fd numbers stay CRuby's);
    // the pool is per process, never shared with a forked child
    thread_local! { static POOL: std::cell::RefCell<(i32, Vec<u8>)> = const { std::cell::RefCell::new((0, Vec::new())) }; }
    let ok = POOL.with(|p| {
        let mut p = p.borrow_mut();
        let pid = crate::builtins::sys::getpid();
        if p.0 != pid { *p = (pid, Vec::new()); }
        if p.1.len() < buf.len() {
            let mut more = vec![0u8; buf.len().max(4096)];
            let read = std::fs::File::open("/dev/urandom").and_then(|mut f| { use std::io::Read; f.read_exact(&mut more) }).is_ok();
            if !read { return false; }
            p.1.extend_from_slice(&more);
        }
        let k = p.1.len() - buf.len();
        buf.copy_from_slice(&p.1[k..]);
        p.1.truncate(k);
        true
    });
    if !ok {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(1);
        for (i, b) in buf.iter_mut().enumerate() { *b = (t >> ((i % 16) * 8)) as u8 ^ (std::process::id() as u8).wrapping_mul(i as u8 + 1); }
    }
    buf.chunks(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}
fn make_seed_value(c: &mut Ctx, mut w: Vec<u32>) -> Value {
    if *w.last().unwrap() <= 1 { w.push(1); }
    c.big_to_value(BigInt::from_words(false, &w))
}
/// Seeds the generator of `r` with Integer `seed`.
fn rand_init(c: &mut Ctx, r: Value, seed: Value) {
    let b = c.to_big(seed);
    let mt = &mut rr(c, r).mt;
    let mut w = b.mag.clone();
    if w.is_empty() { w.push(0); }
    if w.len() == 1 { mt.init_genrand(w[0]); }
    else {
        if *w.last().unwrap() == 1 { w.pop(); }
        mt.init_by_array(&w);
    }
}
fn rand_init_default(c: &mut Ctx, mt: &mut Mt) -> Value {
    let w = fill_random_words(4);
    mt.init_by_array(&w);
    make_seed_value(c, w)
}

// ---- draws (rnd = Some(generator) or None for a duck-typed object using #bytes) ------------

fn obj_bytes(c: &mut Ctx, ob: impl Rooted, n: usize) -> Result<Vec<u8>, Esc> {
    let v = funcall_public(c, ob.v(c), intern(b"bytes"), &[Value::fix(n as i64)], std::ptr::null())?;
    if !is_string(v) { return type_err(c, format!("wrong argument type {} (expected String)", class_name_for_err(c, v))); }
    let b = c.str_bytes(v).to_vec();
    if b.len() < n { return err(c, c.vm().c_range_error.get(), format!("random data too short {}", b.len())); }
    if b.len() > n { return err(c, c.vm().c_range_error.get(), format!("random data too long {}", b.len())); }
    Ok(b)
}
// the generator is looked up from `ob` at each draw (get_rnd): a Value kept across #bytes / allocations would go stale
fn int32(c: &mut Ctx, ob: impl Rooted) -> Result<u32, Esc> {
    match get_rnd(c, ob.v(c)) { Some(r) => Ok(rr(c, r).mt.genrand_int32()), None => { let b = obj_bytes(c, ob, 4)?; Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]])) } }
}
fn random_real(c: &mut Ctx, ob: impl Rooted, excl: bool) -> Result<f64, Esc> {
    let (a, b) = match get_rnd(c, ob.v(c)) {
        Some(r) => { let m = &mut rr(c, r).mt; (m.genrand_int32(), m.genrand_int32()) }
        None => { let x = obj_bytes(c, ob, 8)?; (u32::from_le_bytes([x[0], x[1], x[2], x[3]]), u32::from_le_bytes([x[4], x[5], x[6], x[7]])) }
    };
    Ok(if excl { pair_to_real_excl(a, b) } else { pair_to_real_incl(a, b) })
}
fn make_mask(mut x: u64) -> u64 { x |= x >> 1; x |= x >> 2; x |= x >> 4; x |= x >> 8; x |= x >> 16; x |= x >> 32; x }
fn limited_rand(c: &mut Ctx, ob: impl Rooted, limit: u64) -> Result<u64, Esc> {
    if limit == 0 { return Ok(0); }
    let Some(r) = get_rnd(c, ob.v(c)) else {
        let w = 64 - limit.leading_zeros();
        let n = if w > 32 { 8 } else { 4 };
        let mask = if w >= 64 { u64::MAX } else { !(u64::MAX << w) };
        let full = if n == 8 { u64::MAX } else { 0xffff_ffff };
        let (mut bits, mut rest) = (0u64, 0u64);
        loop {
            if mask & !rest != 0 {
                let b = obj_bytes(c, ob, n)?;
                let mut a = [0u8; 8]; a[..n].copy_from_slice(&b);
                bits = u64::from_le_bytes(a); rest = full;
            }
            let val = bits & mask;
            bits = if w >= 64 { 0 } else { bits >> w }; rest = if w >= 64 { 0 } else { rest >> w };
            if val <= limit { return Ok(val); }
        }
    };
    Ok(limited_rand_mt(&mut rr(c, r).mt, limit))
}
fn limited_rand_mt(mt: &mut Mt, limit: u64) -> u64 {
    if limit == 0 { return 0; }
    let mask = make_mask(limit);
    if limit > 0xffff_ffff {
        'retry: loop {
            let mut val = 0u64;
            for i in (0..2).rev() {
                if (mask >> (i * 32)) & 0xffff_ffff != 0 {
                    val |= (mt.genrand_int32() as u64) << (i * 32);
                    val &= mask;
                    if limit < val { continue 'retry; }
                }
            }
            return val;
        }
    }
    loop { let v = mt.genrand_int32() as u64 & mask; if v <= limit { return v; } }
}
fn limited_big_rand(c: &mut Ctx, ob: impl Rooted, limit: &BigInt) -> RV {
    let lim = &limit.mag;
    let len = lim.len();
    if get_rnd(c, ob.v(c)).is_none() {
        // MS-word-first draws from #bytes
        let nlz = lim[len - 1].leading_zeros();
        let mask = u32::MAX >> nlz;
        loop {
            let b = obj_bytes(c, ob, len * 4)?;
            let mut r: Vec<u32> = b.chunks(4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]])).collect();
            r[0] &= mask;
            let msw: Vec<u32> = lim.iter().rev().copied().collect();
            let mut ok = true;
            for i in 0..len { if msw[i] < r[i] { ok = false; break; } if r[i] < msw[i] { break; } }
            if ok { r.reverse(); return Ok(c.big_to_value(BigInt::from_words(false, &r))); }
        }
    }
    'retry: loop {
        let mut out = vec![0u32; len];
        let mut mask = 0u32; let mut boundary = true;
        for i in (0..len).rev() {
            let l = lim[i];
            mask = if mask != 0 { u32::MAX } else { make_mask(l as u64) as u32 };
            let mut r = 0;
            if mask != 0 {
                r = int32(c, ob)? & mask;
                if boundary { if l < r { continue 'retry; } if r < l { boundary = false; } }
            }
            out[i] = r;
        }
        return Ok(c.big_to_value(BigInt::from_words(false, &out)));
    }
}
/// rb_random_ulong_limited: [0, limit] from a Random, the Random class, or any object's public #rand(limit + 1).
pub fn ulong_limited(c: &mut Ctx, ob: Value, limit: u64) -> Result<u64, Esc> {
    if let Some(r) = get_rnd(c, ob) { return Ok(limited_rand_mt(&mut rr(c, r).mt, limit)); }
    if limit == 0 { return Ok(0); }
    // ob parked: the limit may be a Bignum
    let v = c.park(1, |c, p| { p.set(0, ob); let lim = c.int_from_i128(limit as i128 + 1); funcall_public(c, p.get(0), intern(b"rand"), &[lim], std::ptr::null()) })?;
    if is_bignum(v) && c.big(v).to_i64().is_none() { return err(c, c.vm().c_range_error.get(), "bignum too big to convert into 'unsigned long'"); }
    let r = crate::builtins::numeric_methods::num_to_long(c, v)?;
    if r < 0 { return err(c, c.vm().c_range_error.get(), format!("random number too small {}", r)); }
    if r as u64 > limit { return err(c, c.vm().c_range_error.get(), format!("random number too big {}", r)); }
    Ok(r as u64)
}

fn rand_int(c: &mut Ctx, ob: impl Rooted, vmax: Value, restrictive: bool) -> Result<Option<Value>, Esc> {
    if vmax.is_fixnum() {
        let mut max = vmax.as_fix();
        if max == 0 { return Ok(None); }
        if max < 0 { if restrictive { return Ok(None); } max = -max; }
        let r = limited_rand(c, ob, (max - 1) as u64)?;
        return Ok(Some(c.int_from_i128(r as i128)));
    }
    let mut b = c.to_big(vmax);
    if b.is_zero() { return Ok(None); }
    if b.neg { if restrictive { return Ok(None); } b = b.neg(); }
    let b = b.sub(&BigInt::from_i64(1));
    if let Some(m) = b.to_i64() { if Value::fixable(m) {
        if m == -1 { return Ok(None); }
        let r = limited_rand(c, ob, m as u64)?;
        return Ok(Some(c.int_from_i128(r as i128)));
    } }
    Ok(Some(limited_big_rand(c, ob, &b)?))
}

fn domain_error<T>(c: &mut Ctx) -> Result<T, Esc> {
    let k = Some(crate::builtins::exception::errno_class(c, 33));
    match k {
        Some(k) => { let e = funcall(c, k, s::new, &[], std::ptr::null())?; Err(raise_exc(c, e)) }
        None => err(c, c.vm().c_argument_error.get(), "Numerical argument out of domain"),
    }
}
fn float_value(c: &mut Ctx, f: f64) -> Result<f64, Esc> { if !f.is_finite() { return domain_error(c); } Ok(f) }
pub(crate) fn check_to_int(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if is_integer(v) { return Ok(Some(v)); }
    if v.is_heap() && !is_float(v) && respond_to(c, v, s::to_int, true) {
        let r = funcall(c, v, s::to_int, &[], std::ptr::null())?;
        if is_integer(r) { return Ok(Some(r)); }
    }
    Ok(None)
}
fn check_to_float(c: &mut Ctx, v: Value) -> Result<Option<f64>, Esc> {
    if is_float(v) { return Ok(Some(float_val(v))); }
    if !is_kind_of(c, v, c.vm().c_numeric.get()) && !v.is_fixnum() { return Ok(None); }
    if let Some(f) = c.num_to_f64(v) { return Ok(Some(f)); }
    let r = funcall(c, v, s::to_f, &[], std::ptr::null())?;
    Ok(if is_float(r) { Some(float_val(r)) } else { None })
}

enum Draw { Val(Value), False }

fn rand_range(c: &mut Ctx, ob: impl Rooted, range: impl Rooted) -> Result<Draw, Esc> {
    if !is_range(range.v(c)) { return Ok(Draw::False); }
    let (beg, end, excl) = c.range(range.v(c));
    // slots: begin, end, end - begin, the draw
    c.park(4, |c, q| {
    q.set(0, beg); q.set(1, end);
    if beg == NIL || end == NIL { return domain_error(c); }
    if !respond_to(c, q.get(1), s::minus, true) { return Ok(Draw::False); }
    q.set(2, funcall(c, q.get(1), s::minus, &[q.get(0)], std::ptr::null())?);
    let iv = if is_float(q.get(2)) { None } else { check_to_int(c, q.get(2))? };
    if let Some(vm_) = iv {
        let mut vmax = vm_; let mut excl = excl;
        loop {
            if vmax.is_fixnum() {
                let max = vmax.as_fix() - excl as i64;
                if max >= 0 { let r = limited_rand(c, ob, max as u64)?; q.set(3, c.int_from_i128(r as i128)); }
                break;
            }
            let b = c.to_big(vmax);
            if !b.neg && !b.is_zero() {
                let b = if excl { b.sub(&BigInt::from_i64(1)) } else { b };
                let bv = c.big_to_value(b.clone());
                if bv.is_fixnum() { vmax = bv; excl = false; continue; }
                q.set(3, limited_big_rand(c, ob, &b)?);
            }
            break;
        }
    } else if let Some(mut max) = check_to_float(c, q.get(2))? {
        let (mut scale, mut mid) = (1.0, 0.5);
        if max.is_infinite() {
            let bf = match check_to_float(c, q.get(0))? { Some(f) => f, None => return type_err(c, "can't convert into Float") };
            let ef = match check_to_float(c, q.get(1))? { Some(f) => f, None => return type_err(c, "can't convert into Float") };
            let min = float_value(c, bf)? / 2.0;
            max = float_value(c, ef)? / 2.0;
            scale = 2.0; mid = max + min; max -= min;
        } else if max.is_nan() { return domain_error(c); }
        if max > 0.0 {
            let r = random_real(c, ob, excl)?;
            if scale > 1.0 { return Ok(Draw::Val(c.float_new((r - 0.5) * max * scale + mid))); }
            q.set(3, c.float_new(r * max));
        } else if max == 0.0 && !excl { q.set(3, c.float_new(0.0)); }
    }
    if q.get(0).is_fixnum() && q.get(3).is_fixnum() { return Ok(Draw::Val(c.int_from_i64(q.get(0).as_fix() + q.get(3).as_fix()))); }
    if q.get(3) == NIL { return Ok(Draw::Val(NIL)); }
    if is_bignum(q.get(3)) { return Ok(Draw::Val(funcall(c, q.get(3), s::plus, &[q.get(0)], std::ptr::null())?)); }
    if is_float(q.get(3)) { if let Some(f) = check_to_float(c, q.get(0))? { return Ok(Draw::Val(c.float_new(float_val(q.get(3)) + f))); } }
    Ok(Draw::Val(funcall(c, q.get(0), s::plus, &[q.get(3)], std::ptr::null())?))
    })
}

fn rand_random(c: &mut Ctx, ob: impl Rooted, a: Args) -> Result<Draw, Esc> {
    a.check_argc(c, 0, 1)?;
    if a.is_empty() { let r = random_real(c, ob, true)?; return Ok(Draw::Val(c.float_new(r))); }
    let vmax = a.arg(0);
    if vmax.v(c) == NIL { return Ok(Draw::Val(NIL)); }
    if !is_float(vmax.v(c)) {
        if let Some(v) = check_to_int(c, vmax.v(c))? { return Ok(Draw::Val(rand_int(c, ob, v, true)?.unwrap_or(NIL))); }
    }
    if let Some(f) = check_to_float(c, vmax.v(c))? {
        let max = float_value(c, f)?;
        if max < 0.0 { return Ok(Draw::Val(NIL)); }
        let mut r = random_real(c, ob, true)?;
        if max > 0.0 { r *= max; }
        return Ok(Draw::Val(c.float_new(r)));
    }
    rand_range(c, ob, vmax)
}
fn invalid_argument<T>(c: &mut Ctx, v: Value) -> Result<T, Esc> {
    let s = funcall(c, v, s::to_s, &[], std::ptr::null())?;
    let st = if is_string(s) { String::from_utf8_lossy(c.str_bytes(s)).into_owned() } else { String::new() };
    arg_err(c, format!("invalid argument - {}", st))
}
fn check_random_number(c: &mut Ctx, d: Draw, a: Args) -> RV {
    match d {
        Draw::False => { crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?; Ok(NIL) }
        Draw::Val(v) if v == NIL => invalid_argument(c, a.get(0).map_or(NIL, |x| x.v(c))),
        Draw::Val(v) => Ok(v),
    }
}

cfa!(r_rand, |c, a, _b| {
    let d = rand_random(c, a.recv(), a)?;
    check_random_number(c, d, a)
});
cfa!(r_random_number, |c, a, _b| {
    match rand_random(c, a.recv(), a)? {
        Draw::Val(v) if v == NIL => { let r = random_real(c, a.recv(), true)?; Ok(c.float_new(r)) }
        Draw::Val(v) => Ok(v),
        Draw::False => invalid_argument(c, a.arg(0).v(c)),
    }
});
/// Kernel#rand
pub fn rand_value(c: &mut Ctx, vmax: Value) -> RV { crate::args::rooted(c, vmax, |c, vx| rand_value_r(c, vx)) }
fn rand_value_r(c: &mut Ctx, vmax: impl Rooted) -> RV {
    let ob = Fixed::imm(NIL);
    if vmax.v(c) != NIL {
        if let Draw::Val(v) = rand_range(c, ob, vmax)? { return Ok(v); }
        let vi = if is_float(vmax.v(c)) {
            let f = float_val(vmax.v(c));
            if !f.is_finite() { return err(c, c.vm().c_float_domain_error.get(), float_to_s(f)); }
            crate::builtins::numeric_methods::f64_to_int(c, f)
        } else { crate::builtins::numeric_methods::to_integer(c, vmax.v(c))? };
        if vi != Value::fix(0) { if let Some(v) = rand_int(c, ob, vi, false)? { return Ok(v); } }
    }
    let r = random_real(c, ob, true)?;
    Ok(c.float_new(r))
}
cfa!(k_rand, |c, a, _b| { a.check_argc(c, 0, 1)?; match a.get(0) { Some(x) => rand_value_r(c, x), None => rand_value_r(c, Fixed::imm(NIL)) } });
cfa!(k_srand, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    let seed = if a.is_empty() { make_seed_value(c, fill_random_words(4)) } else { crate::builtins::numeric_methods::to_integer(c, a.arg(0).v(c))? };
    let d = default_rnd(c);
    let old = rr(c, d).seed;
    rand_init(c, d, seed);
    rr(c, d).seed = seed;
    Ok(old)
});

fn bytes_of(c: &mut Ctx, ob: impl Rooted, n: impl Rooted) -> RV {
    let n = crate::builtins::numeric_methods::num_to_long(c, n.v(c))?;
    if n < 0 { return arg_err(c, format!("negative string size (or size too big)")); }
    let mut out = Vec::new();
    if n == i64::MAX { return err(c, c.vm().c_no_memory_error.get(), "too large allocation size"); }
    if out.try_reserve_exact(n as usize).is_err() { return err(c, c.vm().c_no_memory_error.get(), "failed to allocate memory"); }
    let r = get_rnd(c, ob.v(c)).expect("a Random");
    let mt = &mut rr(c, r).mt;
    let mut left = n as usize;
    while left > 0 { let mut x = mt.genrand_int32(); for _ in 0..left.min(4) { out.push(x as u8); x >>= 8; } left -= left.min(4); }
    Ok(c.str_from_vec_enc(out, ENC_BINARY))
}
cfa!(r_bytes, |c, a, _b| {
    if get_rnd(c, a.recv().v(c)).is_none() { return type_err(c, "wrong argument type"); }
    bytes_of(c, a.recv(), a.arg(0))
});
cfa!(r_init, |c, a, _b| {
    let s = a.recv();
    a.check_argc(c, 0, 1)?;
    if is_frozen(s.v(c)) { let ins = inspect_str(c, s.v(c))?; return err(c, c.vm().c_frozen_error.get(), format!("can't modify frozen Random: {}", ins)); }
    if c.data::<RRandom>(s.v(c)).is_none() { return type_err(c, "undefined random interface") }
    if a.is_empty() {
        let mut mt = Mt::new(); let sd = rand_init_default(c, &mut mt);
        let r = rr(c, s.v(c)); r.mt = mt; r.seed = sd;
    } else {
        let sd = crate::builtins::numeric_methods::to_integer(c, a.arg(0).v(c))?;
        // to_int may have run Ruby code: check the receiver again
        if c.data::<RRandom>(s.v(c)).is_none() { return type_err(c, "undefined random interface") }
        rand_init(c, s.v(c), sd); rr(c, s.v(c)).seed = sd;
    }
    Ok(s.v(c))
});
cfa!(r_seed, |c, a, _b| Ok(c.data::<RRandom>(a.recv().v(c)).map(|r| r.seed).unwrap_or(NIL)));
cfa!(r_eq, |c, a, _b| {
    let (s, o) = (a.recv().v(c), a.arg(0).v(c));
    if real_class_of(c, s) != real_class_of(c, o) { return Ok(FALSE); }
    let (Some(x), Some(y)) = (c.data::<RRandom>(s), c.data::<RRandom>(o)) else { return Ok(FALSE) };
    if x.mt.state != y.mt.state || x.mt.next != y.mt.next || x.mt.left != y.mt.left { return Ok(FALSE); }
    Ok(Value::bool(icmp_eq(c, x.seed, y.seed)))
});
fn icmp_eq(c: &Ctx, a: Value, b: Value) -> bool { is_integer(a) && is_integer(b) && c.to_big(a) == c.to_big(b) }
cfa!(r_init_copy, |c, a, _b| {
    let (sv, ov) = (a.recv().v(c), a.arg(0).v(c));
    if let Some((r, others)) = c.data_mut_and::<RRandom>(sv) {
        if let Some(o) = others.data::<RRandom>(ov) { r.mt = o.mt.clone(); r.seed = o.seed; }
    }
    Ok(a.recv().v(c))
});
cfa!(r_state, |c, a, _b| {
    let w = rr(c, a.recv().v(c)).mt.state.to_vec();
    Ok(c.big_to_value(BigInt::from_words(false, &w)))
});
cfa!(r_left, |c, a, _b| Ok(Value::fix(rr(c, a.recv().v(c)).mt.left as i64)));
// rand_mt_dump: [state, left, seed]
cfa!(r_mdump, |c, a, b| {
    let st = r_state(c, a.recv().v(c), &[], b)?;
    let l = r_left(c, a.recv().v(c), &[], b)?;
    let sd = rr(c, a.recv().v(c)).seed;
    Ok(c.ary_from_vec(vec![st, l, sd]))
});
cfa!(r_mload, |c, a, _b| {
    let (s, d) = (a.recv(), a.arg(0));
    check_frozen(c, s.v(c))?;
    if !is_array(d.v(c)) { return type_err(c, format!("wrong argument type {} (expected Array)", class_name_for_err(c, d.v(c)))); }
    let n = c.ary_len(d.v(c));
    if !(1..=3).contains(&n) { return arg_err(c, "wrong dump data"); }
    let state = c.ary_get(d.v(c), 0);
    let left = if n >= 2 { c.ary_get(d.v(c), 1) } else { Value::fix(1) };
    // the seed is read up front (as CRuby does) and parked across num_to_long / to_int
    c.park(1, |c, q| {
    q.set(0, if n >= 3 { c.ary_get(d.v(c), 2) } else { Value::fix(0) });
    let big = c.to_big(state);
    let x = crate::builtins::numeric_methods::num_to_long(c, left)?;
    if !(0..=N as i64).contains(&x) { return arg_err(c, "wrong value"); }
    let seed = check_to_int(c, q.get(0))?.unwrap_or(Value::fix(0));
    let r = rr(c, s.v(c));
    for (i, w) in r.mt.state.iter_mut().enumerate() { *w = big.mag.get(i).copied().unwrap_or(0); }
    r.mt.left = x as i32;
    r.mt.next = N - x as usize + 1;
    r.seed = seed;
    Ok(s.v(c))
    })
});
cfa!(s_new_seed, |c, a, _b| Ok(make_seed_value(c, fill_random_words(4))));
cfa!(s_seed, |c, a, _b| { let d = default_rnd(c); Ok(rr(c, d).seed) });
cfa!(s_bytes, |c, a, _b| bytes_of(c, Fixed::imm(NIL), a.arg(0)));
cfa!(s_urandom, |c, a, _b| {
    let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "negative string size (or size too big)"); }
    let w = fill_random_words((n as usize + 3) / 4);
    let b: Vec<u8> = w.iter().flat_map(|x| x.to_le_bytes()).take(n as usize).collect();
    Ok(c.str_from_vec_enc(b, ENC_BINARY))
});

pub fn alloc_data(c: &mut Ctx, klass: Value) -> Result<Option<Value>, Esc> {
    if crate::builtins::inherits(c, klass, c.vm().c_random.get()) {
        let mut mt = Mt::new(); mt.init_genrand(0);
        return Ok(Some(c.alloc(klass, Body::Data(Box::new(RRandom { mt, seed: Value::fix(0) })))));
    }
    Ok(None)
}
pub fn dup_data(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if let Some(r) = c.data::<RRandom>(v) {
        let (mt, seed) = (r.mt.clone(), r.seed);
        return Ok(Some(c.alloc_with(real_class_of(c, v), move || Body::Data(Box::new(RRandom { mt, seed })))));
    }
    Ok(None)
}

/// Boot: defines Random; returns (Random, the default generator).
pub fn init(c: &mut Ctx) -> (Value, Value) {
    cfa_pairs!(r_rand, r_random_number, k_rand, k_srand, r_bytes, r_init, r_seed, r_eq, r_init_copy, r_state, r_left, r_mdump, r_mload, s_new_seed, s_seed, s_bytes, s_urandom);
    let vmr = c.vm();
    let base = new_class(c, vmr.c_object.get());
    class_set_alloc(c, base, AllocKind::None);
    let r = define_class(c, "Random", base);
    class_set_alloc(c, r, AllocKind::None);
    const_set(c, r, intern(b"Base"), base);
    crate::vm::name_class(c, base, r, intern(b"Base"));
    define_private_cfunc(c, base, "initialize", r_init, -1);
    define_cfunc(c, base, "rand", r_rand, -1);
    define_cfunc(c, base, "bytes", r_bytes, 1);
    define_cfunc(c, base, "seed", r_seed, 0);
    define_private_cfunc(c, r, "initialize_copy", r_init_copy, 1);
    define_private_cfunc(c, r, "marshal_dump", r_mdump, 0);
    define_private_cfunc(c, r, "marshal_load", r_mload, 1);
    define_private_cfunc(c, r, "state", r_state, 0);
    define_private_cfunc(c, r, "left", r_left, 0);
    define_cfunc(c, r, "==", r_eq, 1);
    define_singleton_cfunc(c, r, "srand", k_srand, -1);
    define_singleton_cfunc(c, r, "rand", r_rand, -1);
    define_singleton_cfunc(c, r, "bytes", s_bytes, 1);
    define_singleton_cfunc(c, r, "seed", s_seed, 0);
    define_singleton_cfunc(c, r, "new_seed", s_new_seed, 0);
    define_singleton_cfunc(c, r, "urandom", s_urandom, 1);
    let fm = define_module_under(c, r, "Formatter");
    define_cfunc(c, fm, "random_number", r_random_number, -1);
    define_cfunc(c, fm, "rand", r_random_number, -1);
    include_module(c, base, fm);
    let sb = singleton_class(c, base);
    include_module(c, sb, fm);
    define_module_function(c, vmr.m_kernel.get(), "rand", k_rand, -1);
    define_module_function(c, vmr.m_kernel.get(), "srand", k_srand, -1);
    let mut mt = Mt::new();
    let w = fill_random_words(4);
    mt.init_by_array(&w);
    let mut w = w; if *w.last().unwrap() <= 1 { w.push(1); }
    // top word > 1: at least 2**96, a bignum
    let sd = c.alloc(vmr.c_integer.get(), Body::Bignum(Box::new(BigInt::from_words(false, &w))));
    crate::heap::obj_set_flags(sd, FL_FROZEN);
    // the seed parked: the allocation of the generator may collect before its body is made
    let d = c.park_low(1, |c, p| { p.set(0, sd); c.alloc_with(r, move || Body::Data(Box::new(RRandom { mt, seed: p.get(0) }))) });
    (r, d)
}
