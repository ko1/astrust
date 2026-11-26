// Fixture for the saruby GC-rooting queries: a miniature of saruby's API (names and shapes as in
// sample/saruby/src).  Lines marked `TP` must be reported, `TN` must not.  run.sh counts them.
#![allow(dead_code, unused)]
use std::cell::Cell;

#[derive(Copy, Clone, PartialEq, Eq)]
pub struct Value(u64);
pub const NIL: Value = Value(4);
impl Value {
    pub fn fix(i: i64) -> Value { Value(((i << 1) | 1) as u64) }
}
#[derive(Copy, Clone, PartialEq, Eq)]
pub struct Sym(pub u32);
pub struct Esc;
pub type RV = Result<Value, Esc>;

pub struct Ctx { stack: Vec<Cell<Value>>, sp: usize }
pub struct Park<'s> { base: usize, _b: std::marker::PhantomData<&'s ()> }
impl<'s> Park<'s> {
    pub fn get(&self, _i: usize) -> Value { NIL }
    pub fn set(&self, _i: usize, _v: Value) {}
}

// the seeds are found by file name (src/gc.rs in saruby)
pub mod gc;

impl Ctx {
    pub fn str_new(&mut self, _b: &[u8]) -> Value { gc::alloc(self, NIL) }
    pub fn ary_new(&mut self) -> Value { gc::alloc(self, NIL) }
    // takes &mut Ctx but never allocates (Vec growth only)
    pub fn ary_push(&mut self, _a: Value, _v: Value) { self.sp += 1; }
    pub fn ary_get(&self, _a: Value, _i: usize) -> Value { NIL }
    pub fn ary_len(&self, _a: Value) -> usize { 0 }
    pub fn park<R>(&mut self, _n: usize, f: impl for<'s> FnOnce(&mut Ctx, Park<'s>) -> Result<R, Esc>) -> Result<R, Esc> {
        f(self, Park { base: 0, _b: std::marker::PhantomData })
    }
}

pub fn funcall(c: &mut Ctx, recv: Value, _mid: Sym, _args: &[Value]) -> RV { Ok(c.str_new(b"r")) }
pub fn inspect(c: &mut Ctx, v: Value) -> RV { funcall(c, v, Sym(1), &[]) }
fn consume(_v: Value) {}
fn read_only(c: &Ctx, v: Value) -> usize { c.ary_len(v) }

// ---- true positives ----

pub fn tp_fresh_across_alloc(c: &mut Ctx) -> Value {
    let a = c.str_new(b"a");
    let _b = c.str_new(b"b");
    a // TP value_after_gc
}

pub fn tp_fresh_across_funcall(c: &mut Ctx, x: Value) -> RV {
    let s = c.ary_new();
    funcall(c, x, Sym(2), &[])?; // TP param_after_gc (x after ary_new)
    c.ary_push(s, x); // TP value_after_gc; x: 2nd read of the same param (rows are per binding, first read only)
    Ok(NIL)
}

pub fn tp_try_result(c: &mut Ctx, x: Value) -> RV {
    let r = inspect(c, x)?;
    let _t = c.str_new(b"t");
    Ok(r) // TP value_after_gc
}

pub fn tp_after_if(c: &mut Ctx, x: bool) -> Value {
    let mut a = c.str_new(b"a");
    if x { a = c.str_new(b"b"); }
    c.ary_new();
    a // TP value_after_gc
}

impl Ctx {
    // the checkpoint's misses k08 - k17: `for (k, v) in c.hash_pairs(h)`; inference gave this call no type
    pub fn hash_pairs(&self, _h: Value) -> Vec<(Value, Value)> { Vec::new() }
}

pub fn tp_for_over_call_result(c: &mut Ctx, h: Value) -> RV {
    for (k, _v) in c.hash_pairs(h) { // TP vec_after_gc
        inspect(c, k)?;
    }
    Ok(NIL)
}

pub fn tp_vec_across_inspect(c: &mut Ctx, keep: Value) -> RV {
    let ivs: Vec<(Sym, Value)> = vec![(Sym(1), keep)];
    for (_n, v) in ivs.iter() { // TP vec_after_gc (the loop's next read)
        inspect(c, *v)?;
    }
    Ok(NIL)
}

pub fn tp_vec_index(c: &mut Ctx, a: Value) -> RV {
    let vals: Vec<Value> = (0..c.ary_len(a)).map(|i| c.ary_get(a, i)).collect();
    let s = c.str_new(b"x");
    c.ary_push(s, vals[0]); // TP vec_after_gc
    Ok(s) // TN: no GC point since s was made (ary_push and the index do not allocate)
}

// found by the seeded-bug demo of the gate: `v.push(..)` is an SSA write of `v`, which ended the hold
pub fn tp_vec_push_then_read(c: &mut Ctx) -> Value {
    let mut keep: Vec<Value> = Vec::new();
    keep.push(c.str_new(b"x"));
    let _y = c.str_new(b"y");
    keep[0] // TP vec_after_gc
}

pub fn tn_vec_reassigned(c: &mut Ctx) -> Value {
    let mut keep: Vec<Value> = Vec::new();
    keep.push(c.str_new(b"x"));
    c.str_new(b"y");
    keep = vec![NIL];
    keep[0] // TN: assigned anew after the GC point
}

pub fn tp_param_after_funcall(c: &mut Ctx, slf: Value) -> RV {
    funcall(c, slf, Sym(3), &[])?;
    read_only(c, slf); // TP param_after_gc
    Ok(NIL)
}

pub fn tp_in_park_closure(c: &mut Ctx) -> RV {
    c.park(1, |c, q| {
        let a = c.ary_new();
        let _s = c.str_new(b"s");
        q.set(0, a); // TP value_after_gc (stored after the GC point instead of before)
        Ok(q.get(0))
    })
}

// ---- true negatives ----

pub fn tn_reread_from_park(c: &mut Ctx) -> RV {
    c.park(1, |c, q| {
        let a = c.ary_new();
        q.set(0, a);
        let s = c.str_new(b"s");
        c.ary_push(q.get(0), s); // TN: re-read from the park; s used before any GC point
        Ok(q.get(0))
    })
}

pub fn tn_consumed_as_argument(c: &mut Ctx, x: Value) -> RV {
    let s = c.str_new(b"s");
    funcall(c, x, Sym(4), &[s]) // TN: s handed to the call that may GC (its own staging roots it); x: TP param_after_gc
}

pub fn tn_immediate(c: &mut Ctx) -> Value {
    let n = Value::fix(3);
    c.str_new(b"x");
    n // TN: an immediate local (not from a may-GC call)
}

pub fn tn_redefined(c: &mut Ctx, keep: Value) -> Value {
    let mut v = c.str_new(b"a");
    c.ary_push(keep, v); // TP param_after_gc (keep after str_new)
    c.str_new(b"b");
    v = c.ary_get(keep, 0); // TN: re-read from a GC-visible Array; keep: 2nd read (per-binding rows)
    v
}

pub fn tp_and_tn_push(c: &mut Ctx) -> Value {
    let a = c.ary_new();
    let s = c.str_new(b"s");
    c.ary_push(a, s); // TP value_after_gc (a, across str_new); s: TN
    let t = c.str_new(b"t");
    c.ary_push(a, t); // a: 2nd read (per-binding rows); t: TN (ary_push takes &mut Ctx but is not a GC point)
    t // TN
}

pub fn tn_vec_after_last_gc(c: &mut Ctx, a: Value) -> RV {
    funcall(c, a, Sym(5), &[])?;
    let vals: Vec<Value> = vec![c.ary_get(a, 0)];
    consume(vals[0]); // TN: the Vec is built after the GC point
    Ok(NIL)
}

pub fn tn_cell(c: &mut Ctx, cell: &Cell<Value>) -> Value {
    c.str_new(b"x");
    cell.get() // TN: a Cell read after the GC point
}

// ---- error-path-only GC points (a raiser) and classes ----

pub fn raise_msg(c: &mut Ctx, _m: &str) -> Esc { c.str_new(b"backtrace"); Esc }
pub fn err<T>(c: &mut Ctx, m: &str) -> Result<T, Esc> { Err(raise_msg(c, m)) }
fn check_len(c: &mut Ctx, n: i64) -> Result<(), Esc> { if n > 5 { return err(c, "too big"); } Ok(()) }
fn grow(c: &mut Ctx, n: i64) -> Result<(), Esc> { if n > 5 { return err(c, "too big"); } c.str_new(b"g"); Ok(()) }
pub fn define_class_under(c: &mut Ctx, _n: &str) -> Value { c.str_new(b"klass") }

pub fn tn_raiser_only(c: &mut Ctx, x: Value) -> RV {
    check_len(c, 1)?; // GC only on the error path: not a GC point
    c.ary_push(x, NIL); // TN
    Ok(NIL)
}

pub fn tp_may_gc_beside_a_raiser(c: &mut Ctx, x: Value) -> RV {
    grow(c, 1)?;
    c.ary_push(x, NIL); // TP param_after_gc
    Ok(NIL)
}

pub fn tn_class(c: &mut Ctx) -> Value {
    let k = define_class_under(c, "K"); // a class: tagged [class], not counted
    c.str_new(b"x");
    k // TN (tagged [class])
}
