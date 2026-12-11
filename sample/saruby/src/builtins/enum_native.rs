// Native helpers for the Ruby-level Enumerable / Set / Data in prelude/core.rb.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md); builtins on the slot ABI
// (docs/gc_moving_1c_recipe.md): a run_each block gets its data Array and packed element in slots (with_dv).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::args::Rooted;
use crate::builtins::numeric_methods::num_to_long;
use crate::slots::Slot;
use crate::value::*;
use crate::vm::*;
use crate::cfa;

// Enumerable.__int(n): implicit Integer conversion (to_int) with CRuby's errors.
cfa!(e_int, |c, a, _b| {
    let n = num_to_long(c, a.arg(0).v(c))?;
    Ok(c.int_from_i64(n))
});
// Enumerable.__hash(h): implicit Hash conversion (to_hash) or TypeError.
cfa!(e_hash, |c, a, blk| {
    match crate::hash::check_hash(c, a.arg(0).v(c))? {
        Some(h) => Ok(h),
        None => type_err(c, format!("no implicit conversion of {} into Hash", crate::builtins::kernel::class_name_for_err(c, a.arg(0).v(c)))),
    }
});
// Enumerable.__argc(given, min, max): ArgumentError with CRuby's wording (max -1 = unlimited).
cfa!(e_argc, |c, a, _b| {
    argc_err(c, a.arg(0).v(c).as_fix() as usize, a.arg(1).v(c).as_fix() as i32, a.arg(2).v(c).as_fix() as i32)
});
// Enumerable.__kw(hash, *known): rb_get_kwargs' "unknown keyword(s)" ArgumentError.
cfa!(e_kw, |c, a, _b| {
    let names: Vec<String> = a.from(1).vals(c).iter().filter(|v| v.is_sym()).map(|v| crate::symbol::sym_str(v.as_sym())).collect();
    let known: Vec<&str> = names.iter().map(|n| n.as_str()).collect();
    kw_unknown(c, a.arg(0).v(c), &known)?;
    Ok(NIL)
});
// Enumerable.__to_a_n(obj, *args) / __range_sum(range, init) { }
cfa!(e_to_a_n, |c, a, _b| en_to_a_gen(c, a.arg(0), &a.from(1).vals(c)));
cfa!(e_range_sum, |c, a, b| crate::builtins::range_methods::r_sum::call(c, a.arg(0).v(c), &a.from(1).vals(c), b));

// ---- Comparable (compar.c): x <=> y always called, rb_cmpint of its answer ----
fn cmpint(c: &mut Ctx, x: impl Rooted, y: impl Rooted) -> Result<i64, Esc> {
    let r = funcall(c, x.v(c), crate::symbol::s::cmp, &[y.v(c)], std::ptr::null())?;
    crate::builtins::array_methods::cmp_result(c, r, x.v(c), y.v(c))
}
cfa!(cmp_gt, |c, a, blk| Ok(Value::bool(cmpint(c, a.recv(), a.arg(0))? > 0)));
cfa!(cmp_ge, |c, a, blk| Ok(Value::bool(cmpint(c, a.recv(), a.arg(0))? >= 0)));
cfa!(cmp_lt, |c, a, blk| Ok(Value::bool(cmpint(c, a.recv(), a.arg(0))? < 0)));
cfa!(cmp_le, |c, a, blk| Ok(Value::bool(cmpint(c, a.recv(), a.arg(0))? <= 0)));
cfa!(cmp_between, |c, a, blk| Ok(Value::bool(cmpint(c, a.recv(), a.arg(0))? >= 0 && cmpint(c, a.recv(), a.arg(1))? <= 0)));
cfa!(cmp_clamp, |c, a, blk| {
    a.check_argc(c, 1, 2)?;
    let x = a.recv();
    // q0 min, q1 max
    c.park(2, |c, q| {
        if a.len() == 1 {
            let r = a.arg(0);
            let excl = if crate::object::is_range(r.v(c)) { let (b, e, x) = c.range_parts(r.v(c)); q.set(0, b); q.set(1, e); x } else {
                let s = crate::symbol::s::begin;
                let ok = r.v(c).is_heap() && !crate::builtins::enumerator::is_arith_seq(c, r.v(c)) && respond_to(c, r.v(c), s, false) && respond_to(c, r.v(c), crate::symbol::s::end_, false) && respond_to(c, r.v(c), crate::symbol::intern(b"exclude_end?"), false);
                if !ok { return type_err(c, format!("wrong argument type {} (expected Range)", crate::builtins::kernel::class_name_for_err(c, r.v(c)))); }
                q.set(0, funcall(c, r.v(c), s, &[], std::ptr::null())?);
                q.set(1, funcall(c, r.v(c), crate::symbol::s::end_, &[], std::ptr::null())?);
                funcall(c, r.v(c), crate::symbol::intern(b"exclude_end?"), &[], std::ptr::null())?.truthy()
            };
            if q.get(1) != NIL && excl { return arg_err(c, "cannot clamp with an exclusive range"); }
        } else { q.set(0, a.arg(0).v(c)); q.set(1, a.arg(1).v(c)); }
        if q.get(0) != NIL && q.get(1) != NIL && cmpint(c, q.slot(0), q.slot(1))? > 0 { return arg_err(c, "min argument must be less than or equal to max argument"); }
        if q.get(0) != NIL {
            let n = cmpint(c, x, q.slot(0))?;
            if n == 0 { return Ok(x.v(c)); }
            if n < 0 { return Ok(q.get(0)); }
        }
        if q.get(1) != NIL && cmpint(c, x, q.slot(1))? > 0 { return Ok(q.get(1)); }
        Ok(x.v(c))
    })
});
/// obj's #each collected (enum_to_a).
fn collect(c: &mut Ctx, obj: impl Rooted, args: &[Value]) -> RV {
    if crate::gc::PRECISE && !args.is_empty() { return collect_args(c, obj, args); }
    let d = c.ary_new();
    crate::args::rooted(c, d, |c, ds| {
        run_each(c, obj, |c, ba, _, _o| with_dv(c, ba, |c, d, v| { c.ary_push(d.get(), v.get()); Ok(NIL) }), ds, args, Blk::NONE)?;
        Ok(ds.get())
    })
}
/// collect with #each's arguments: parked, they are read again after the data Array is made (a GC point).
#[cold]
#[inline(never)]
fn collect_args(c: &mut Ctx, obj: impl Rooted, args: &[Value]) -> RV {
    c.park(args.len(), |c, p| {
        for (i, &x) in args.iter().enumerate() { p.set(i, x); }
        let d = c.ary_new();
        crate::args::rooted(c, d, |c, ds| {
            let a: Vec<Value> = (0..args.len()).map(|i| p.get(i)).collect();
            run_each(c, obj, |c, ba, _, _o| with_dv(c, ba, |c, d, v| { c.ary_push(d.get(), v.get()); Ok(NIL) }), ds, &a, Blk::NONE)?;
            Ok(ds.get())
        })
    })
}
// Enumerable.__to_a(obj): obj's #each collected (enum_to_a), for the Enumerable methods that sort
cfa!(e_to_a, |c, a, blk| collect(c, a.arg(0), &[]));
#[inline(never)]
fn en_sort_by_gen(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk) -> RV {
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, slf.v(c), crate::symbol::intern(b"sort_by"), a); }
    // the block runs inside #each (a Set#add there is an error), as enum.c sort_by_i does
    let d = c.ary_new_from(&[NIL, NIL]);
    with_slot(c, d, |c, ds| {
        let keys = c.ary_new();
        c.ary_mut(ds.get())[0] = keys;
        let vals = c.ary_new();
        c.ary_mut(ds.get())[1] = vals;
        run_each(c, slf, |c, ba, _, o| { let n = ba.len(); with_dv(c, ba, |c, d, v| {
            let k = enum_yield(c, o, n, v.get())?;
            let (ks, vs) = (c.ary_get(d.get(), 0), c.ary_get(d.get(), 1));
            c.ary_push(ks, k);
            c.ary_push(vs, v.get());
            Ok(NIL)
        }) }, ds, &[], blk)?;
        let (ks, vs) = (c.ary_get(ds.get(), 0), c.ary_get(ds.get(), 1));
        crate::builtins::array_methods::sort_by_keys(c, ks, vs)
    })
}
pub fn init_comparable(c: &mut Ctx, m: Value) {
    define_cfunc(c, m, ">", cmp_gt, 1); define_cfunc(c, m, ">=", cmp_ge, 1);
    define_cfunc(c, m, "<", cmp_lt, 1); define_cfunc(c, m, "<=", cmp_le, 1);
    define_cfunc(c, m, "between?", cmp_between, 2); define_cfunc(c, m, "clamp", cmp_clamp, -1);
}

// Enumerable.__ivget / __ivset: hidden (non-@) instance slots for Data members; set ignores frozen.
cfa!(e_enum_inited, |c, a, _b| { crate::builtins::enumerator::mark_inited(c, a.arg(0).v(c)); Ok(NIL) });
cfa!(e_ivget, |c, a, _b| { Ok(ivar_get(c, a.arg(0).v(c), a.arg(1).v(c).as_sym())) });
fn ivset_do(c: &mut Ctx, a: crate::args::Args) -> RV {
    if !a.arg(0).v(c).is_heap() || !a.arg(1).v(c).is_sym() { return type_err(c, "bad hidden ivar"); }
    ivar_set_raw(c, a.arg(0).v(c), a.arg(1).v(c).as_sym(), a.arg(2).v(c));
    Ok(a.arg(2).v(c))
}
cfa!(e_ivset, |c, a, blk| ivset_do(c, a));

// __ivinit: __ivset for an initialize (a frozen receiver is a FrozenError).
cfa!(e_ivinit, |c, a, blk| { check_frozen(c, a.arg(0).v(c))?; ivset_do(c, a) });

/// Does recv's #each differ from `native` (a subclass or singleton overrode it)?
pub fn each_overridden(c: &Ctx, recv: Value, native: CFunc) -> bool {
    match c.method_entry(class_of(recv), crate::symbol::s::each) {
        Some(me) => match me.kind { MKind::Cfunc(f, _) => f as *const () as usize != native as *const () as usize, _ => true },
        None => true,
    }
}

/// Call Enumerable's own implementation of mid on recv (for natives whose #each was overridden).
pub fn call_enumerable(c: &mut Ctx, recv: Value, mid: &str, args: &[Value], blk: Blk) -> RV {
    let m = c.vm().m_enumerable.get();
    call_method_of(c, m, recv, crate::symbol::intern(mid.as_bytes()), args, blk)
}
/// Call `klass`'s implementation of mid (found from klass up) on recv, as rb_call_super does.
pub fn call_method_of(c: &mut Ctx, klass: Value, recv: Value, mid: Sym, args: &[Value], blk: Blk) -> RV {
    let me = lookup_method(c, klass, mid);
    call_me(c, me, recv, mid, args, blk)
}
/// Call method entry `me` (found for mid; null: a plain call of mid) on recv as an fcall.
pub fn call_me(c: &mut Ctx, me: *const MethodEntry, recv: Value, mid: Sym, args: &[Value], blk: Blk) -> RV {
    // the forwarding cfunc's own arguments: its keywords go on
    let kw = kw_arg(c, args).is_some();
    if me.is_null() || !c.has_room(args.len() + 2) { return funcall_kw(c, recv, mid, args, blk, kw); }
    let base = c.top();
    base[0].set(recv);
    base[1].set(NIL);
    for (i, a) in args.iter().enumerate() { base[2 + i].set(*a); }
    c.set_sp(base, 2 + args.len());
    let r = invoke(c, me, recv, base, args.len() as u32, blk, CF_FCALL | if kw { CF_KW } else { 0 });
    c.set_sp(base, 0);
    r
}

// ---- native Enumerable (hot methods): iterate with #each and a Rust block ----------------------
// The packed element is CRuby's ENUM_WANT_SVALUE: 0 args -> nil, 1 -> it, n -> [args].
use crate::array::*;
use crate::symbol::s;

/// enum.c enum_yield: one packed element; from a multi-value #each a lambda block gets it as rb_yield_force_blockarg.
#[inline(always)]
fn enum_yield(c: &mut Ctx, o: Blk, argc: usize, v: Value) -> RV {
    if argc == 1 { yield1(c, o, v) } else { enum_yield_n(c, o, argc, v) }
}
#[cold]
#[inline(never)]
fn enum_yield_n(c: &mut Ctx, o: Blk, argc: usize, v: Value) -> RV {
    if argc > 1 { crate::builtins::hash_methods::yield_forced(c, o, v) } else { yield_block(c, o, &[]) }
}
#[inline]
fn pack(c: &mut Ctx, args: &[Value]) -> Value { match args.len() { 0 => NIL, 1 => args[0], _ => c.ary_new_from(args) } }
/// A run_each block's body with its data `d` and the packed element in slots: the body collects.
#[inline(always)]
fn with_dv(c: &mut Ctx, a: crate::args::Args, f: impl FnOnce(&mut Ctx, &Slot, &Slot) -> RV) -> RV {
    c.park(1, |c, q| {
        let v = match a.len() { 0 => NIL, 1 => a.arg(0).v(c), _ => { let vs = a.vals(c); c.ary_new_from(&vs) } };
        q.set(0, v); f(c, a.recv_slot(), q.slot(0))
    })
}
/// Run recv.each with a Rust block over the data in `ds`; Ok(true) if it was stopped early by `enum_stop`.
/// `f` gets `blk` as its last argument: the Cfunc block's outer block, promoted with it if #each keeps it.
fn run_each(c: &mut Ctx, recv: impl Rooted, f: CBlockFn, ds: &Slot, args: &[Value], blk: Blk) -> Result<bool, Esc> {
    let r = if let (true, Some((lo, hi))) = (args.is_empty(), int_range(c, recv.v(c))) {
        // Integer ranges: no #each dispatch, no Ruby block frames; the data read from its slot at each call
        let mut i = lo;
        c.park(1, |c, q| {
            let mut r = Ok(NIL);
            while i <= hi { q.set(0, Value::fix(i)); if let Err(e) = f(c, crate::args::Args::of_slots(ds, q.slots(1)), Blk::NONE, blk) { r = Err(e); break; } i += 1; }
            Ok(r)
        })?
    } else {
        let b = Block::cfunc_for(c, f, ds.get(), blk);
        let kw = kw_arg(c, args).is_some();
        funcall_kw(c, recv.v(c), s::each, args, &b, kw)
    };
    match r {
        Ok(_) => Ok(false),
        Err(e) => {
            if c.esc == EscKind::Throw && c.esc_tag_v == ds.get() { c.esc = EscKind::None; return Ok(true); }
            Err(e)
        }
    }
}
/// run_each's data Array: `fresh` new Arrays, then `rest` (each Array is in it before the next allocation).
fn data_new(c: &mut Ctx, fresh: usize, rest: &[Value]) -> Value {
    let mut v = vec![NIL; fresh];
    v.extend_from_slice(rest);
    c.park_low(1, |c, p| {
        p.set(0, c.ary_from_vec(v));
        for i in 0..fresh { let a = c.ary_new(); c.ary_mut(p.get(0))[i] = a; }
        p.get(0)
    })
}
/// First and last element of an Integer Range whose #each is Range's own.
fn int_range(c: &Ctx, recv: Value) -> Option<(i64, i64)> {
    if !is_range(recv) || obj_klass(recv) != c.vm().c_range.get() || range_each_redefined(c) { return None; }
    match c.range(recv) {
        (b, e, x) if b.is_fixnum() && e.is_fixnum() => Some((b.as_fix(), if x { e.as_fix() - 1 } else { e.as_fix() })),
        _ => None,
    }
}
fn range_each_redefined(c: &Ctx) -> bool {
    !matches!(c.method_entry(c.vm().c_range.get(), s::each), Some(me) if std::ptr::eq(me, c.vm().ids.r_each.get()))
}
/// rb_iter_break for a run_each whose data Array ends in a live flag (`run_each_stop`); a kept block
/// called after the method returned gets CRuby's LocalJumpError instead of a throw nobody catches.
fn enum_stop(c: &mut Ctx, data: Value) -> RV {
    if c.ary_get(data, c.ary_len(data) - 1) != TRUE { return Err(crate::rt::raise_local_jump(c, "unexpected break", "break", NIL)); }
    c.esc = EscKind::Throw; c.esc_tag_v = data; c.esc_val = NIL; Err(Esc)
}
/// run_each for a block that may `enum_stop`: the data gets the live flag for the call's duration.
fn run_each_stop(c: &mut Ctx, recv: impl Rooted, f: CBlockFn, ds: &Slot, blk: Blk) -> Result<bool, Esc> {
    c.ary_push(ds.get(), TRUE);
    let r = run_each(c, recv, f, ds, &[], blk);
    let n = c.ary_len(ds.get()) - 1;
    c.ary_mut(ds.get())[n] = FALSE;
    r
}

/// rb_check_block_call reaches #each through a respond_to_missing? / method_missing too; called without a block here, so nothing is collected.
#[cold] #[inline(never)]
fn take_items_missing(c: &mut Ctx, obj: Value) -> Result<Option<Value>, Esc> {
    if crate::string::check_funcall_args(c, obj, s::each, &[])?.is_none() { return Ok(None); }
    Ok(Some(c.ary_new()))
}
/// Array#zip's take_items for a non-Array: the first n values of obj.each (packed); None if no #each.
pub fn take_items(c: &mut Ctx, obj: Value, n: usize) -> Result<Option<Value>, Esc> {
    crate::args::rooted(c, obj, |c, obj| {
        if !crate::rt::check_respond(c, obj.get(), s::each)? { return take_items_missing(c, obj.get()); }
        if n == 0 { return Ok(Some(c.ary_new())); }
        let d = data_new(c, 1, &[Value::fix(n as i64)]);
        crate::args::rooted(c, d, |c, ds| {
            run_each_stop(c, obj, |c, ba, _, _| with_dv(c, ba, |c, d, v| {
                let out = c.ary_get(d.get(), 0);
                c.ary_push(out, v.get());
                if c.ary_len(out) as i64 >= c.ary_get(d.get(), 1).as_fix() { return enum_stop(c, d.get()); }
                Ok(NIL)
            }), ds, Blk::NONE)?;
            Ok(Some(c.ary_get(ds.get(), 0)))
        })
    })
}

// CRuby owns these on Enumerable; a plain Array / Hash (its #each the builtin) is read directly
use crate::builtins::{array_methods as am, hash_methods as hm};
#[inline(always)]
fn ary_direct(c: &Ctx, s: Value) -> bool { is_array(s) && !am::ary_each_redef(c, s) }
#[inline(always)]
fn hash_direct(c: &Ctx, s: Value) -> bool { is_hash(s) && !each_overridden(c, s, hm::h_each) }

fn no_blk(c: &mut Ctx, slf: Value, mid: &str, a: &[Value]) -> RV {
    crate::builtins::enumerator::enum_for_sized(c, slf, crate::symbol::intern(mid.as_bytes()), a)
}
/// `f` with a fresh data Array (`fresh` new Arrays, then `rest`) in a slot.
fn with_data<R>(c: &mut Ctx, fresh: usize, rest: &[Value], f: impl FnOnce(&mut Ctx, &Slot) -> Result<R, Esc>) -> Result<R, Esc> {
    let d = data_new(c, fresh, rest);
    crate::args::rooted(c, d, f)
}
/// `f` with `d` (a value just made) in a slot.
fn with_slot<R>(c: &mut Ctx, d: Value, f: impl FnOnce(&mut Ctx, &Slot) -> Result<R, Esc>) -> Result<R, Esc> { crate::args::rooted(c, d, f) }

/// Enumerable#map on a Range of fixnums whose #each is the builtin, yielding through `y` (inline_iter.rs);
/// None: another receiver.
#[inline(always)]
pub fn en_map_range_loop(c: &mut Ctx, slf: Value, st: &crate::slots::Slot, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> Option<RV> {
    let (lo, hi) = int_range(c, slf)?;
    // the result in the caller's slot `st` (the block may collect)
    let out = c.ary_new();
    st.set(out);
    let mut i = lo;
    while i <= hi { match y(c, &[Value::fix(i)]) { Ok(r) => c.ary_push(st.get(), r), Err(e) => return Some(Err(e)) } i += 1; }
    Some(Ok(st.get()))
}
#[inline(never)]
fn en_map_gen(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk) -> RV {
    if blk.is_null() { return no_blk(c, slf.v(c), "map", a); }
    let mut bl = BlockLoop::new(c, blk, 1);
    let r = c.park(1, |c, p| Ok(en_map_range_loop(c, slf.v(c), p.slot(0), &mut |c, a| bl.step(c, a))))?;
    if let Some(r) = r { return r; }
    let d = c.ary_new();
    with_slot(c, d, |c, ds| { run_each(c, slf, map_blk, ds, &[], blk)?; Ok(ds.get()) })
}
/// Enumerable#map's #each block; Proc#arity of it is the outer block's (rb_lambda_call).
pub fn map_blk(c: &mut Ctx, a: crate::args::Args, _: Blk, o: Blk) -> RV {
    let r = a.with_vals(c, |c, _d, args| yield_block(c, o, args))?;
    c.ary_push(a.recv_slot().get(), r);
    Ok(NIL)
}
#[inline(never)]
fn en_flat_map_gen(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk) -> RV {
    if blk.is_null() { return no_blk(c, slf.v(c), "flat_map", a); }
    let d = c.ary_new();
    with_slot(c, d, |c, ds| {
        run_each(c, slf, |c, ba, _, o| ba.with_vals(c, |c, out, args| c.park(2, |c, q| {
            q.set(0, out);
            q.set(1, yield_block(c, o, args)?);
            match check_array(c, q.get(1))? { Some(ra) => c.ary_concat(q.get(0), ra), None => c.ary_push(q.get(0), q.get(1)) }
            Ok(NIL)
        })), ds, &[], blk)?;
        Ok(ds.get())
    })
}
#[inline(never)]
fn en_filter_map_gen(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk) -> RV {
    if blk.is_null() { return no_blk(c, slf.v(c), "filter_map", a); }
    let d = c.ary_new();
    with_slot(c, d, |c, ds| {
        run_each(c, slf, |c, ba, _, o| ba.with_vals(c, |c, d, args| with_slot(c, d, |c, d| { let r = yield_block(c, o, args)?; if r.truthy() { c.ary_push(d.get(), r); } Ok(NIL) })), ds, &[], blk)?;
        Ok(ds.get())
    })
}
fn select_impl(c: &mut Ctx, slf: impl Rooted, blk: Blk, want: bool) -> RV {
    with_data(c, 1, &[Value::bool(want)], |c, ds| {
        run_each(c, slf, |c, ba, _, o| { let n = ba.len(); with_dv(c, ba, |c, d, v| {
            if enum_yield(c, o, n, v.get())?.truthy() == c.ary_get(d.get(), 1).truthy() { c.ary_push(c.ary_get(d.get(), 0), v.get()); }
            Ok(NIL)
        }) }, ds, &[], blk)?;
        Ok(c.ary_get(ds.get(), 0))
    })
}
cfa!(en_select, |c, a, blk| {
    if blk.is_null() { return no_blk(c, a.recv().v(c), "select", &a.vals(c)); }
    select_impl(c, a.recv(), blk, true)
});
cfa!(en_reject, |c, a, blk| {
    if blk.is_null() { return no_blk(c, a.recv().v(c), "reject", &a.vals(c)); }
    select_impl(c, a.recv(), blk, false)
});
#[inline(never)]
fn en_to_a_gen(c: &mut Ctx, slf: impl Rooted, a: &[Value]) -> RV {
    if a.is_empty() { if let Some(r) = crate::builtins::enumerator::arith_to_a_direct(c, slf.v(c)) { return r; } }
    collect(c, slf, a)
}
#[inline(never)]
fn en_each_with_index_gen(c: &mut Ctx, slf: impl Rooted, a: &[Value], blk: Blk) -> RV {
    if blk.is_null() { return no_blk(c, slf.v(c), "each_with_index", a); }
    // an Integer Range: the counter is a Rust local (the Array of run_each cost a write barrier and a call per element)
    if a.is_empty() {
        if let Some((lo, hi)) = int_range(c, slf.v(c)) {
            let mut bl = BlockLoop::new(c, blk, 2);
            let mut i = lo;
            while i <= hi { bl.step(c, &[Value::fix(i), Value::fix(i - lo)])?; i += 1; }
            return Ok(slf.v(c));
        }
    }
    let d = c.ary_new_from(&[Value::fix(0)]);
    with_slot(c, d, |c, ds| run_each(c, slf, |c, ba, _, o| ba.with_vals(c, |c, d, args| {
        let i = c.ary_get(d, 0);
        c.ary_mut(d)[0] = Value::fix(i.as_fix() + 1);
        let v = pack(c, args);
        yield_block(c, o, &[v, i])
    }), ds, a, blk))?;
    Ok(slf.v(c))
}
cfa!(en_each_with_object, |c, a, blk| {
    if blk.is_null() { return no_blk(c, a.recv().v(c), "each_with_object", &a.vals(c)); }
    // Array / Fixnum Range / Hash with the builtin #each: a native loop stepping a BlockLoop with [elem, memo]
    if ary_direct(c, a.recv().v(c)) {
        let mut bl = BlockLoop::new(c, blk, 2);
        let mut i = 0;
        while let Some(&x) = c.ary(a.recv().v(c)).get(i) { bl.step(c, &[x, a.arg(0).v(c)])?; i += 1; }
        return Ok(a.arg(0).v(c));
    }
    if let Some((lo, hi)) = int_range(c, a.recv().v(c)) {
        let mut bl = BlockLoop::new(c, blk, 2);
        let mut i = lo;
        while i <= hi { bl.step(c, &[Value::fix(i), a.arg(0).v(c)])?; i += 1; }
        return Ok(a.arg(0).v(c));
    }
    if hash_direct(c, a.recv().v(c)) {
        let mut bl = BlockLoop::new(c, blk, 2);
        hm::each_entry(c, a.recv(), |c, k, v| { let p = c.ary_new_from(&[k.get(), v.get()]); bl.step(c, &[p, a.arg(0).v(c)])?; Ok(true) })?;
        return Ok(a.arg(0).v(c));
    }
    run_each(c, a.recv(), |c, ba, _, o| with_dv(c, ba, |c, m, v| yield_block(c, o, &[v.get(), m.get()])), a.slots().first().unwrap(), &[], blk)?;
    Ok(a.arg(0).v(c))
});
#[inline(never)]
fn en_include_gen(c: &mut Ctx, slf: impl Rooted, x: Value) -> RV {
    let d = c.ary_new_from(&[x]);
    let hit = with_slot(c, d, |c, ds| run_each_stop(c, slf, |c, ba, _, _o| with_dv(c, ba, |c, d, v| {
        if crate::builtins::array_methods::rb_eq(c, v.get(), c.ary_get(d.get(), 0))? { return enum_stop(c, d.get()); }
        Ok(NIL)
    }), ds, Blk::NONE))?;
    Ok(Value::bool(hit))
}
#[cold]
#[inline(never)]
fn find_multi(c: &mut Ctx, ba: crate::args::Args, o: Blk) -> RV {
    let n = ba.len();
    with_dv(c, ba, |c, d, v| {
        if enum_yield_n(c, o, n, v.get())?.truthy() { c.ary_mut(d.get())[0] = v.get(); return enum_stop(c, d.get()); }
        Ok(NIL)
    })
}
cfa!(en_find, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if blk.is_null() { return crate::builtins::enumerator::enum_for(c, a.recv().v(c), crate::symbol::intern(b"find"), &a.vals(c), NIL); }
    if let Some(r) = crate::builtins::hash_methods::find_lambda(c, a.recv().v(c), &a.vals(c), blk) { return r; }
    let d = c.ary_new_from(&[NIL]);
    let found = with_slot(c, d, |c, ds| {
        let hit = run_each_stop(c, a.recv(), |c, ba, _, o| {
            if ba.len() == 1 { return with_dv(c, ba, |c, d, v| { if yield1(c, o, v.get())?.truthy() { c.ary_mut(d.get())[0] = v.get(); return enum_stop(c, d.get()); } Ok(NIL) }); }
            find_multi(c, ba, o)
        }, ds, blk)?;
        Ok(if hit { Some(c.ary_get(ds.get(), 0)) } else { None })
    })?;
    if let Some(v) = found { return Ok(v); }
    match a.get(0) { Some(ifnone) if ifnone.v(c) != NIL => funcall(c, ifnone.v(c), s::call, &[], std::ptr::null()), _ => Ok(NIL) }
});
cfa!(en_count, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if !a.is_empty() && !blk.is_null() { crate::builtins::kernel::gvar_warn(c, "given block not used", false)?; }
    let mode = if !a.is_empty() { 1 } else if !blk.is_null() { 2 } else { 0 };
    let d = c.ary_new_from(&[Value::fix(0), Value::fix(mode), a.get(0).map_or(NIL, |x| x.v(c))]);
    with_slot(c, d, |c, ds| {
        run_each(c, a.recv(), |c, ba, _, o| ba.with_vals(c, |c, d, args| with_slot(c, d, |c, d| {
            let hit = match c.ary_get(d.get(), 1).as_fix() {
                0 => true,
                1 => { let v = pack(c, args); crate::builtins::array_methods::rb_eq(c, v, c.ary_get(d.get(), 2))? }
                _ => yield_block(c, o, args)?.truthy(),
            };
            if hit { let n = c.ary_get(d.get(), 0).as_fix() + 1; c.ary_mut(d.get())[0] = Value::fix(n); }
            Ok(NIL)
        })), ds, &[], blk)?;
        Ok(c.ary_get(ds.get(), 0))
    })
});
// enum.c minmax_by: elements taken in pairs, the smaller key against the minimum, the larger against the maximum.
// d: [unused, min, max, min_key, max_key, last, last_key, state (bit 0: min/max set, bit 1: last set)]
// q: [v1, v2, i1, i2] (keys, elements) in slots: <=> collects
fn minmax_by_update(c: &mut Ctx, d: &Slot, q: &[Slot]) -> Result<(), Esc> {
    use crate::builtins::array_methods::rb_cmp;
    let st = c.ary_get(d.get(), 7).as_fix();
    if st & 1 == 0 {
        for (k, j) in [(1, 2), (2, 3), (3, 0), (4, 1)] { let v = q[j].get(); c.ary_mut(d.get())[k] = v; }
        c.ary_mut(d.get())[7] = Value::fix(st | 1);
        return Ok(());
    }
    if rb_cmp(c, q[0].get(), c.ary_get(d.get(), 3))?.is_lt() { let (v1, i1) = (q[0].get(), q[2].get()); let a = c.ary_mut(d.get()); a[3] = v1; a[1] = i1; }
    if rb_cmp(c, q[1].get(), c.ary_get(d.get(), 4))?.is_gt() { let (v2, i2) = (q[1].get(), q[3].get()); let a = c.ary_mut(d.get()); a[4] = v2; a[2] = i2; }
    Ok(())
}
cfa!(en_minmax_by, |c, a, blk| {
    if blk.is_null() { return no_blk(c, a.recv().v(c), "minmax_by", &a.vals(c)); }
    let d = c.ary_new_from(&[NIL, NIL, NIL, NIL, NIL, NIL, NIL, Value::fix(0)]);
    with_slot(c, d, |c, ds| {
        run_each(c, a.recv(), |c, ba, _, o| ba.with_vals(c, |c, d, args| c.park(5, |c, q| {
            // q0 d, q1 vi, q2 vj, q3 i, q4 j
            q.set(0, d);
            q.set(3, pack(c, args));
            q.set(1, enum_yield(c, o, args.len(), q.get(3))?);
            let d = q.get(0);
            let st = c.ary_get(d, 7).as_fix();
            if st & 2 == 0 { let (i, vi) = (q.get(3), q.get(1)); let a = c.ary_mut(d); a[5] = i; a[6] = vi; a[7] = Value::fix(st | 2); return Ok(NIL); }
            q.set(4, c.ary_get(d, 5)); q.set(2, c.ary_get(d, 6));
            c.ary_mut(d)[7] = Value::fix(st & !2);
            let n = crate::builtins::array_methods::rb_cmp(c, q.get(2), q.get(1))?;
            if n.is_eq() { q.set(3, q.get(4)); q.set(1, q.get(2)); }
            else if n.is_lt() { let (i, j, vi, vj) = (q.get(3), q.get(4), q.get(1), q.get(2)); q.set(3, j); q.set(4, i); q.set(1, vj); q.set(2, vi); }
            // [v1, v2, i1, i2] = [vi, vj, i, j]
            let s = q.slots(5);
            minmax_by_pair(c, &s[0], &s[1], &s[2], &s[3], &s[4])?;
            Ok(NIL)
        })), ds, &[], blk)?;
        if c.ary_get(ds.get(), 7).as_fix() & 2 != 0 {
            let (l, lv) = (c.ary_get(ds.get(), 5), c.ary_get(ds.get(), 6));
            c.park(4, |c, q| { q.set(0, lv); q.set(1, lv); q.set(2, l); q.set(3, l); minmax_by_update(c, ds, q.slots(4)) })?;
        }
        Ok(c.ary_new_from(&[c.ary_get(ds.get(), 1), c.ary_get(ds.get(), 2)]))
    })
});
/// minmax_by_update with the closure's slots (d, vi, vj, i, j).
fn minmax_by_pair(c: &mut Ctx, d: &Slot, vi: &Slot, vj: &Slot, i: &Slot, j: &Slot) -> Result<(), Esc> {
    c.park(4, |c, q| { q.set(0, vi.get()); q.set(1, vj.get()); q.set(2, i.get()); q.set(3, j.get()); minmax_by_update(c, d, q.slots(4)) })
}
// enum.c min_by / max_by: OPTIMIZED_CMP(key, best key); with n, rb_nmin_run over (key, value) pairs
fn minmax_by_one(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk, mx: bool) -> RV {
    use crate::builtins::array_methods::Nmin;
    a.check_argc(c, 0, 1)?;
    let name = if mx { "max_by" } else { "min_by" };
    if blk.is_null() { return no_blk(c, a.recv().v(c), name, &a.vals(c)); }
    if let Some(n) = a.get(0).filter(|n| n.v(c) != NIL) {
        let n = Nmin::size(c, n.v(c), true)?;
        if n == 0 { return Ok(c.ary_new()); }
        let d = Nmin::state(c, n, true, mx);
        // the state and each value parked across the calls (docs/gc_moving.md 2.2)
        return c.park(1, |c, q| {
            q.set(0, d);
            run_each(c, a.recv(), |c, ba, _, o| ba.with_vals(c, |c, d, args| c.park(2, |c, r| {
                r.set(0, d);
                let v = pack(c, args);
                r.set(1, v);
                let k = enum_yield(c, o, args.len(), v)?;
                Nmin::on(c, r.slot(0), o).add(c, r.get(1), k)?;
                Ok(NIL)
            })), q.slot(0), &[], blk)?;
            Nmin::on(c, q.slot(0), blk).finish(c)
        });
    }
    // d: [unused, best, best key, set?, max?]
    let d = c.ary_new_from(&[NIL, NIL, NIL, FALSE, Value::bool(mx)]);
    with_slot(c, d, |c, ds| {
        run_each(c, a.recv(), |c, ba, _, o| { let n = ba.len(); with_dv(c, ba, |c, d, v| {
            let k = enum_yield(c, o, n, v.get())?;
            with_slot(c, k, |c, k| {
                let take = if c.ary_get(d.get(), 3) == FALSE { true } else {
                    let o = crate::builtins::array_methods::rb_cmp(c, k.get(), c.ary_get(d.get(), 2))?;
                    if c.ary_get(d.get(), 4) == TRUE { o.is_gt() } else { o.is_lt() }
                };
                if take { let (v, k) = (v.get(), k.get()); let a = c.ary_mut(d.get()); a[1] = v; a[2] = k; a[3] = TRUE; }
                Ok(NIL)
            })
        }) }, ds, &[], blk)?;
        Ok(c.ary_get(ds.get(), 1))
    })
}
// Enumerable#min / #max: min_i (OPTIMIZED_CMP(element, best)) / min_ii; with n, rb_nmin_run
fn en_min_max(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk, mx: bool) -> RV {
    use crate::builtins::array_methods::{cmp_result, minmax_impl, rb_cmp};
    a.check_argc(c, 0, 1)?;
    let all = collect(c, a.recv(), &[])?;
    if a.get(0).is_some_and(|n| n.v(c) != NIL) { return minmax_impl(c, all, &a.vals(c), blk, mx); }
    // q0 all, q1 best, q2 the element
    c.park(3, |c, q| {
        q.set(0, all);
        match c.ary(all).first() { Some(&v) => q.set(1, v), None => return Ok(NIL) }
        let mut i = 1;
        while let Some(&x) = c.ary(q.get(0)).get(i) {
            q.set(2, x);
            let k = if blk.is_null() { rb_cmp(c, x, q.get(1))? as i64 } else { let r = yield_block(c, blk, &[x, q.get(1)])?; cmp_result(c, r, q.get(2), q.get(1))? };
            if (mx && k > 0) || (!mx && k < 0) { q.set(1, q.get(2)); }
            i += 1;
        }
        Ok(q.get(1))
    })
}
cfa!(en_min, |c, a, blk| en_min_max(c, a, blk, false));
cfa!(en_max, |c, a, blk| en_min_max(c, a, blk, true));
cfa!(en_minmax, |c, a, blk| {
    let all = collect(c, a.recv(), &[])?;
    crate::builtins::array_methods::minmax_pairs(c, all, blk)
});
cfa!(en_min_by, |c, a, blk| minmax_by_one(c, a, blk, false));
cfa!(en_max_by, |c, a, blk| minmax_by_one(c, a, blk, true));
cfa!(en_group_by, |c, a, blk| {
    if blk.is_null() { return no_blk(c, a.recv().v(c), "group_by", &a.vals(c)); }
    let acc0 = c.hash_new();
    with_slot(c, acc0, |c, hs| {
        run_each(c, a.recv(), |c, ba, _, o| { let n = ba.len(); with_dv(c, ba, |c, h, v| {
            let k = enum_yield(c, o, n, v.get())?;
            // the key in a slot while the group is looked up and made
            with_slot(c, k, |c, ks| {
                // group_by_i: rb_hash_aref (a redefined Hash#default answers a miss)
                let got = match crate::hash::hash_get_opt(c, h.get(), ks.get())? { Some(x) => x, None => crate::hash::hash_default_value(c, h.get(), ks.get())? };
                if is_array(got) { c.ary_push(got, v.get()); } else { let arr = c.ary_new_from(&[v.get()]); crate::hash::hash_aset(c, h.get(), ks.get(), arr)?; }
                Ok(NIL)
            })
        }) }, hs, &[], blk)?;
        Ok(hs.get())
    })
});
#[inline(never)]
fn en_inject_gen(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk) -> RV {
    if blk.is_null() { a.check_argc(c, 1, 2)?; } else { a.check_argc(c, 0, 2)?; if a.len() == 2 && c.vm().verbose.get() == TRUE { crate::builtins::kernel::gvar_warn(c, "given block not used", false)?; } }
    // d = [acc (UNDEF = first element pending), op (nil = block)]
    let (acc, op) = match (a.len(), blk.is_null()) {
        (2, _) => (a.arg(0).v(c), a.arg(1).v(c)),
        (1, true) => (UNDEF, a.arg(0).v(c)),
        (1, false) => (a.arg(0).v(c), NIL),
        _ => (UNDEF, NIL),
    };
    let op = if op == NIL || op.is_sym() { op } else { Value::sym(crate::builtins::object::to_sym_arg(c, op)?) };
    // acc read again: to_sym_arg may have run #to_str
    let acc = match (a.len(), blk.is_null()) { (2, _) | (1, false) => a.arg(0).v(c), _ => acc };
    let d = c.ary_new_from(&[acc, op]);
    with_slot(c, d, |c, ds| {
        run_each(c, a.recv(), |c, ba, _, o| with_dv(c, ba, |c, d, v| {
            let acc = c.ary_get(d.get(), 0);
            if acc == UNDEF { c.ary_mut(d.get())[0] = v.get(); return Ok(NIL); }
            let op = c.ary_get(d.get(), 1);
            let r = if op == NIL { yield_block(c, o, &[acc, v.get()])? } else {
                let m = op.as_sym();
                if m == s::plus && acc.is_fixnum() && v.get().is_fixnum() && !crate::rt::redef(crate::rt::R_INT_PLUS) {
                    match acc.as_fix().checked_add(v.get().as_fix()) { Some(x) if Value::fixable(x) => Value::fix(x), _ => funcall_public(c, acc, m, &[v.get()], std::ptr::null())? }
                } else { funcall_public(c, acc, m, &[v.get()], std::ptr::null())? }
            };
            c.ary_mut(d.get())[0] = r;
            Ok(NIL)
        }), ds, &[], blk)?;
        let r = c.ary_get(ds.get(), 0);
        Ok(if r == UNDEF { NIL } else { r })
    })
}

fn slice_cons(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk, cons: bool) -> RV {
    let slf = a.recv();
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n <= 0 { return arg_err(c, if cons { "invalid size" } else { "invalid slice size" }); }
    let mid = if cons { "each_cons" } else { "each_slice" };
    // the size is asked for when wanted (enum_each_slice_size), not now
    if blk.is_null() { let nv = c.int_from_i64(n); return crate::builtins::enumerator::enum_for(c, slf.v(c), crate::symbol::intern(mid.as_bytes()), &[nv], NIL); }
    // limit_by_enum_size / enum_size_over_p: rb_check_funcall(obj, :size); each_cons stops on a short one
    let sz = if respond_to(c, slf.v(c), s::size, true) { funcall(c, slf.v(c), s::size, &[], std::ptr::null())? } else { NIL };
    if cons && sz.is_fixnum() && (n as u64) > sz.as_fix() as u64 { return Ok(slf.v(c)); }
    with_data(c, 1, &[Value::fix(n.min(1 << 60)), Value::bool(cons)], |c, ds| {
        run_each(c, slf, |c, ba, _, o| with_dv(c, ba, |c, d, v| {
            let buf = c.ary_get(d.get(), 0);
            let n = c.ary_get(d.get(), 1).as_fix() as usize;
            c.ary_push(buf, v.get());
            if c.ary_get(d.get(), 2).truthy() {
                if c.ary_len(buf) > n { c.ary_mut(buf).remove(0); }
                if c.ary_len(buf) == n { let cp = c.ary_from_vec(c.ary(buf).to_vec()); return yield1(c, o, cp); }
            } else if c.ary_len(buf) == n {
                let fresh = c.ary_new();
                let buf = c.ary_get(d.get(), 0);
                c.ary_mut(d.get())[0] = fresh;
                return yield1(c, o, buf);
            }
            Ok(NIL)
        }), ds, &[], blk)?;
        let buf = c.ary_get(ds.get(), 0);
        if !cons && c.ary_len(buf) > 0 { yield1(c, blk, buf)?; }
        Ok(slf.v(c))
    })
}
#[inline(never)]
fn en_each_slice_gen(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk) -> RV { slice_cons(c, a, blk, false) }
#[inline(never)]
fn en_each_cons_gen(c: &mut Ctx, a: crate::args::Args<'_>, blk: Blk) -> RV { slice_cons(c, a, blk, true) }

// Enumerable's own entries of the methods Array / Hash answer natively: a thin test, then a tail call
// to the Array / Hash body or the generic one (the direct bodies get the values: they stage their own)
cfa!(en_map, |c, a, blk| {
    if hash_direct(c, a.recv().v(c)) { hm::h_map::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_map_gen(c, a.recv(), &a.vals(c), blk) }
});
cfa!(en_flat_map, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_flat_map::call(c, a.recv().v(c), &a.vals(c), blk) } else if hash_direct(c, a.recv().v(c)) { hm::h_flat_map::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_flat_map_gen(c, a.recv(), &a.vals(c), blk) }
});
cfa!(en_filter_map, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_filter_map::call(c, a.recv().v(c), &a.vals(c), blk) } else if hash_direct(c, a.recv().v(c)) { hm::h_filter_map::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_filter_map_gen(c, a.recv(), &a.vals(c), blk) }
});
cfa!(en_to_a, |c, a, blk| {
    if a.is_empty() && ary_direct(c, a.recv().v(c)) { am::a_entries::call(c, a.recv().v(c), &[], blk) } else { en_to_a_gen(c, a.recv(), &a.vals(c)) }
});
cfa!(en_each_with_index, |c, a, blk| {
    if a.is_empty() && ary_direct(c, a.recv().v(c)) { am::a_each_with_index::call(c, a.recv().v(c), &[], blk) }
    else if a.is_empty() && hash_direct(c, a.recv().v(c)) { hm::h_each_with_index::call(c, a.recv().v(c), &[], blk) } else { en_each_with_index_gen(c, a.recv(), &a.vals(c), blk) }
});
cfa!(en_include, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_include::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_include_gen(c, a.recv(), a.arg(0).v(c)) }
});
cfa!(en_inject, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_inject::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_inject_gen(c, a, blk) }
});
cfa!(en_sort_by, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_sort_by::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_sort_by_gen(c, a.recv(), &a.vals(c), blk) }
});
cfa!(en_each_slice, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_each_slice::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_each_slice_gen(c, a, blk) }
});
cfa!(en_each_cons, |c, a, blk| {
    if ary_direct(c, a.recv().v(c)) { am::a_each_cons::call(c, a.recv().v(c), &a.vals(c), blk) } else { en_each_cons_gen(c, a, blk) }
});

/// (Enumerable's entry, of Hash?, the body, its arity): what fill_cc caches for an Array / Hash site (direct_body)
static DIRECT: std::sync::OnceLock<Vec<(usize, bool, CFunc, i32)>> = std::sync::OnceLock::new();
fn init_direct(c: &Ctx, m: Value) {
    let ary: [(&str, CFunc, i32); 11] = [("each_slice", am::a_each_slice, 1), ("each_cons", am::a_each_cons, 1), ("inject", am::a_inject, -1),
        ("reduce", am::a_inject, -1), ("each_with_index", am::a_each_with_index, 0), ("sort_by", am::a_sort_by, 0), ("flat_map", am::a_flat_map, 0),
        ("collect_concat", am::a_flat_map, 0), ("filter_map", am::a_filter_map, 0), ("member?", am::a_include, 1), ("entries", am::a_entries, 0)];
    let hash: [(&str, CFunc, i32); 6] = [("map", hm::h_map, 0), ("collect", hm::h_map, 0), ("flat_map", hm::h_flat_map, 0),
        ("collect_concat", hm::h_flat_map, 0), ("filter_map", hm::h_filter_map, 0), ("each_with_index", hm::h_each_with_index, 0)];
    let me = |n: &str| c.method_entry(m, crate::symbol::intern(n.as_bytes())).map_or(0, |e| e as *const MethodEntry as usize);
    let t = ary.iter().map(|&(n, f, a)| (me(n), false, f, a)).chain(hash.iter().map(|&(n, f, a)| (me(n), true, f, a))).collect();
    let _ = DIRECT.set(t);
}
/// fill_cc of a site whose cache gets Enumerable's entry `me` for an Array / Hash receiver (klass exactly the class,
/// its #each the builtin; a redefinition refills every cache): the body that entry's cfunc would call, with the
/// arity it takes (a site passing other arguments calls the entry).
pub fn direct_body(c: &Ctx, me: *const MethodEntry, klass: Value) -> Option<(CFunc, i32)> {
    let v = c.vm();
    let hash = if klass == v.c_array.get() { if crate::rt::redef(crate::rt::R_ARY_EACH) { return None; } false }
        else if klass == v.c_hash.get() { if !matches!(c.method_entry(klass, s::each), Some(e) if matches!(e.kind, MKind::Cfunc(f, _) if f as *const () as usize == hm::h_each as *const () as usize)) { return None; } true }
        else { return None };
    DIRECT.get()?.iter().find(|&&(m, h, _, _)| m == me as usize && h == hash).map(|&(_, _, f, a)| (f, a))
}


// enum.c partition_i / tally_i (no Ruby-level packing: ENUM_WANT_SVALUE is `pack`)
cfa!(en_partition, |c, a, blk| {
    if blk.is_null() { return no_blk(c, a.recv().v(c), "partition", &a.vals(c)); }
    with_data(c, 2, &[], |c, ds| {
        run_each(c, a.recv(), |c, ba, _, o| { let n = ba.len(); with_dv(c, ba, |c, d, v| {
            let i = if enum_yield(c, o, n, v.get())?.truthy() { 0 } else { 1 };
            c.ary_push(c.ary_get(d.get(), i), v.get());
            Ok(NIL)
        }) }, ds, &[], blk)?;
        Ok(ds.get())
    })
});
cfa!(en_tally, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    let h = if a.is_empty() { c.hash_new() } else {
        let h = e_hash::call(c, NIL, &a.vals(c), Blk::NONE)?;
        if is_frozen(h) { return Err(raise_frozen(c, h)); }
        h
    };
    with_slot(c, h, |c, hs| {
        run_each(c, a.recv(), |c, ba, _, _o| with_dv(c, ba, |c, h, v| { crate::hash::hash_tally_up(c, h.get(), v.get())?; Ok(NIL) }), hs, &[], Blk::NONE)?;
        Ok(hs.get())
    })
});

// enum.c first_i / take_i: the value kept, then rb_iter_break; from another thread / fiber the break is a
// LocalJumpError there, and a kept block called after #first returned is "unexpected break"
cfa!(en_take, |c, a, blk| {
    let n = num_to_long(c, a.arg(0).v(c))?;
    if n < 0 { return arg_err(c, "attempt to take negative size"); }
    if n >= 1 << 60 { return arg_err(c, "array size too big"); }
    if n == 0 { return Ok(c.ary_new()); }
    let fib = crate::fiber::current(c);
    with_data(c, 1, &[Value::fix(n), fib], |c, ds| {
        run_each(c, a.recv(), |c, ba, _, _o| with_dv(c, ba, |c, d, v| {
            let d = d.get();
            let out = c.ary_get(d, 0);
            c.ary_push(out, v.get());
            let left = c.ary_get(d, 1).as_fix() - 1;
            c.ary_mut(d)[1] = Value::fix(left);
            if left == 0 {
                let f = c.ary_get(d, 2);
                if f == NIL { return Err(crate::rt::raise_local_jump(c, "unexpected break", "break", NIL)); }
                if crate::fiber::current(c) != f { return Err(crate::rt::raise_local_jump(c, "break from proc-closure", "break", NIL)); }
                c.esc = EscKind::Throw; c.esc_tag_v = d; c.esc_val = NIL; return Err(Esc);
            }
            Ok(NIL)
        }), ds, &[], Blk::NONE)?;
        c.ary_mut(ds.get())[2] = NIL;
        Ok(c.ary_get(ds.get(), 0))
    })
});
cfa!(en_first, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if !a.is_empty() { return en_take::call(c, a.recv().v(c), &a.vals(c), blk); }
    let fib = crate::fiber::current(c);
    let d = c.ary_new_from(&[NIL, fib]);
    with_slot(c, d, |c, ds| {
        let r = run_each(c, a.recv(), |c, ba, _, _o| with_dv(c, ba, |c, d, v| {
            let d = d.get();
            c.ary_mut(d)[0] = v.get();
            let f = c.ary_get(d, 1);
            if f == NIL { return Err(crate::rt::raise_local_jump(c, "unexpected break", "break", NIL)); }
            if crate::fiber::current(c) != f { return Err(crate::rt::raise_local_jump(c, "break from proc-closure", "break", NIL)); }
            c.esc = EscKind::Throw; c.esc_tag_v = d; c.esc_val = NIL; Err(Esc)
        }), ds, &[], Blk::NONE);
        c.ary_mut(ds.get())[1] = NIL;
        r?;
        Ok(c.ary_get(ds.get(), 0))
    })
});

// Enumerable.__each(obj, *args) { |v| }: obj.each(*args) with each yield packed (ENUM_WANT_SVALUE)
cfa!(e_each, |c, a, blk| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    c.park(1, |c, q| {
        run_each(c, a.arg(0), |c, ba, _, o| ba.with_vals(c, |c, _d, args| { let v = pack(c, args); enum_yield(c, o, args.len(), v) }), q.slot(0), &a.from(1).vals(c), blk)?;
        Ok(a.arg(0).v(c))
    })
});
// Enumerable.__set_init(h, enum) { |x| }: set.c set_i_initialize (an Array is read directly, no #each)
cfa!(e_set_init, |c, a, blk| set_merge_one(c, a.arg(0), a.arg(1), blk));
/// set_merge_enum_into (a Set's table or an Array read directly), or set_i_initialize with a block
fn set_merge_one(c: &mut Ctx, h: impl Rooted, e: impl Rooted, blk: Blk) -> RV {
    if blk.is_null() && e.v(c).is_heap() && !is_array(e.v(c)) {
        let src = ivar_get(c, e.v(c), crate::symbol::intern(b"__h"));
        if is_hash(src) {
            return with_slot(c, src, |c, src| {
                let mut slot = 0;
                while let Some((k, _)) = c.hash_entry_at(src.get(), slot) { slot += 1; if k != UNDEF { crate::hash::hash_aset(c, h.v(c), k, TRUE)?; } }
                Ok(NIL)
            });
        }
    }
    if is_array(e.v(c)) {
        let mut i = 0;
        while i < c.ary_len(e.v(c)) {
            let x = c.ary_get(e.v(c), i);
            let k = if blk.is_null() { x } else { yield1(c, blk, x)? };
            crate::hash::hash_aset(c, h.v(c), k, TRUE)?;
            i += 1;
        }
        return Ok(NIL);
    }
    let ee = crate::symbol::intern(b"each_entry");
    let has_ee = respond_to(c, e.v(c), ee, true);
    if !has_ee && !respond_to(c, e.v(c), s::each, true) { return arg_err(c, "value must be enumerable"); }
    let f: CBlockFn = |c, ba, _, o| with_dv(c, ba, |c, h, v| {
        let k = if o.is_null() { v.get() } else { yield1(c, o, v.get())? };
        crate::hash::hash_aset(c, h.get(), k, TRUE)?;
        Ok(NIL)
    });
    // enum_method_id: #each_entry when it responds (Enumerable's own is #each with the same packing)
    if has_ee && !c.me_ref(lookup_method(c, class_of(e.v(c)), ee)).is_some_and(|m| m.owner.get() == c.vm().m_enumerable.get()) {
        let b = Block::cfunc_for(c, f, h.v(c), blk);
        funcall(c, e.v(c), ee, &[], &b)?;
    } else { with_slot(c, h.v(c), |c, hs| run_each(c, e, f, hs, &[], blk))?; }
    Ok(NIL)
}
// Enumerable.__set_merge(h, enums): set_i_merge's loop over its arguments
// Enumerable.__set_like(set): set.class.new, compare_by_identity when set is (4.0.10's &, classify, divide, flatten)
cfa!(e_set_like, |c, a, blk| {
    let k = funcall(c, a.arg(0).v(c), crate::symbol::intern(b"class"), &[], std::ptr::null())?;
    let n = funcall(c, k, crate::symbol::intern(b"new"), &[], std::ptr::null())?;
    with_slot(c, n, |c, n| {
        let h = ivar_get(c, a.arg(0).v(c), crate::symbol::intern(b"__h"));
        if is_hash(h) && c.hash(h).identity { funcall(c, n.get(), crate::symbol::intern(b"compare_by_identity"), &[], std::ptr::null())?; }
        Ok(n.get())
    })
});
cfa!(e_set_merge, |c, a, blk| {
    let mut i = 0;
    while i < c.ary_len(a.arg(1).v(c)) { let e = c.ary_get(a.arg(1).v(c), i); with_slot(c, e, |c, e| set_merge_one(c, a.arg(0), e, Blk::NONE))?; i += 1; }
    Ok(NIL)
});
// Enumerable.__set_eq(h1, h2): set_i_eq after the class test (sizes, identity, then each key looked up)
cfa!(e_set_eq, |c, a, blk| {
    let (h1, h2) = (a.arg(0), a.arg(1));
    if c.hash_len(h1.v(c)) != c.hash_len(h2.v(c)) || c.hash(h1.v(c)).identity != c.hash(h2.v(c)).identity { return Ok(FALSE); }
    // rb_exec_recursive_paired: a pair met again (sets reaching themselves) compares equal
    let tag = crate::symbol::intern(b"__set_eq");
    if !crate::legacy::recursion_enter_paired(h1.v(c), h2.v(c), tag) { return Ok(TRUE); }
    let r: Result<bool, Esc> = (|| {
        let mut slot = 0;
        while let Some((k, _)) = c.hash_entry_at(h1.v(c), slot) {
            slot += 1;
            if k == UNDEF { continue; }
            if crate::hash::hash_lookup(c, h2.v(c), k)?.is_none() { return Ok(false); }
        }
        Ok(true)
    })();
    crate::legacy::recursion_leave_paired(h1.v(c), h2.v(c), tag);
    Ok(Value::bool(r?))
});

fn define_enumerable_natives(c: &mut Ctx, m: Value) {
    define_cfunc(c, m, "partition", en_partition, 0); define_cfunc(c, m, "tally", en_tally, -1);
    define_cfunc(c, m, "each_slice", en_each_slice, 1); define_cfunc(c, m, "each_cons", en_each_cons, 1);
    define_cfunc(c, m, "map", en_map, 0); define_cfunc(c, m, "collect", en_map, 0);
    define_cfunc(c, m, "flat_map", en_flat_map, 0); define_cfunc(c, m, "collect_concat", en_flat_map, 0);
    define_cfunc(c, m, "filter_map", en_filter_map, 0);
    define_cfunc(c, m, "select", en_select, 0); define_cfunc(c, m, "filter", en_select, 0); define_cfunc(c, m, "find_all", en_select, 0);
    define_cfunc(c, m, "reject", en_reject, 0);
    define_cfunc(c, m, "to_a", en_to_a, -1); define_cfunc(c, m, "entries", en_to_a, -1);
    define_cfunc(c, m, "each_with_index", en_each_with_index, -1);
    define_cfunc(c, m, "each_with_object", en_each_with_object, 1);
    define_cfunc(c, m, "include?", en_include, 1); define_cfunc(c, m, "member?", en_include, 1);
    define_cfunc(c, m, "find", en_find, -1); define_cfunc(c, m, "detect", en_find, -1);
    define_cfunc(c, m, "count", en_count, -1);
    define_cfunc(c, m, "group_by", en_group_by, 0);
    define_cfunc(c, m, "minmax_by", en_minmax_by, 0);
    define_cfunc(c, m, "min_by", en_min_by, -1);
    define_cfunc(c, m, "min", en_min, -1); define_cfunc(c, m, "max", en_max, -1); define_cfunc(c, m, "minmax", en_minmax, 0); define_cfunc(c, m, "max_by", en_max_by, -1);
    define_cfunc(c, m, "inject", en_inject, -1); define_cfunc(c, m, "reduce", en_inject, -1);
    define_cfunc(c, m, "sort_by", en_sort_by, 0);
    define_cfunc(c, m, "first", en_first, -1); define_cfunc(c, m, "take", en_take, 1);
    init_direct(c, m);
}

/// Defines the native methods of Enumerable `m`.
pub fn init(c: &mut Ctx, m: Value) {
    define_enumerable_natives(c, m);
    // the prelude's helpers (`__saruby__.__each(..)`): on the internal module, not on Enumerable
    let m = c.vm().m_internal.get();
    define_singleton_cfunc(c, m, "__int", e_int, 1);
    define_singleton_cfunc(c, m, "__hash", e_hash, 1);
    define_singleton_cfunc(c, m, "__argc", e_argc, 3);
    define_singleton_cfunc(c, m, "__kw", e_kw, -1);
    define_singleton_cfunc(c, m, "__to_a", e_to_a, 1);
    define_singleton_cfunc(c, m, "__to_a_n", e_to_a_n, -1);
    define_singleton_cfunc(c, m, "__range_sum", e_range_sum, 2);
    define_singleton_cfunc(c, m, "__ivget", e_ivget, 2);
    define_singleton_cfunc(c, m, "__enum_inited", e_enum_inited, 1);
    define_singleton_cfunc(c, m, "__ivinit", e_ivinit, 3);
    define_singleton_cfunc(c, m, "__set_init", e_set_init, 2);
    define_singleton_cfunc(c, m, "__each", e_each, -1);
    define_singleton_cfunc(c, m, "__set_eq", e_set_eq, 2);
    define_singleton_cfunc(c, m, "__set_merge", e_set_merge, 2);
    define_singleton_cfunc(c, m, "__set_like", e_set_like, 1);
    define_singleton_cfunc(c, m, "__ivset", e_ivset, 3);
}
