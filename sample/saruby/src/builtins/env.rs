// ENV: the process environment as a Hash-like object.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::obj_set_flags;
use crate::array::*;
use crate::builtins::exception::raise_errno_plain;
use crate::builtins::sys;
use crate::hash::*;
use crate::string::*;
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;
use crate::args::Rooted;
use crate::{cfa, cfa_pairs};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

fn name_arg(c: &mut Ctx, v: Value, what: &str) -> Result<Vec<u8>, Esc> {
    let s = expect_str(c, v)?;
    let b = c.str_bytes(s).to_vec();
    if b.contains(&0) { return arg_err(c, format!("bad environment variable {}: contains null byte", what)); }
    Ok(b)
}
fn get(name: &[u8]) -> Option<Vec<u8>> { if name.is_empty() || name.contains(&b'=') { return None; } std::env::var_os(std::ffi::OsStr::from_bytes(name)).map(|v| v.into_vec()) }
/// A name or value: in the locale encoding (UTF-8), converted to default_internal when set; frozen.
fn env_str(c: &mut Ctx, b: &[u8]) -> Value { let s = crate::builtins::encoding::external_str(c, b.to_vec(), crate::builtins::encoding::locale_enc()); obj_set_flags(s, FL_FROZEN); s }
fn set(c: &mut Ctx, name: &[u8], val: Option<&[u8]>) -> Result<(), Esc> {
    if name.is_empty() || name.contains(&b'=') {
        if val.is_none() { return Ok(()); }
        return Err(raise_errno_plain(c, 22, &format!("setenv({})", String::from_utf8_lossy(name))));
    }
    match val { Some(v) => { sys::setenv(&sys::cstr(name), &sys::cstr(v)); } None => { sys::unsetenv(&sys::cstr(name)); } }
    Ok(())
}
fn pairs() -> Vec<(Vec<u8>, Vec<u8>)> { std::env::vars_os().map(|(k, v)| (k.into_vec(), v.into_vec())).collect() }
// the Hash and each key parked while the next String is made
fn to_hash(c: &mut Ctx) -> RV {
    c.park(2, |c, q| {
        q.set(0, c.hash_new());
        for (k, v) in pairs() { q.set(1, env_str(c, &k)); let vs = env_str(c, &v); hash_set(c, q.get(0), q.get(1), vs)?; }
        Ok(q.get(0))
    })
}
cfa!(env_aref, |c, a, _b| { let k = name_arg(c, a.arg(0).v(c), "name")?; Ok(match get(&k) { Some(v) => env_str(c, &v), None => NIL }) });
cfa!(env_fetch, |c, a, b| {
    a.check_argc(c, 1, 2)?;
    let k = name_arg(c, a.arg(0).v(c), "name")?;
    if !b.is_null() && a.len() > 1 { crate::builtins::kernel::gvar_warn(c, "block supersedes default value argument", false)?; }
    if let Some(v) = get(&k) { return Ok(env_str(c, &v)); }
    if !b.is_null() { return yield1(c, b, a.arg(0).v(c)); }
    if a.len() > 1 { return Ok(a.arg(1).v(c)); }
    let e = make_exception_rb(c, c.vm().c_key_error.get(), &format!("key not found: {}", inspect_bytes(&k, ENC_UTF8)));
    ivar_set_raw(c, e, intern(b"receiver"), a.recv().v(c)); ivar_set_raw(c, e, intern(b"key"), a.arg(0).v(c));
    Err(raise_exc(c, e))
});
cfa!(env_aset, |c, a, _b| {
    let k = name_arg(c, a.arg(0).v(c), "name")?;
    if a.arg(1).v(c) == NIL { set(c, &k, None)?; return Ok(NIL); }
    let v = name_arg(c, a.arg(1).v(c), "value")?;
    set(c, &k, Some(&v))?;
    Ok(a.arg(1).v(c))
});
cfa!(env_delete, |c, a, b| {
    let k = name_arg(c, a.arg(0).v(c), "name")?;
    match get(&k) {
        Some(v) => { set(c, &k, None)?; Ok(env_str(c, &v)) }
        None => if b.is_null() { Ok(NIL) } else { yield1(c, b, a.arg(0).v(c)) },
    }
});
cfa!(env_key_p, |c, a, _b| { let k = name_arg(c, a.arg(0).v(c), "name")?; Ok(Value::bool(get(&k).is_some())) });
/// rb_check_string_type: the String (to_str), or None.
pub fn check_str(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if is_string(v) { return Ok(Some(v)); }
    if !v.is_heap() || !respond_to(c, v, intern(b"to_str"), true) { return Ok(None); }
    c.park(2, |c, p| {
        p.set(0, v);
        let s = funcall(c, p.get(0), intern(b"to_str"), &[], std::ptr::null())?;
        if s == NIL { return Ok(None); }
        p.set(1, s);
        if !is_string(s) { let k = crate::builtins::kernel::class_name_for_err(c, p.get(0)); return type_err(c, format!("can't convert {} into String ({}#to_str gives {})", k, k, class_path(c, real_class_of(c, p.get(1))))); }
        Ok(Some(p.get(1)))
    })
}
cfa!(env_value_p, |c, a, _b| {
    let Some(v) = check_str(c, a.arg(0).v(c))? else { return Ok(NIL) };
    let v = c.str_bytes(v).to_vec();
    Ok(Value::bool(pairs().iter().any(|p| p.1 == v)))
});
cfa!(env_key, |c, a, _b| { let v = name_arg(c, a.arg(0).v(c), "value")?; Ok(match pairs().into_iter().find(|p| p.1 == v) { Some(p) => env_str(c, &p.0), None => NIL }) });
cfa!(env_keys, |c, _a, _b| c.park(1, |c, p| { p.set(0, c.ary_new()); for (k, _) in pairs() { let s = env_str(c, &k); c.ary_push(p.get(0), s); } Ok(p.get(0)) }));
cfa!(env_values, |c, _a, _b| c.park(1, |c, p| { p.set(0, c.ary_new()); for (_, v) in pairs() { let s = env_str(c, &v); c.ary_push(p.get(0), s); } Ok(p.get(0)) }));
fn pair_ary(c: &mut Ctx, k: &[u8], v: &[u8]) -> Value {
    // the key String is parked while the value String is made
    c.park_low(1, |c, p| { let ks = env_str(c, k); p.set(0, ks); let vs = env_str(c, v); c.ary_new_from(&[p.get(0), vs]) })
}
// ENV.to_h: with a block, each [key, value] it returns (the block gets two values).
cfa!(env_to_h, |c, _a, b| {
    if b.is_null() { return to_hash(c); }
    // slots: key, value, the Hash being built, the block's result
    c.park(4, |c, p| {
        p.set(2, c.hash_new());
        for (k, v) in pairs() {
            p.set(0, env_str(c, &k)); p.set(1, env_str(c, &v));
            let r = yield_block(c, b, &[p.get(0), p.get(1)])?;
            p.set(3, r);
            let Some(r) = crate::array::check_array(c, p.get(3))? else { let n = crate::builtins::kernel::class_name_for_err(c, p.get(3)); return type_err(c, format!("wrong element type {} (expected array)", n)); };
            p.set(3, r);
            if c.ary_len(p.get(3)) != 2 { return arg_err(c, format!("element has wrong array length (expected 2, was {})", c.ary_len(p.get(3)))); }
            let (x, y) = (c.ary_get(p.get(3), 0), c.ary_get(p.get(3), 1));
            hash_aset(c, p.get(2), x, y)?;
        }
        Ok(p.get(2))
    })
});
cfa!(env_size, |_c, _a, _b| { Ok(Value::fix(pairs().len() as i64)) });
cfa!(env_empty, |_c, _a, _b| { Ok(Value::bool(pairs().is_empty())) });
fn env_clear(_c: &mut Ctx, s: Value, _a: &[Value], _b: Blk) -> RV { sys::clearenv(); Ok(s) }
cfa!(env_inspect, |c, _a, _b| { let h = to_hash(c)?; crate::builtins::hash_methods::hash_inspect(c, h) });
cfa!(env_to_s, |c, _a, _b| { Ok(c.str_new(b"ENV")) });
fn sized_enum(c: &mut Ctx, s: Value, a: &[Value]) -> RV {
    let Some(name) = c.cur_method_name() else { return Ok(NIL) };
    crate::builtins::enumerator::enum_for_sized(c, s, name, a)
}
cfa!(env_each_pair, |c, a, b| {
    if b.is_null() { return sized_enum(c, a.recv().v(c), &a.vals(c)); }
    for (k, v) in pairs() { let p = pair_ary(c, &k, &v); yield1(c, b, p)?; }
    Ok(a.recv().v(c))
});
cfa!(env_each_key, |c, a, b| {
    if b.is_null() { return sized_enum(c, a.recv().v(c), &a.vals(c)); }
    for (k, _) in pairs() { let x = env_str(c, &k); yield1(c, b, x)?; }
    Ok(a.recv().v(c))
});
cfa!(env_each_value, |c, a, b| {
    if b.is_null() { return sized_enum(c, a.recv().v(c), &a.vals(c)); }
    for (_, v) in pairs() { let x = env_str(c, &v); yield1(c, b, x)?; }
    Ok(a.recv().v(c))
});
/// select / filter (keep = true) and reject: a Hash of the pairs the block (key, value) decides.
fn env_select_impl(c: &mut Ctx, s: Value, a: &[Value], b: Blk, keep: bool) -> RV {
    if b.is_null() { return sized_enum(c, s, a); }
    // slots: key, value, the Hash being built
    c.park(3, |c, p| {
        p.set(2, c.hash_new());
        for (k, v) in pairs() {
            p.set(0, env_str(c, &k)); p.set(1, env_str(c, &v));
            if yield_block(c, b, &[p.get(0), p.get(1)])?.truthy() == keep { hash_aset(c, p.get(2), p.get(0), p.get(1))?; }
        }
        Ok(p.get(2))
    })
}
cfa!(env_select, |c, a, b| { env_select_impl(c, a.recv().v(c), &a.vals(c), b, true) });
cfa!(env_reject, |c, a, b| { env_select_impl(c, a.recv().v(c), &a.vals(c), b, false) });
/// select! / keep_if (keep = true), reject! / delete_if: delete the others; `bang` answers nil when nothing changed.
fn env_filter_bang(c: &mut Ctx, s: Value, a: &[Value], b: Blk, keep: bool, bang: bool) -> RV {
    if b.is_null() { return sized_enum(c, s, a); }
    let mut changed = false;
    // slots: key, value, ENV (the receiver is read again after the block ran)
    c.park(3, |c, p| {
        p.set(2, s);
        for (k, v) in pairs() {
            p.set(0, env_str(c, &k)); p.set(1, env_str(c, &v));
            if yield_block(c, b, &[p.get(0), p.get(1)])?.truthy() != keep { set(c, &k, None)?; changed = true; }
        }
        Ok(if bang && !changed { NIL } else { p.get(2) })
    })
}
cfa!(env_select_bang, |c, a, b| { env_filter_bang(c, a.recv().v(c), &a.vals(c), b, true, true) });
cfa!(env_keep_if, |c, a, b| { env_filter_bang(c, a.recv().v(c), &a.vals(c), b, true, false) });
cfa!(env_reject_bang, |c, a, b| { env_filter_bang(c, a.recv().v(c), &a.vals(c), b, false, true) });
cfa!(env_delete_if, |c, a, b| { env_filter_bang(c, a.recv().v(c), &a.vals(c), b, false, false) });
/// ENV.slice: the values of the names that exist, under the given key objects.
fn env_slice(c: &mut Ctx, _s: Value, a: &[Value], _b: Blk) -> RV {
    // slots: the Hash, the value String, then the names (copies)
    c.park(2 + a.len(), |c, p| {
        for (i, &x) in a.iter().enumerate() { p.set(2 + i, x); }
        p.set(0, c.hash_new());
        for i in 0..a.len() {
            let n = name_arg(c, p.get(2 + i), "name")?;
            if let Some(v) = get(&n) { p.set(1, env_str(c, &v)); hash_aset(c, p.get(0), p.get(2 + i), p.get(1))?; }
        }
        Ok(p.get(0))
    })
}
fn env_except(c: &mut Ctx, _s: Value, a: &[Value], _b: Blk) -> RV {
    // slots: the Hash, then the names (copies)
    c.park(1 + a.len(), |c, p| {
        for (i, &x) in a.iter().enumerate() { p.set(1 + i, x); }
        let h = to_hash(c)?;
        p.set(0, h);
        for i in 0..a.len() { hash_delete(c, p.get(0), p.get(1 + i))?; }
        Ok(p.get(0))
    })
}
fn env_values_at(c: &mut Ctx, _s: Value, a: &[Value], _b: Blk) -> RV {
    // slots: the result, then the names (copies)
    c.park(1 + a.len(), |c, p| {
        for (i, &x) in a.iter().enumerate() { p.set(1 + i, x); }
        p.set(0, c.ary_new());
        for i in 0..a.len() { let n = name_arg(c, p.get(1 + i), "name")?; let v = match get(&n) { Some(v) => env_str(c, &v), None => NIL }; c.ary_push(p.get(0), v); }
        Ok(p.get(0))
    })
}
cfa!(env_assoc, |c, a, _b| {
    let k = expect_str(c, a.arg(0).v(c))?;
    let n = c.str_bytes(k).to_vec();
    Ok(match get(&n) { Some(v) => c.park(1, |c, p| { p.set(0, env_str(c, &v)); let kk = expect_str(c, a.arg(0).v(c))?; Ok(c.ary_new_from(&[kk, p.get(0)])) })?, None => NIL })
});
cfa!(env_rassoc, |c, a, _b| {
    let Some(v) = check_str(c, a.arg(0).v(c))? else { return Ok(NIL) };
    let v = c.str_bytes(v).to_vec();
    Ok(match pairs().into_iter().find(|p| p.1 == v) { Some((k, v)) => pair_ary(c, &k, &v), None => NIL })
});
cfa!(env_invert, |c, _a, _b| {
    // slots: the Hash, key, value
    c.park(3, |c, p| {
        p.set(0, c.hash_new());
        for (k, v) in pairs() { p.set(1, env_str(c, &k)); p.set(2, env_str(c, &v)); hash_aset(c, p.get(0), p.get(2), p.get(1))?; }
        Ok(p.get(0))
    })
});
cfa!(env_to_a, |c, _a, _b| {
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        for (k, v) in pairs() { let p = pair_ary(c, &k, &v); c.ary_push(q.get(0), p); }
        Ok(q.get(0))
    })
});
cfa!(env_shift, |c, _a, _b| {
    let Some((k, v)) = pairs().into_iter().next() else { return Ok(NIL) };
    let p = pair_ary(c, &k, &v);
    set(c, &k, None)?;
    Ok(p)
});
// ENV.replace: every name and value is checked before the environment changes.
cfa!(env_replace, |c, a, _b| {
    let Some(h) = check_hash(c, a.arg(0).v(c))? else { return type_err(c, format!("no implicit conversion of {} into Hash", crate::builtins::kernel::class_name_for_err(c, a.arg(0).v(c)))) };
    // env_replace_i: each pair is set as it comes (an error keeps the ones before it), the rest deleted after
    let old = pairs();
    let mut want = vec![];
    let mut i = 0;
    while let Some((k, v)) = c.hash_entry_at(h, i) {
        i += 1;
        if k == UNDEF { continue; }
        let kb = name_arg(c, k, "name")?; let vb = name_arg(c, v, "value")?;
        set(c, &kb, Some(&vb))?;
        want.push(kb);
    }
    for (k, _) in old { if !want.contains(&k) { set(c, &k, None)?; } }
    Ok(a.recv().v(c))
});
// ENV.update / merge!: like ENV[k] = v per pair (nil deletes), the block resolves existing names.
cfa!(env_update, |c, a, b| {
    // slots: ENV, the Hash, the key, the value
    c.park(4, |c, p| {
        p.set(0, a.recv().v(c));
        for ai in 0..a.len() {
            let Some(h) = check_hash(c, a.arg(ai).v(c))? else { return type_err(c, format!("no implicit conversion of {} into Hash", crate::builtins::kernel::class_name_for_err(c, a.arg(ai).v(c)))) };
            p.set(1, h);
            let mut i = 0;
            while let Some((k, v)) = c.hash_entry_at(p.get(1), i) {
                i += 1;
                if k == UNDEF { continue; }
                p.set(2, k); p.set(3, v);
                let kb = name_arg(c, p.get(2), "name")?;
                if !b.is_null() { if let Some(old) = get(&kb) { let o = env_str(c, &old); let r = yield_block(c, b, &[p.get(2), o, p.get(3)])?; p.set(3, r); } }
                if p.get(3) == NIL { set(c, &kb, None)?; } else { let vb = name_arg(c, p.get(3), "value")?; set(c, &kb, Some(&vb))?; }
            }
        }
        Ok(p.get(0))
    })
});
cfa!(env_freeze, |c, _a, _b| { type_err(c, "cannot freeze ENV") });
cfa!(env_dup, |c, _a, _b| { type_err(c, "Cannot dup ENV, use ENV.to_h to get a copy of ENV as a hash") });
cfa!(env_clone, |c, a, _b| {
    // rb_get_freeze_opt first
    if let Some(h) = kw_arg(c, &a.vals(c)) { {
        let mut i = 0;
        while let Some((k, v)) = c.hash_entry_at(h, i) {
            i += 1;
            if k == UNDEF { continue; }
            if k != sym_value("freeze") { let d = crate::builtins::kernel::inspect_str(c, k)?; return arg_err(c, format!("unknown keyword: {}", d)); }
            if v != NIL && v != TRUE && v != FALSE { let n = crate::builtins::kernel::class_name_for_err(c, v); return arg_err(c, format!("unexpected value for freeze: {}", n)); }
        }
    } }
    type_err(c, "Cannot clone ENV, use ENV.to_h to get a copy of ENV as a hash")
});

pub fn init(c: &mut Ctx) {
    let env = new_object(c, c.vm().c_object.get());
    // parked: nothing refers to ENV before its constant is set
    c.park_low(1, |c, p| {
    p.set(0, env);
    let se = singleton_class(c, env);
    include_module(c, se, c.vm().m_enumerable.get());
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_singleton_cfunc(c, p.get(0), n, f, a);
cfa_pairs!(env_aref, env_fetch, env_aset, env_delete, env_key_p, env_value_p, env_key, env_keys, env_values, env_to_h, env_size, env_empty, env_inspect, env_to_s, env_each_pair, env_each_key, env_each_value, env_select, env_reject, env_select_bang, env_keep_if, env_reject_bang, env_delete_if, env_assoc, env_rassoc, env_invert, env_to_a, env_shift, env_replace, env_update, env_freeze, env_dup, env_clone);
    d(c, "[]", env_aref, 1); d(c, "fetch", env_fetch, -1); d(c, "[]=", env_aset, 2); d(c, "store", env_aset, 2); d(c, "delete", env_delete, 1);
    for n in ["key?", "has_key?", "include?", "member?"] { d(c, n, env_key_p, 1); }
    for n in ["value?", "has_value?"] { d(c, n, env_value_p, 1); }
    d(c, "key", env_key, 1); d(c, "keys", env_keys, 0); d(c, "values", env_values, 0); d(c, "to_h", env_to_h, 0); d(c, "to_hash", env_to_h, 0);
    d(c, "size", env_size, 0); d(c, "length", env_size, 0); d(c, "empty?", env_empty, 0); d(c, "clear", env_clear, 0); d(c, "inspect", env_inspect, 0); d(c, "to_s", env_to_s, 0);
    d(c, "each", env_each_pair, 0); d(c, "each_pair", env_each_pair, 0); d(c, "each_key", env_each_key, 0); d(c, "each_value", env_each_value, 0);
    d(c, "select", env_select, 0); d(c, "filter", env_select, 0); d(c, "reject", env_reject, 0);
    d(c, "select!", env_select_bang, 0); d(c, "filter!", env_select_bang, 0); d(c, "keep_if", env_keep_if, 0); d(c, "reject!", env_reject_bang, 0); d(c, "delete_if", env_delete_if, 0);
    d(c, "slice", env_slice, -1); d(c, "except", env_except, -1); d(c, "values_at", env_values_at, -1); d(c, "assoc", env_assoc, 1); d(c, "rassoc", env_rassoc, 1);
    d(c, "invert", env_invert, 0); d(c, "to_a", env_to_a, 0); d(c, "shift", env_shift, 0); d(c, "replace", env_replace, 1);
    d(c, "update", env_update, -1); d(c, "merge!", env_update, -1);
    d(c, "freeze", env_freeze, 0); d(c, "dup", env_dup, 0); d(c, "clone", env_clone, -1); d(c, "rehash", |_c, _s, _a, _b| Ok(NIL), 0);
    obj_set_flags(p.get(0), crate::object::FL_SHAREABLE);   // as CRuby's (Ractor.shareable?)
    const_set(c, c.vm().c_object.get(), intern(b"ENV"), p.get(0));
    });
}
