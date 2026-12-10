// Hash methods, on the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
// Builtins on the slot ABI (docs/gc_moving_1c_recipe.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::args::{Args, Rooted};
use crate::array::*;
use crate::builtins::kernel::*;
use crate::hash::*;
use crate::slots::Slot;
use crate::symbol::{intern, s};
use crate::value::*;
use crate::vm::*;
use crate::cfa;

fn modify(c: &mut Ctx, h: Value) -> Result<(), Esc> { if obj_flags(h) & FL_FROZEN != 0 { return Err(raise_frozen(c, h)); } Ok(()) }
fn enum_or<F: FnOnce(&mut Ctx) -> RV>(c: &mut Ctx, slf: Value, mid: &str, a: &[Value], blk: Blk, f: F) -> RV {
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, slf, intern(mid.as_bytes()), a); }
    f(c)
}
/// Iterate live entries by slot index (tolerates mutation during iteration); `f` gets the pair in slots.
pub(crate) fn each_entry(c: &mut Ctx, h: impl Rooted, mut f: impl FnMut(&mut Ctx, &Slot, &Slot) -> Result<bool, Esc>) -> Result<(), Esc> {
    c.park(2, |c, q| {
        c.hash_iter_enter(h.v(c));
        let mut i = c.hash_first_slot(h.v(c));
        let mut r = Ok(());
        while let Some((k, v)) = c.hash_entry_at(h.v(c), i) {
            if k != UNDEF {
                q.set(0, k); q.set(1, v);
                match f(c, q.slot(0), q.slot(1)) { Ok(true) => {}, Ok(false) => break, Err(e) => { r = Err(e); break; } }
            }
            i += 1;
        }
        c.hash_iter_leave(h.v(c));
        r
    })
}
/// Insert the entries of `src` into `dst` (another hash), slot by slot: hashing a key may run Ruby code.
fn copy_entries(c: &mut Ctx, dst: impl Rooted, src: impl Rooted, dup_keys: bool) -> Result<(), Esc> {
    let mut i = 0;
    while let Some((k, v)) = c.hash_entry_at(src.v(c), i) {
        if k != UNDEF { if dup_keys { hash_aset(c, dst.v(c), k, v)?; } else { hash_set(c, dst.v(c), k, v)?; } }
        i += 1;
    }
    Ok(())
}
fn set_defaults(c: &mut Ctx, h: Value, d: Value, p: Value) { let r = c.hash_mut(h); r.default = d; r.default_proc = p; }
/// rb_lambda_call (Enumerable#map): a Method proc needing 2+ arguments is yielded k, v.
#[cold]
fn method_wants_two(c: &Ctx, blk: Blk) -> bool {
    let Some(m) = c.block_method(blk) else { return false };
    let a = crate::builtins::proc::method_arity(c, c.method_obj(m).me);
    (if a >= 0 { a } else { -a - 1 }) >= 2
}
/// |k, v| blocks receive two args; |pair| receives [k, v]
fn wants_two(c: &Ctx, blk: Blk) -> bool {
    matches!(c.block_params(blk), Some(p) if p.lead.len() + p.post.len() + p.opt.len() >= 2 || p.rest.is_some() && p.lead.len() >= 1)
}
/// Enumerable#map's rb_lambda_call: the block's min arity (2+) makes #each yield two values; a lambda's optional/rest do not count.
fn map_wants_two(c: &Ctx, blk: Blk) -> bool {
    match c.block_params(blk) {
        Some(p) if is_lambda_block(c, blk) => p.lead.len() + p.post.len() >= 2,
        Some(p) => p.lead.len() + p.post.len() + p.opt.len() >= 2 || p.rest.is_some() && p.lead.len() >= 1,
        None => method_wants_two(c, blk),
    }
}
/// A lambda is never given the pair as two values (the packed rb_assoc_new); `wants_two` for the rest.
fn pair_two(c: &Ctx, blk: Blk) -> bool { wants_two(c, blk) && !is_lambda_block(c, blk) }
/// rb_yield_force_blockarg(ary): a lambda iseq takes the elements with block-argument setup, other blocks the array.
pub fn yield_forced(c: &mut Ctx, blk: Blk, ary: Value) -> RV {
    let args: Vec<Value> = match c.block_params(blk) {
        Some(p) if is_lambda_block(c, blk) => {
            let min = p.lead.len() + p.post.len();
            let max = if p.rest.is_some() { usize::MAX } else { min + p.opt.len() };
            let has_kw = !p.kw.is_empty() || p.kwrest.is_some();
            let ambiguous = min == 1 && max == 1 && !has_kw;
            let splat = (min > 0 || !p.opt.is_empty() || has_kw) && !ambiguous && !(has_kw && max == 1);
            let mut a = if splat { c.ary(ary).to_vec() } else { vec![ary] };
            a.truncate(max);
            while a.len() < min { a.push(NIL); }
            a
        }
        _ => vec![ary],
    };
    yield_block(c, blk, &args)
}
/// Enumerable#find on a Hash with a lambda block (enum.c find_i); None for any other block or receiver.
pub fn find_lambda(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk) -> Option<RV> {
    if !is_hash(slf) || blk.is_null() || !is_lambda_block(c, blk) || c.block_params(blk).is_none() || crate::builtins::enum_native::each_overridden(c, slf, h_each) { return None; }
    let ifnone = a.first().copied().unwrap_or(NIL);
    // q0 the Hash, q1 ifnone, q2 the pair found
    Some(c.park(3, |c, q| {
        q.set(0, slf); q.set(1, ifnone);
        let mut found = false;
        each_entry(c, q.slot(0), |c, k, v| {
            let pr = c.ary_new_from(&[k.get(), v.get()]);
            q.set(2, pr);
            if yield_forced(c, blk, pr)?.truthy() { found = true; return Ok(false); }
            Ok(true)
        })?;
        if found { return Ok(q.get(2)); }
        if q.get(1) != NIL { funcall(c, q.get(1), s::call, &[], std::ptr::null()) } else { Ok(NIL) }
    }))
}
/// hash_dup_with_compare_by_id: a Hash with the entries and the identity flag, no defaults.
fn dup_with_identity(c: &mut Ctx, h: Value) -> Value {
    let mut d = c.hash(h).dup();
    d.default = NIL; d.default_proc = NIL;
    let k = c.vm().c_hash.get();
    c.alloc(k, Body::Hash(Box::new(d)))
}
/// An empty Hash with h's identity flag (copy_compare_by_id).
fn new_like(c: &mut Ctx, h: Value) -> Value {
    let id = c.hash(h).identity;
    let o = c.hash_new();
    if id { c.hash_mut(o).identity = true; }
    o
}
/// to_hash (rb_convert_type): a Hash or TypeError.
fn to_hash_conv(c: &mut Ctx, v: impl Rooted) -> RV {
    match check_hash(c, v.v(c))? { Some(h) => Ok(h), None => type_err(c, format!("no implicit conversion of {} into Hash", class_name_for_err(c, v.v(c)))) }
}
#[inline]
fn yield_pair(c: &mut Ctx, blk: Blk, k: Value, v: Value) -> RV { let two = wants_two(c, blk); yield_kv(c, blk, two, k, v) }
#[inline]
fn yield_kv(c: &mut Ctx, blk: Blk, two: bool, k: Value, v: Value) -> RV {
    if two { return yield_block(c, blk, &[k, v]); }
    let p = c.ary_new_from(&[k, v]);
    yield_block(c, blk, &[p])
}

cfa!(h_initialize, |c, a, blk| {
    modify(c, a.recv().v(c))?;
    let np = if kw_arg(c, &a.vals(c)).is_some() { a.len() - 1 } else { a.len() };
    if np < a.len() {
        kw_unknown(c, a.arg(np).v(c), &["capacity"])?;
        // capacity goes through NUM2LONG: a String is a TypeError
        if let Some(cap) = crate::hash::hash_get_opt(c, a.arg(np).v(c), Value::sym(intern(b"capacity")))? { crate::builtins::numeric_methods::num_to_long(c, cap)?; }
    }
    if !blk.is_null() {
        if np != 0 { return argc_err(c, np, 0, 0); }
        let p = block_to_proc(c, blk)?;
        default_proc_arity_check(c, p)?;
        set_defaults(c, a.recv().v(c), NIL, p);
    } else {
        if np > 1 { return argc_err(c, np, 0, 1); }
        let d = if np == 1 { a.arg(0).v(c) } else { NIL };
        set_defaults(c, a.recv().v(c), d, NIL);
    }
    Ok(a.recv().v(c))
});
cfa!(h_s_aref, |c, a, blk| c.park(1, |c, hs| {
    // the new Hash parked while #to_hash / #to_ary / #hash run
    let h = c.hash_new(); obj_set_klass(h, a.recv().v(c)); hs.set(0, h);
    if a.len() == 1 {
        if let Some(src) = check_hash(c, a.arg(0).v(c))? {
            crate::args::rooted(c, src, |c, src| copy_entries(c, hs.slot(0), src, true))?;
            return Ok(hs.get(0));
        }
        if let Some(arr) = check_array(c, a.arg(0).v(c))? {
            crate::args::rooted(c, arr, |c, arr| {
                let n = c.ary_len(arr.get());
                for i in 0..n {
                    let p = c.ary_get(arr.get(), i);
                    let p = match check_array(c, p)? { Some(p) => p, None => { let p = c.ary_get(arr.get(), i); return arg_err(c, format!("wrong element type {} at {} (expected array)", class_name_for_err(c, p), i)) } };
                    match c.ary(p) { &[k] => hash_aset(c, hs.get(0), k, NIL)?, &[k, v] => hash_aset(c, hs.get(0), k, v)?, x => { let n = x.len(); return arg_err(c, format!("invalid number of elements ({} for 1..2)", n)) } }
                }
                Ok(())
            })?;
            return Ok(hs.get(0));
        }
    }
    if a.len() % 2 != 0 { return arg_err(c, "odd number of arguments for Hash"); }
    for i in (0..a.len()).step_by(2) { hash_aset(c, hs.get(0), a.arg(i).v(c), a.arg(i + 1).v(c))?; }
    Ok(hs.get(0))
}));
cfa!(#[inline] h_aref, |c, a, blk| h_aref_at(c, a.recv().v(c), a.arg(0).v(c), ()));
cfa!(#[inline] h_aset, |c, a, blk| h_aset_at(c, a.recv().v(c), a.arg(0).v(c), a.arg(1).v(c), ()));
/// Hash#[] / Hash#[]= with the line an operator node stores only where they raise or call out.  The values are
/// read only before the first GC point (hash.rs roots them for its slow paths); h_aset_at answers v read again.
#[inline] pub fn h_aref_at(c: &mut Ctx, slf: Value, k: Value, line: impl AtLine) -> RV { crate::hash::hash_aref_at(c, slf, k, line) }
#[inline] pub fn h_aset_at(c: &mut Ctx, slf: Value, k: Value, v: Value, line: impl AtLine) -> RV { crate::hash::hash_aset_at(c, slf, k, v, line) }
cfa!(h_fetch, |c, a, blk| {
    a.check_argc(c, 1, 2)?;
    if !blk.is_null() && a.len() == 2 { gvar_warn(c, "block supersedes default value argument", false)?; }
    match hash_get_opt(c, a.recv().v(c), a.arg(0).v(c))? {
        Some(v) => Ok(v),
        None => {
            if !blk.is_null() { return yield1(c, blk, a.arg(0).v(c)); }
            if a.len() > 1 { return Ok(a.arg(1).v(c)); }
            let mut ins = inspect_str(c, a.arg(0).v(c))?;
            // rb_hash_fetch: a key's inspect over 65 characters is cut to 62 plus "..."
            if ins.chars().nth(65).is_some() { if let Some((i, _)) = ins.char_indices().nth(62) { ins.truncate(i); ins.push_str("..."); } }
            let e = make_exception_rb(c, c.vm().c_key_error.get(), &format!("key not found: {}", ins));
            crate::args::rooted(c, e, |c, e| {
                ivar_set_raw(c, e.get(), s::key, a.arg(0).v(c)); ivar_set_raw(c, e.get(), s::receiver, a.recv().v(c));
                Err(raise_exc(c, e.get()))
            })
        }
    }
});
cfa!(h_key_p, |c, a, blk| Ok(Value::bool(hash_lookup(c, a.recv().v(c), a.arg(0).v(c))?.is_some())));
cfa!(h_value_p, |c, a, blk| {
    let mut found = false;
    each_entry(c, a.recv(), |c, _k, v| { if crate::builtins::array_methods::rb_eq(c, v.get(), a.arg(0).v(c))? { found = true; return Ok(false); } Ok(true) })?;
    Ok(Value::bool(found))
});
cfa!(h_key, |c, a, blk| {
    let mut found = NIL;
    each_entry(c, a.recv(), |c, k, v| { if crate::builtins::array_methods::rb_eq(c, v.get(), a.arg(0).v(c))? { found = k.get(); return Ok(false); } Ok(true) })?;
    Ok(found)
});
cfa!(h_delete, |c, a, blk| {
    modify(c, a.recv().v(c))?;
    match hash_delete(c, a.recv().v(c), a.arg(0).v(c))? { Some(v) => Ok(v), None => if blk.is_null() { Ok(NIL) } else { yield1(c, blk, a.arg(0).v(c)) } }
});
cfa!(#[inline] h_size, |c, a, blk| Ok(Value::fix(c.hash_len(a.recv().v(c)) as i64)));
cfa!(#[inline] h_empty, |c, a, blk| Ok(Value::bool(c.hash_len(a.recv().v(c)) == 0)));
cfa!(h_keys, |c, a, blk| Ok(c.ary_from_vec(c.hash(a.recv().v(c)).entries.iter().filter(|e| e.key != UNDEF).map(|e| e.key).collect())));
cfa!(h_values, |c, a, blk| Ok(c.ary_from_vec(c.hash(a.recv().v(c)).entries.iter().filter(|e| e.key != UNDEF).map(|e| e.val).collect())));
cfa!(h_values_at, |c, a, blk| c.park(1, |c, p| {
    p.set(0, c.ary_new());
    for i in 0..a.len() { let v = hash_aref(c, a.recv().v(c), a.arg(i).v(c))?; c.ary_push(p.get(0), v); }
    Ok(p.get(0))
}));
cfa!(h_fetch_values, |c, a, blk| c.park(1, |c, p| {
    p.set(0, c.ary_new());
    for i in 0..a.len() { let v = h_fetch::call(c, a.recv().v(c), &[a.arg(i).v(c)], blk)?; c.ary_push(p.get(0), v); }
    Ok(p.get(0))
}));
/// Hash#each for a baked site (inline_iter.rs: a block with 2+ parameters), each pair as two values through `y`.
#[inline(always)]
pub fn h_each_loop(c: &mut Ctx, slf: impl Rooted, y: &mut impl FnMut(&mut Ctx, &[Value]) -> RV) -> RV {
    // no park: a baked site runs this in the block's frame and resets sp at each step (node_call_blk);
    // `y` stores the pair in the block's slots before anything can collect
    c.hash_iter_enter(slf.v(c));
    let mut i = c.hash_first_slot(slf.v(c));
    let mut r = Ok(());
    while let Some((k, v)) = c.hash_entry_at(slf.v(c), i) {
        if k != UNDEF { if let Err(e) = y(c, &[k, v]) { r = Err(e); break; } }
        i += 1;
    }
    c.hash_iter_leave(slf.v(c));
    r?;
    Ok(slf.v(c))
}
cfa!(h_each, |c, a, blk| enum_or(c, a.recv().v(c), "each", &a.vals(c), blk, |c| { let two = wants_two(c, blk) && !is_lambda_block(c, blk); let mut bl = BlockLoop::new(c, blk, if two { 2 } else { 1 }); each_entry(c, a.recv(), |c, k, v| { if two { bl.step(c, &[k.get(), v.get()])?; } else { let p = c.ary_new_from(&[k.get(), v.get()]); bl.step(c, &[p])?; } Ok(true) })?; Ok(a.recv().v(c)) }));
cfa!(h_each_key, |c, a, blk| enum_or(c, a.recv().v(c), "each_key", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); each_entry(c, a.recv(), |c, k, _v| { bl.step(c, &[k.get()])?; Ok(true) })?; Ok(a.recv().v(c)) }));
cfa!(h_each_value, |c, a, blk| enum_or(c, a.recv().v(c), "each_value", &a.vals(c), blk, |c| { let mut bl = BlockLoop::new(c, blk, 1); each_entry(c, a.recv(), |c, _k, v| { bl.step(c, &[v.get()])?; Ok(true) })?; Ok(a.recv().v(c)) }));
cfa!(h_each_with_index, |c, a, blk| enum_or(c, a.recv().v(c), "each_with_index", &a.vals(c), blk, |c| {
    let mut bl = BlockLoop::new(c, blk, 2);
    let mut i = 0;
    // a destructuring block |(k, v), i| is not block_fast: yield directly, as before BlockLoop
    if !bl.fast() { each_entry(c, a.recv(), |c, k, v| { let p = c.ary_new_from(&[k.get(), v.get()]); yield_block(c, blk, &[p, Value::fix(i)])?; i += 1; Ok(true) })?; return Ok(a.recv().v(c)); }
    each_entry(c, a.recv(), |c, k, v| { let p = c.ary_new_from(&[k.get(), v.get()]); bl.step(c, &[p, Value::fix(i)])?; i += 1; Ok(true) })?; Ok(a.recv().v(c))
}));
cfa!(h_map, |c, a, blk| enum_or(c, a.recv().v(c), "map", &a.vals(c), blk, |c| c.park(1, |c, p| {
    p.set(0, c.ary_new());
    let two = map_wants_two(c, blk);
    each_entry(c, a.recv(), |c, k, v| { let r = yield_kv(c, blk, two, k.get(), v.get())?; c.ary_push(p.get(0), r); Ok(true) })?;
    Ok(p.get(0))
})));
cfa!(h_flat_map, |c, a, blk| enum_or(c, a.recv().v(c), "flat_map", &a.vals(c), blk, |c| c.park(1, |c, p| {
    p.set(0, c.ary_new());
    let two = pair_two(c, blk);
    each_entry(c, a.recv(), |c, k, v| {
        let r = yield_kv(c, blk, two, k.get(), v.get())?;
        if is_array(r) { c.ary_concat(p.get(0), r); return Ok(true); }
        crate::args::rooted(c, r, |c, r| { match check_array(c, r.get())? { Some(ra) => c.ary_concat(p.get(0), ra), None => c.ary_push(p.get(0), r.get()) } Ok(true) })
    })?;
    Ok(p.get(0))
})));
/// rb_hash_select / reject: the copy is iterated (and pruned), so the receiver may change meanwhile.
fn sel(c: &mut Ctx, slf: impl Rooted, blk: Blk, want: bool) -> RV {
    let out = dup_with_identity(c, slf.v(c));
    crate::args::rooted(c, out, |c, os| { sel_b(c, os, blk, want)?; Ok(os.get()) })
}
cfa!(h_select, |c, a, blk| enum_or(c, a.recv().v(c), "select", &a.vals(c), blk, |c| sel(c, a.recv(), blk, true)));
cfa!(h_reject, |c, a, blk| enum_or(c, a.recv().v(c), "reject", &a.vals(c), blk, |c| sel(c, a.recv(), blk, false)));
fn sel_b(c: &mut Ctx, slf: impl Rooted, blk: Blk, want: bool) -> Result<bool, Esc> {
    modify(c, slf.v(c))?;
    // q0: the key yielded (compared again after the block)
    c.park(1, |c, q| {
        let mut changed = false;
        let mut i = 0;
        c.hash_iter_enter(slf.v(c));
        let r: Result<(), Esc> = (|| {
            while i < c.hash_slots(slf.v(c)) {
                if let Some((k, v)) = c.hash_entry_at(slf.v(c), i) {
                    if k != UNDEF {
                        q.set(0, k);
                        if yield_block(c, blk, &[k, v])?.truthy() != want {
                            modify(c, slf.v(c))?;
                            if c.hash_entry_at(slf.v(c), i).map(|e| e.0) == Some(q.get(0)) { c.hash_delete_slot(slf.v(c), i); changed = true; }
                        }
                    }
                }
                i += 1;
            }
            Ok(())
        })();
        c.hash_iter_leave(slf.v(c));
        r?;
        Ok(changed)
    })
}
cfa!(h_select_b, |c, a, blk| enum_or(c, a.recv().v(c), "select!", &a.vals(c), blk, |c| Ok(if sel_b(c, a.recv(), blk, true)? { a.recv().v(c) } else { NIL })));
cfa!(h_keep_if, |c, a, blk| enum_or(c, a.recv().v(c), "keep_if", &a.vals(c), blk, |c| { sel_b(c, a.recv(), blk, true)?; Ok(a.recv().v(c)) }));
cfa!(h_reject_b, |c, a, blk| enum_or(c, a.recv().v(c), "reject!", &a.vals(c), blk, |c| Ok(if sel_b(c, a.recv(), blk, false)? { a.recv().v(c) } else { NIL })));
cfa!(h_delete_if, |c, a, blk| enum_or(c, a.recv().v(c), "delete_if", &a.vals(c), blk, |c| { sel_b(c, a.recv(), blk, false)?; Ok(a.recv().v(c)) }));
cfa!(h_filter_map, |c, a, blk| enum_or(c, a.recv().v(c), "filter_map", &a.vals(c), blk, |c| c.park(1, |c, p| {
    p.set(0, c.ary_new());
    let two = pair_two(c, blk);
    each_entry(c, a.recv(), |c, k, v| { let r = yield_kv(c, blk, two, k.get(), v.get())?; if r.truthy() { c.ary_push(p.get(0), r); } Ok(true) })?;
    Ok(p.get(0))
})));
cfa!(h_find, |c, a, blk| enum_or(c, a.recv().v(c), "find", &a.vals(c), blk, |c| {
    let mut res = NIL;
    each_entry(c, a.recv(), |c, k, v| { if yield_pair(c, blk, k.get(), v.get())?.truthy() { res = c.ary_new_from(&[k.get(), v.get()]); return Ok(false); } Ok(true) })?;
    Ok(res)
}));
cfa!(h_any, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if !a.is_empty() && !blk.is_null() { gvar_warn(c, "given block not used", false)?; }
    if blk.is_null() && a.is_empty() { return Ok(Value::bool(c.hash_len(a.recv().v(c)) > 0)); }
    let mut res = false;
    let two = pair_two(c, blk);
    each_entry(c, a.recv(), |c, k, v| {
        let t = if !a.is_empty() { let p = c.ary_new_from(&[k.get(), v.get()]); crate::rt::srb_eqq(c, a.arg(0).v(c), p, &mut CallCache::default())? } else { yield_kv(c, blk, two, k.get(), v.get())?.truthy() };
        if t { res = true; return Ok(false); }
        Ok(true)
    })?;
    Ok(Value::bool(res))
});
cfa!(h_all, |c, a, blk| {
    let mut res = true;
    each_entry(c, a.recv(), |c, k, v| { let t = if blk.is_null() { true } else { yield_pair(c, blk, k.get(), v.get())?.truthy() }; if !t { res = false; return Ok(false); } Ok(true) })?;
    Ok(Value::bool(res))
});
cfa!(h_count, |c, a, blk| {
    if blk.is_null() && a.is_empty() { return Ok(Value::fix(c.hash_len(a.recv().v(c)) as i64)); }
    let mut n = 0;
    each_entry(c, a.recv(), |c, k, v| {
        let t = if !a.is_empty() { let p = c.ary_new_from(&[k.get(), v.get()]); crate::builtins::array_methods::rb_eq(c, p, a.arg(0).v(c))? } else { yield_pair(c, blk, k.get(), v.get())?.truthy() };
        if t { n += 1; }
        Ok(true)
    })?;
    Ok(Value::fix(n))
});
cfa!(h_to_a, |c, a, blk| hash_to_a_r(c, a.recv()));
cfa!(h_to_h, |c, a, blk| {
    if blk.is_null() {
        if obj_klass(a.recv().v(c)) == c.vm().c_hash.get() { return Ok(a.recv().v(c)); }
        let h = c.hash_dup(a.recv().v(c)); obj_set_klass(h, c.vm().c_hash.get()); return Ok(h);
    }
    c.park(1, |c, os| {
        os.set(0, c.hash_new());
        each_entry(c, a.recv(), |c, k, v| {
            let r = yield_block(c, blk, &[k.get(), v.get()])?;
            let p = crate::args::rooted(c, r, |c, r| match check_array(c, r.get())? { Some(p) => Ok(p), None => type_err(c, format!("wrong element type {} (expected array)", class_name_for_err(c, r.get()))) })?;
            if c.ary_len(p) != 2 { return arg_err(c, format!("element has wrong array length (expected 2, was {})", c.ary_len(p))); }
            let (k, v) = (c.ary_get(p, 0), c.ary_get(p, 1));
            hash_aset(c, os.get(0), k, v)?; Ok(true)
        })?;
        Ok(os.get(0))
    })
});
cfa!(h_to_hash, |c, a, blk| Ok(a.recv().v(c)));
pub fn hash_inspect(c: &mut Ctx, slf: Value) -> RV { crate::args::rooted(c, slf, |c, s| hash_inspect_r(c, s)) }
pub fn hash_inspect_r(c: &mut Ctx, slf: impl Rooted) -> RV {
    if c.hash_len(slf.v(c)) == 0 { return Ok(c.str_new_enc(b"{}", ENC_ASCII)); }
    if !rec_enter(c, slf.v(c), s::inspect)? { return Ok(c.str_new_enc(b"{...}", ENC_ASCII)); }
    // inspect_hash: the first key's inspect gives the encoding, the rest is appended (rb_str_buf_append).
    // The result parked: the inspects collect
    let r = c.park(1, |c, p| {
    p.set(0, c.str_new_enc(b"{", ENC_BINARY));
    let mut first = true;
    let r = each_entry(c, slf, |c, k, v| {
        if !first { c.rstring_mut(p.get(0)).b.extend_from_slice(b", "); }
        let ksym = k.get().is_sym();
        let ks = if ksym {
            let ky = k.get().as_sym();
            let nm = crate::symbol::sym_bytes(ky);
            let enc = crate::builtins::symbol_methods::sym_encoding(ky);
            // the name is checked in its UTF-8 form (a symbol of another encoding is converted)
            let u8nm = if enc == ENC_UTF8 || enc == ENC_ASCII { Some(nm.to_vec()) } else { crate::builtins::econv::convert_string(crate::builtins::encoding::enc_name(enc), "UTF-8", nm) };
            let simple = u8nm.as_deref().is_some_and(|u| (crate::string::sym_is_simple(u) && !u.ends_with(b"=") || (u.ends_with(b"?") || u.ends_with(b"!"))) && !u.is_empty() && (u[0].is_ascii_alphabetic() || u[0] == b'_' || u[0] >= 0x80));
            // rb_str_symname_p: a non-ASCII name is quoted unless the inspect result encoding is the symbol's
            let printable = crate::string::inspect_resenc() == enc || crate::string::is_ascii(nm);
            let (mut b, e) = if simple && printable { (nm.to_vec(), if nm.is_ascii() { ENC_ASCII } else { enc }) } else {
                let r = crate::string::inspect_resenc();
                (crate::string::inspect_vec(nm, if nm.is_ascii() { ENC_ASCII } else { enc }), if crate::builtins::encoding::ascii_compat(r) { r } else { ENC_ASCII })
            };
            b.extend_from_slice(b": ");
            let e = if b.is_ascii() { ENC_ASCII } else { e };
            c.str_new_enc(&b, e)
        } else {
            let ks = inspect_value(c, k.get())?;
            if first { let e = c.str_enc(ks); c.rstring_mut(p.get(0)).set_enc(e); }
            crate::string::str_append_str(c, p.get(0), ks)?;
            c.str_new_enc(b" => ", ENC_ASCII)
        };
        if first && ksym { let e = c.str_enc(ks); c.rstring_mut(p.get(0)).set_enc(e); }
        first = false;
        crate::string::str_append_str(c, p.get(0), ks)?;
        let vs = inspect_value(c, v.get())?;
        crate::string::str_append_str(c, p.get(0), vs)?;
        Ok(true)
    });
    r?;
    c.rstring_mut(p.get(0)).b.extend_from_slice(b"}");
    Ok(p.get(0))
    });
    rec_leave(c, slf.v(c), s::inspect);
    r
}
cfa!(h_inspect, |c, a, blk| hash_inspect_r(c, a.recv()));
cfa!(h_eq, |c, a, blk| hash_equal(c, a.recv(), a.arg(0), false));
cfa!(h_eql, |c, a, blk| hash_equal(c, a.recv(), a.arg(0), true));
/// hash_equal: values compared by == or (eql) eql?.
fn hash_equal(c: &mut Ctx, slf: impl Rooted, o: impl Rooted, eql: bool) -> RV {
    if slf.v(c) == o.v(c) { return Ok(TRUE); }
    if !is_hash(o.v(c)) {
        if o.v(c).is_heap() && crate::builtins::kernel::rb_respond_to(c, o.v(c), s::to_hash)? { let r = funcall(c, o.v(c), if eql { s::eql_p } else { s::eq }, &[slf.v(c)], std::ptr::null())?; return Ok(Value::bool(r.truthy())); }
        return Ok(FALSE);
    }
    if c.hash_len(slf.v(c)) != c.hash_len(o.v(c)) { return Ok(FALSE); }
    if c.hash_len(slf.v(c)) > 0 && c.hash(slf.v(c)).identity != c.hash(o.v(c)).identity { return Ok(FALSE); }
    if !rec_enter(c, slf.v(c), s::eq)? { return Ok(TRUE); }
    let mut ok = true;
    let r = each_entry(c, slf, |c, k, v| {
        match hash_get_opt(c, o.v(c), k.get())? {
            Some(w) => { let same = if eql { key_eql(c, v.get(), w)? } else { crate::builtins::array_methods::rb_eq(c, v.get(), w)? }; if !same { ok = false; return Ok(false); } }
            None => { ok = false; return Ok(false); }
        }
        Ok(true)
    });
    rec_leave(c, slf.v(c), s::eq);
    r?;
    Ok(Value::bool(ok))
}
cfa!(h_hash, |c, a, blk| {
    let n = c.hash_len(a.recv().v(c)) as u64;
    let mut h = crate::astrust::hash_merge(n, 0x48617368);
    each_entry(c, a.recv(), |c, k, v| { let kh = crate::hash::ruby_hash(c, k.get())?; let vh = crate::hash::ruby_hash(c, v.get())?; h = h.wrapping_add(crate::astrust::hash_merge(kh, vh)); Ok(true) })?;
    Ok(Value::fix((h >> 2) as i64))
});
cfa!(h_merge, |c, a, blk| c.park(1, |c, p| {
    p.set(0, c.hash_dup(a.recv().v(c)));
    obj_set_klass(p.get(0), c.vm().c_hash.get());
    if obj_klass(a.recv().v(c)) != c.vm().c_hash.get() { obj_set_klass(p.get(0), real_class_of(c, a.recv().v(c))); }
    // rb_hash_dup copies the receiver's ivars
    if obj_flags(a.recv().v(c)) & FL_EXIVAR != 0 {
        // re-read each step: ivar_set_raw may allocate (no Rust Vec of Values across it)
        let n = ivar_list(c, a.recv().v(c)).len();
        for j in 0..n { let (k, v) = ivar_list(c, a.recv().v(c))[j]; ivar_set_raw(c, p.get(0), k, v); }
    }
    update_into(c, p.slot(0), a, blk)?;
    Ok(p.get(0))
}));
cfa!(h_update, |c, a, blk| { update_into(c, a.recv(), a, blk)?; Ok(a.recv().v(c)) });
/// Hash#update of `dst` with each argument of `a`.
fn update_into(c: &mut Ctx, dst: impl Rooted, a: Args<'_>, blk: Blk) -> Result<(), Esc> {
    modify(c, dst.v(c))?;
    for i in 0..a.len() {
        let o = to_hash_conv(c, a.arg(i))?;
        crate::args::rooted(c, o, |c, o| each_entry(c, o, |c, k, v| {
            let nv = if !blk.is_null() {
                match hash_get_opt(c, dst.v(c), k.get())? {
                    Some(old) => {
                        c.hash_iter_enter(dst.v(c)); let r = yield_block(c, blk, &[k.get(), old, v.get()]); c.hash_iter_leave(dst.v(c));
                        let r = r?;
                        // the block deleted the entry (clear): st_update has nothing to assign to
                        if hash_get_opt(c, dst.v(c), k.get())?.is_none() { return Ok(true); }
                        r
                    }
                    None => v.get(),
                }
            } else { v.get() };
            modify(c, dst.v(c))?;
            hash_aset(c, dst.v(c), k.get(), nv)?; Ok(true)
        }))?;
    }
    Ok(())
}
cfa!(h_clear, |c, a, blk| { modify(c, a.recv().v(c))?; c.hash_clear(a.recv().v(c)); Ok(a.recv().v(c)) });
cfa!(h_replace, |c, a, blk| {
    modify(c, a.recv().v(c))?;
    let o = match check_hash(c, a.arg(0).v(c))? { Some(o) => o, None => return type_err(c, format!("no implicit conversion of {} into Hash", crate::builtins::kernel::class_name_for_err(c, a.arg(0).v(c)))) };
    if o == a.recv().v(c) { return Ok(a.recv().v(c)); }
    if c.hash_iterating(a.recv().v(c)) { return err(c, c.vm().c_runtime_error.get(), "can't replace hash during iteration"); }
    let (d, others) = c.hash_mut_and(a.recv().raw());
    // the entries are copied with their stored hashes (CRuby's hash_copy): a key mutated since insertion stays unfindable in the copy
    if let Some(o) = others.hash(o) {
        let n = o.dup();
        d.clear(); d.identity = o.identity; d.default = o.default; d.default_proc = o.default_proc;
        d.entries = n.entries; d.index = n.index; d.live = n.live; d.first = 0;
    }
    Ok(a.recv().v(c))
});
cfa!(h_default, |c, a, blk| { a.check_argc(c, 0, 1)?;
    let p = c.hash(a.recv().v(c)).default_proc;
    if !a.is_empty() && p != NIL { return call_proc(c, p, &[a.recv().v(c), a.arg(0).v(c)], std::ptr::null()); }
    Ok(c.hash(a.recv().v(c)).default)
});
cfa!(h_set_default, |c, a, blk| { modify(c, a.recv().v(c))?; set_defaults(c, a.recv().v(c), a.arg(0).v(c), NIL); Ok(a.arg(0).v(c)) });
/// A lambda default proc must accept (hash, key).
fn default_proc_arity_check(c: &mut Ctx, p: Value) -> Result<(), Esc> {
    if !c.proc_data(p).is_lambda { return Ok(()); }
    let ar = crate::builtins::proc::proc_arity(c, p);
    if ar != 2 && !(ar < 0 && ar >= -3) { return type_err(c, format!("default_proc takes two arguments (2 for {})", ar)); }
    Ok(())
}
cfa!(h_default_proc, |c, a, blk| Ok(c.hash(a.recv().v(c)).default_proc));
cfa!(h_set_default_proc, |c, a, blk| {
    modify(c, a.recv().v(c))?;
    // q0: the proc (the argument, or its #to_proc)
    c.park(1, |c, q| {
        q.set(0, a.arg(0).v(c));
        if q.get(0) != NIL && !is_proc(q.get(0)) && respond_to(c, q.get(0), intern(b"to_proc"), true) {
            let r = funcall(c, q.get(0), intern(b"to_proc"), &[], std::ptr::null())?;
            if is_proc(r) { q.set(0, r); }
        }
        if q.get(0) != NIL && !is_proc(q.get(0)) { return type_err(c, format!("wrong default_proc type {} (expected Proc)", class_name_for_err(c, q.get(0)))); }
        if q.get(0) != NIL { default_proc_arity_check(c, q.get(0))?; }
        set_defaults(c, a.recv().v(c), NIL, q.get(0));
        Ok(q.get(0))
    })
});
cfa!(h_invert, |c, a, blk| c.park(1, |c, p| {
    p.set(0, c.hash_new());
    each_entry(c, a.recv(), |c, k, v| { hash_aset(c, p.get(0), v.get(), k.get())?; Ok(true) })?;
    Ok(p.get(0))
}));
cfa!(h_transform_values, |c, a, blk| enum_or(c, a.recv().v(c), "transform_values", &a.vals(c), blk, |c| c.park(1, |c, p| {
    p.set(0, new_like(c, a.recv().v(c)));
    each_entry(c, a.recv(), |c, k, v| { let nv = yield1(c, blk, v.get())?; hash_set(c, p.get(0), k.get(), nv)?; Ok(true) })?;
    Ok(p.get(0))
})));
cfa!(h_transform_values_b, |c, a, blk| enum_or(c, a.recv().v(c), "transform_values!", &a.vals(c), blk, |c| {
    modify(c, a.recv().v(c))?;
    // the value is replaced in its slot (CRuby's foreach_with_replace): no #hash / #eql? call, so a key mutated since insertion still works
    c.park(2, |c, q| {
        c.hash_iter_enter(a.recv().v(c));
        let mut i = c.hash_first_slot(a.recv().v(c));
        let mut r = Ok(());
        while let Some((k, v)) = c.hash_entry_at(a.recv().v(c), i) {
            if k != UNDEF {
                q.set(0, k); q.set(1, v);
                let nv = match yield1(c, blk, q.get(1)).and_then(|nv| { modify(c, a.recv().v(c))?; Ok(nv) }) { Ok(nv) => nv, Err(e) => { r = Err(e); break; } };
                if let Some((k2, _)) = c.hash_entry_at(a.recv().v(c), i) { if k2 == q.get(0) { c.hash_set_val_at(a.recv().v(c), i, nv); } }
            }
            i += 1;
        }
        c.hash_iter_leave(a.recv().v(c));
        r
    })?;
    Ok(a.recv().v(c))
}));
cfa!(h_transform_keys, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if a.is_empty() && blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, a.recv().v(c), intern(b"transform_keys"), &a.vals(c)); }
    let has_map = !a.is_empty();
    // p0 the result, p1 the map
    c.park(2, |c, p| {
        if has_map { let m = to_hash_conv(c, a.arg(0))?; p.set(1, m); }
        p.set(0, c.hash_new());
        each_entry(c, a.recv(), |c, k, v| {
            let nk = if has_map { match hash_get_opt(c, p.get(1), k.get())? { Some(x) => x, None => if blk.is_null() { k.get() } else { yield1(c, blk, k.get())? } } } else { yield1(c, blk, k.get())? };
            hash_aset(c, p.get(0), nk, v.get())?; Ok(true)
        })?;
        Ok(p.get(0))
    })
});
cfa!(h_transform_keys_b, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    if a.is_empty() && blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, a.recv().v(c), intern(b"transform_keys!"), &a.vals(c)); }
    let has_map = !a.is_empty();
    // Precise: p0 self, p1 the map, p2 the pairs' snapshot [k0, v0, ...], p3 new keys, p4 the new key
    c.precise_cfunc(a.recv().v(c), &[a.get(0).map_or(NIL, |x| x.v(c)), NIL, NIL, NIL], |c, p| {
        // gc::eval: #to_hash, the block, #hash and #eql? run Ruby code
        use crate::gc::eval as cons;
        if has_map { let m = cons(c, |c| to_hash_conv(c, p.slot(1)))?; p.set(1, m); }
        modify(c, p.get(0))?;
        // rb_hash_transform_keys_bang: over a snapshot of the pairs; a key is dropped unless it is already a new key
        let pairs = c.hash_pairs(p.get(0));
        let n = pairs.len();
        let snap = c.ary_from_vec(pairs.iter().flat_map(|&(k, v)| [k, v]).collect());
        p.set(2, snap);
        let new_keys = c.hash_new();
        p.set(3, new_keys);
        let key = |c: &Ctx, i: usize| c.ary_get(p.get(2), 2 * i);
        for i in 0..n {
            let nk = cons(c, |c| {
                let k = key(c, i);
                if !has_map { return yield1(c, blk, k); }
                match hash_get_opt(c, p.get(1), k)? { Some(x) => Ok(x), None => if blk.is_null() { Ok(key(c, i)) } else { let k = key(c, i); yield1(c, blk, k) } }
            })?;
            p.set(4, nk);
            if cons(c, |c| hash_get_opt(c, p.get(3), key(c, i)))?.is_none() { cons(c, |c| hash_delete(c, p.get(0), key(c, i)))?; }
            cons(c, |c| hash_aset(c, p.get(0), p.get(4), c.ary_get(p.get(2), 2 * i + 1)))?;
            cons(c, |c| hash_aset(c, p.get(3), p.get(4), NIL))?;
        }
        Ok(p.get(0))
    })
});
cfa!(h_sort_by_fallback, |c, a, blk| Ok(NIL));
cfa!(h_min_by_fallback, |c, a, blk| Ok(NIL));
cfa!(h_group_by, |c, a, blk| enum_or(c, a.recv().v(c), "group_by", &a.vals(c), blk, |c| c.park(3, |c, q| {
    // q0 the result, q1 the group key, q2 the pair
    q.set(0, c.hash_new());
    each_entry(c, a.recv(), |c, k, v| {
        q.set(1, yield_pair(c, blk, k.get(), v.get())?);
        q.set(2, c.ary_new_from(&[k.get(), v.get()]));
        match hash_get_opt(c, q.get(0), q.get(1))? {
            Some(arr) => c.ary_push(arr, q.get(2)),
            None => { let arr = c.ary_new_from(&[q.get(2)]); hash_set(c, q.get(0), q.get(1), arr)?; }
        }
        Ok(true)
    })?;
    Ok(q.get(0))
})));
cfa!(h_partition, |c, a, blk| enum_or(c, a.recv().v(c), "partition", &a.vals(c), blk, |c| c.park(2, |c, q| {
    q.set(0, c.ary_new()); q.set(1, c.ary_new());
    each_entry(c, a.recv(), |c, k, v| {
        let t = yield_pair(c, blk, k.get(), v.get())?.truthy();
        let p = c.ary_new_from(&[k.get(), v.get()]);
        c.ary_push(q.get(if t { 0 } else { 1 }), p);
        Ok(true)
    })?;
    Ok(c.ary_new_from(&[q.get(0), q.get(1)]))
})));
cfa!(h_sum, |c, a, blk| { let arr = hash_to_a_r(c, a.recv())?; crate::builtins::array_methods::a_sum::call(c, arr, &a.vals(c), blk) });
cfa!(h_min_by, |c, a, blk| { let arr = hash_to_a_r(c, a.recv())?; funcall(c, arr, intern(b"min_by"), &a.vals(c), blk) });
cfa!(h_sort_by, |c, a, blk| { let arr = hash_to_a_r(c, a.recv())?; funcall(c, arr, s::sort_by, &a.vals(c), blk) });
cfa!(h_slice, |c, a, blk| c.park(1, |c, p| {
    p.set(0, new_like(c, a.recv().v(c)));
    for i in 0..a.len() { if let Some(v) = hash_get_opt(c, a.recv().v(c), a.arg(i).v(c))? { hash_set(c, p.get(0), a.arg(i).v(c), v)?; } }
    Ok(p.get(0))
}));
cfa!(h_except, |c, a, blk| c.park(1, |c, p| {
    p.set(0, dup_with_identity(c, a.recv().v(c)));
    for i in 0..a.len() { hash_delete(c, p.get(0), a.arg(i).v(c))?; }
    Ok(p.get(0))
}));
cfa!(h_filter_keys_dig, |c, a, blk| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    let v = hash_aref(c, a.recv().v(c), a.arg(0).v(c))?;
    if a.len() == 1 || v == NIL { return Ok(v); }
    if !respond_to(c, v, intern(b"dig"), true) { return type_err(c, format!("{} does not have #dig method", { let k = real_class_of(c, v); class_path(c, k) })); }
    funcall(c, v, intern(b"dig"), &a.from(1).vals(c), std::ptr::null())
});
cfa!(h_shift, |c, a, blk| {
    modify(c, a.recv().v(c))?;
    if c.hash_len(a.recv().v(c)) == 0 { return Ok(NIL); }
    // the first live slot, deleted in place: no #hash / #eql? call (CRuby's st_shift)
    let i = c.hash_first_slot(a.recv().v(c));
    let (k, v) = c.hash_entry_at(a.recv().v(c), i).unwrap();
    // during an iteration CRuby deletes by key (shift_i_safe): a key mutated since insertion is not found, the entry stays
    if c.hash_iterating(a.recv().v(c)) {
        return c.park(2, |c, q| { q.set(0, k); q.set(1, v); crate::hash::hash_delete(c, a.recv().v(c), q.get(0))?; Ok(c.ary_new_from(&[q.get(0), q.get(1)])) });
    }
    c.hash_delete_slot(a.recv().v(c), i);
    Ok(c.ary_new_from(&[k, v]))
});
cfa!(h_first, |c, a, blk| {
    if a.is_empty() { let mut f = NIL; each_entry(c, a.recv(), |c, k, v| { f = c.ary_new_from(&[k.get(), v.get()]); Ok(false) })?; return Ok(f); }
    let n = crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))?;
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        each_entry(c, a.recv(), |c, k, v| { if c.ary_len(q.get(0)) as i64 >= n { return Ok(false); } let p = c.ary_new_from(&[k.get(), v.get()]); c.ary_push(q.get(0), p); Ok(true) })?;
        Ok(q.get(0))
    })
});
cfa!(h_compare_by_identity, |c, a, blk| {
    // an identity Hash answers self before the frozen check (rb_hash_compare_by_id)
    if c.hash(a.recv().v(c)).identity { return Ok(a.recv().v(c)); }
    modify(c, a.recv().v(c))?;
    // before the flag changes: a failed rehash would leave the index on the old hash codes
    if c.hash_iterating(a.recv().v(c)) { return err(c, c.vm().c_runtime_error.get(), "compare_by_identity during iteration"); }
    c.hash_mut(a.recv().raw()).identity = true;
    hash_rehash(c, a.recv().v(c))?;
    Ok(a.recv().v(c))
});
cfa!(h_compare_by_identity_p, |c, a, blk| Ok(Value::bool(c.hash(a.recv().v(c)).identity)));
cfa!(h_rehash, |c, a, blk| { modify(c, a.recv().v(c))?; hash_rehash(c, a.recv().v(c))?; Ok(a.recv().v(c)) });
cfa!(h_compact, |c, a, blk| {
    // rb_hash_dup: the class, defaults and identity stay
    let out = c.hash_dup(a.recv().v(c));
    let k = real_class_of(c, a.recv().v(c)); obj_set_klass(out, k);
    let mut i = 0;
    while let Some((k, v)) = c.hash_entry_at(out, i) { if k != UNDEF && v == NIL { c.hash_delete_slot(out, i); } i += 1; }
    Ok(out)
});
cfa!(h_compact_b, |c, a, blk| {
    modify(c, a.recv().v(c))?;
    let mut changed = false;
    let mut i = 0;
    // by slot: no key is hashed again, so nothing can run in between
    while let Some((k, v)) = c.hash_entry_at(a.recv().v(c), i) {
        if k != UNDEF && v == NIL { c.hash_delete_slot(a.recv().v(c), i); changed = true; }
        i += 1;
    }
    Ok(if changed { a.recv().v(c) } else { NIL })
});
cfa!(h_assoc, |c, a, blk| {
    if c.hash_len(a.recv().v(c)) == 0 { return Ok(NIL); }
    let (slf, key) = (a.recv(), a.arg(0));
    // an st table (more than 8 entries): its hash function with == (assoc_cmp)
    if c.hash_len(slf.v(c)) > 8 && !c.hash(slf.v(c)).identity {
        let kh = key_hash(c, key.v(c))?;
        let mut found = false;
        c.hash_iter_enter(slf.v(c));
        let mut i = 0;
        let res: Result<(), Esc> = (|| {
            while i < c.hash_slots(slf.v(c)) {
                let e = c.hash(slf.v(c)).entries[i];
                if e.key != UNDEF && e.hash == kh && crate::builtins::array_methods::rb_eq(c, key.v(c), e.key)? { found = true; break; }
                i += 1;
            }
            Ok(())
        })();
        c.hash_iter_leave(slf.v(c));
        res?;
        // the value read again: == collected
        if found { let v = c.hash(slf.v(c)).entries.get(i).map_or(NIL, |e| e.val); return Ok(c.ary_new_from(&[key.v(c), v])); }
    }
    let mut r = NIL;
    each_entry(c, slf, |c, k, v| { if crate::builtins::array_methods::rb_eq(c, key.v(c), k.get())? { r = c.ary_new_from(&[k.get(), v.get()]); return Ok(false); } Ok(true) })?;
    Ok(r)
});
cfa!(h_rassoc, |c, a, blk| {
    let mut r = NIL;
    each_entry(c, a.recv(), |c, k, v| { if crate::builtins::array_methods::rb_eq(c, v.get(), a.arg(0).v(c))? { r = c.ary_new_from(&[k.get(), v.get()]); return Ok(false); } Ok(true) })?;
    Ok(r)
});
cfa!(h_lt_le, |c, a, blk| {
    let o = a.arg(0);
    let mut ok = true;
    each_entry(c, a.recv(), |c, k, v| { match hash_get_opt(c, o.v(c), k.get())? { Some(w) if crate::builtins::array_methods::rb_eq(c, v.get(), w)? => {}, _ => { ok = false; return Ok(false); } } Ok(true) })?;
    Ok(Value::bool(ok))
});
cfa!(h_le, |c, a, blk| { let o = to_hash_conv(c, a.arg(0))?; h_lt_le::call(c, a.recv().v(c), &[o], blk) });
cfa!(h_lt, |c, a, blk| { let o = to_hash_conv(c, a.arg(0))?; if c.hash_len(a.recv().v(c)) >= c.hash_len(o) { return Ok(FALSE); } h_lt_le::call(c, a.recv().v(c), &[o], blk) });
cfa!(h_ge, |c, a, blk| { let o = to_hash_conv(c, a.arg(0))?; h_lt_le::call(c, o, &[a.recv().v(c)], blk) });
cfa!(h_gt, |c, a, blk| { let o = to_hash_conv(c, a.arg(0))?; if c.hash_len(a.recv().v(c)) <= c.hash_len(o) { return Ok(FALSE); } h_lt_le::call(c, o, &[a.recv().v(c)], blk) });
cfa!(h_freeze, |c, a, blk| { obj_set_flags(a.recv().v(c), FL_FROZEN); Ok(a.recv().v(c)) });
/// The body of Hash#to_proc's lambda (proc.rs gives it arity 1).
pub fn hash_proc_call(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV { a.with_vals(c, |c, d, args| {
    if args.len() != 1 { return argc_err(c, args.len(), 1, 1); }
    hash_aref(c, d, args[0])
}) }
cfa!(h_to_proc, |c, a, blk| {
    let b = Block::cfunc(c, hash_proc_call, a.recv().v(c));
    let k = c.vm().c_proc.get();
    let p = c.alloc(k, Body::Proc(Box::new(ProcData { blk: b, is_lambda: true, from_method: NIL })));
    c.proc_data_mut(p).blk.proc_val.set(p);
    Ok(p)
});
cfa!(h_s_try_convert, |c, a, blk| Ok(check_hash(c, a.arg(0).v(c))?.unwrap_or(NIL)));
cfa!(h_initialize_copy, |c, a, blk| h_replace::call(c, a.recv().v(c), &a.vals(c), blk));

cfa!(h_deconstruct_keys, |c, a, blk| Ok(a.recv().v(c)));
cfa!(h_flatten, |c, a, blk| {
    a.check_argc(c, 0, 1)?;
    let depth = if a.is_empty() { 1 } else { crate::builtins::numeric_methods::num_to_long(c, a.arg(0).v(c))? };
    if depth == 0 { return hash_to_a_r(c, a.recv()); }
    let flat: Vec<Value> = c.hash(a.recv().v(c)).entries.iter().filter(|e| e.key != UNDEF).flat_map(|e| [e.key, e.val]).collect();
    let out = c.ary_from_vec(flat);
    if depth > 1 || depth < 0 {
        let d = if depth < 0 { NIL } else { Value::fix(depth - 1) };
        return funcall(c, out, intern(b"flatten"), &[d], std::ptr::null());
    }
    Ok(out)
});

pub fn init(c: &mut Ctx, k: Value) {
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, k, n, f, a);
    define_private_cfunc(c, k, "initialize", h_initialize, -1);
    define_private_cfunc(c, k, "initialize_copy", h_initialize_copy, 1);
    define_singleton_cfunc(c, k, "[]", h_s_aref, -1);
    define_singleton_cfunc(c, k, "try_convert", h_s_try_convert, 1);
    d(c, "[]", h_aref, 1); d(c, "[]=", h_aset, 2);  d(c, "fetch", h_fetch, -1); d(c, "key?", h_key_p, 1); d(c, "has_key?", h_key_p, 1);
    d(c, "include?", h_key_p, 1); d(c, "member?", h_key_p, 1); d(c, "value?", h_value_p, 1); d(c, "has_value?", h_value_p, 1); d(c, "key", h_key, 1);
    d(c, "delete", h_delete, 1); d(c, "size", h_size, 0); d(c, "length", h_size, 0); d(c, "empty?", h_empty, 0); d(c, "keys", h_keys, 0);
    d(c, "values", h_values, 0); d(c, "values_at", h_values_at, -1); d(c, "fetch_values", h_fetch_values, -1); d(c, "each", h_each, 0); d(c, "each_pair", h_each, 0);
    d(c, "each_key", h_each_key, 0); d(c, "each_value", h_each_value, 0);
    d(c, "select", h_select, 0); d(c, "filter", h_select, 0); d(c, "reject", h_reject, 0); d(c, "select!", h_select_b, 0);
    d(c, "filter!", h_select_b, 0); d(c, "keep_if", h_keep_if, 0); d(c, "reject!", h_reject_b, 0); d(c, "delete_if", h_delete_if, 0);
    d(c, "any?", h_any, -1); d(c, "to_a", h_to_a, 0); d(c, "to_h", h_to_h, 0);
    d(c, "to_hash", h_to_hash, 0); d(c, "inspect", h_inspect, 0); crate::builtins::object::alias_builtin(c, k, "to_s", "inspect"); d(c, "==", h_eq, 1); d(c, "eql?", h_eql, 1); d(c, "hash", h_hash, 0);
    d(c, "merge", h_merge, -1); d(c, "update", h_update, -1); d(c, "merge!", h_update, -1); d(c, "clear", h_clear, 0); d(c, "replace", h_replace, 1);
    d(c, "default", h_default, -1); d(c, "default=", h_set_default, 1); d(c, "default_proc", h_default_proc, 0); d(c, "default_proc=", h_set_default_proc, 1);
    d(c, "invert", h_invert, 0); d(c, "transform_values", h_transform_values, 0); d(c, "transform_values!", h_transform_values_b, 0);
    d(c, "transform_keys", h_transform_keys, -1); d(c, "transform_keys!", h_transform_keys_b, -1); 
    d(c, "slice", h_slice, -1); d(c, "except", h_except, -1); d(c, "dig", h_filter_keys_dig, -1);
    d(c, "shift", h_shift, 0); d(c, "compare_by_identity", h_compare_by_identity, 0); d(c, "compare_by_identity?", h_compare_by_identity_p, 0);
    d(c, "rehash", h_rehash, 0); d(c, "compact", h_compact, 0); d(c, "compact!", h_compact_b, 0); d(c, "assoc", h_assoc, 1); d(c, "rassoc", h_rassoc, 1);
    d(c, "<=", h_le, 1); d(c, "<", h_lt, 1); d(c, ">=", h_ge, 1); d(c, ">", h_gt, 1); d(c, "freeze", h_freeze, 0); d(c, "to_proc", h_to_proc, 0);
    d(c, "store", h_aset, 2);
    d(c, "deconstruct_keys", h_deconstruct_keys, 1); d(c, "flatten", h_flatten, -1);
    let _ = (h_sort_by_fallback, h_min_by_fallback, h_find, h_all, h_count, h_group_by, h_partition, h_sum, h_min_by, h_sort_by, h_first);
}
