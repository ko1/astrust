// Struct (members are hidden ivars named by the member symbol; accessors are attr methods).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::args::Rooted;
use crate::array::*;
use crate::builtins::kernel::*;
use crate::hash::*;
use crate::string::*;
use crate::symbol::{intern, s, sym_bytes, sym_str};
use crate::value::*;
use crate::vm::*;
use crate::cfa;

fn members_of(c: &mut Ctx, k: Value) -> Value {
    let key = intern(b"__members__");
    let mut kk = k;
    while kk != NIL { if let Some(m) = const_get_at(c, kk, key) { return m; } kk = c.class(kk).superclass; }
    c.ary_new()
}
fn kw_init(c: &Ctx, k: Value) -> Value {
    let key = intern(b"__keyword_init__");
    let mut kk = k;
    while kk != NIL { if let Some(m) = const_get_at(c, kk, key) { return m; } kk = c.class(kk).superclass; }
    NIL
}
/// The member names: Symbols do not move, so they stay in a Vec across GC points.
fn member_syms(c: &mut Ctx, k: Value) -> Vec<Sym> { let m = members_of(c, k); c.ary(m).iter().map(|x| x.as_sym()).collect() }

cfa!(st_s_new, |c, a, blk| {
    let slf = a.recv();
    let mut names = vec![];
    let mut n_arg = a.len();
    // slot 0: keyword_init, slot 1: the name String (both held across the allocations below)
    c.park(2, |c, p| {
    if let Some(_h) = kw_arg(c, &a.vals(c)) {
        let hs = a.arg(a.len() - 1);
        n_arg = a.len() - 1;
        let mut unknown = vec![];
        let mut i = 0;
        while let Some((key, v)) = c.hash_entry_at(hs.v(c), i) {
            i += 1;
            if key == UNDEF { continue; }
            if key == sym_value("keyword_init") { p.set(0, v); } else { unknown.push(inspect_str(c, key)?); }
        }
        if !unknown.is_empty() { return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", "))); }
    }
    for i in 0..n_arg {
        let x = a.arg(i);
        if i == 0 && !x.v(c).is_sym() {
            if x.v(c) == NIL { continue; }
            let sv = expect_str(c, x.v(c))?;
            let b = c.str_bytes(sv);
            if b.is_empty() || !b[0].is_ascii_uppercase() && b[0] < 0x80 {
                let e = make_name_error(c, c.vm().c_name_error.get(), &format!("identifier {} needs to be constant", String::from_utf8_lossy(b)), NIL, slf.v(c))?;
                return Err(raise_exc(c, e));
            }
            p.set(1, sv);
            continue;
        }
        let n = if x.v(c).is_sym() { x.v(c).as_sym() } else if is_string(x.v(c)) { intern(c.str_bytes(x.v(c))) } else {
            let ins = inspect_str(c, x.v(c))?;
            return type_err(c, format!("{} is not a symbol nor a string", ins));
        };
        let nb = sym_bytes(n);
        if nb.ends_with(b"=") && !nb.ends_with(b"==") { return arg_err(c, format!("invalid struct member: {}", sym_str(n))); }
        if names.contains(&n) { return arg_err(c, format!("duplicate member: {}", sym_str(n))); }
        names.push(n);
    }
    let k = new_class(c, slf.v(c));
    let mem = c.ary_from_vec(names.iter().map(|n| Value::sym(*n)).collect());
    obj_set_flags(mem, FL_FROZEN);
    let kwinit = p.get(0);
    let consts = &mut c.class_mut(k).consts;
    consts.insert(intern(b"__members__"), mem);
    consts.insert(intern(b"__keyword_init__"), kwinit);
    for &n in &names {
        define_method_me(c, k, n, new_me(n, k, VISI_PUBLIC, MKind::AttrReader(n)));
        let w = intern(format!("{}=", sym_str(n)).as_bytes());
        define_method_me(c, k, w, new_me(w, k, VISI_PUBLIC, MKind::AttrWriter(n)));
    }
    let sk = singleton_class(c, k);
    define_cfunc(c, sk, "new", crate::builtins::object::c_new, -1);
    define_cfunc(c, sk, "[]", crate::builtins::object::c_new, -1);
    define_cfunc(c, sk, "members", |c, s2, _a, _b| { let m = members_of(c, s2.get()); Ok(c.ary_from_vec(c.ary(m).to_vec())) }, 0);
    if p.get(0).truthy() {
        define_cfunc(c, sk, "inspect", |c, s2, _a, _b| {
            let base = if c.class(s2.get()).name.is_some() { class_path(c, s2.get()) } else { let r = funcall(c, s2.get(), intern(b"to_s"), &[], std::ptr::null())?; String::from_utf8_lossy(c.str_bytes(r)).into_owned() };
            let v = kw_init(c, s2.get());
            Ok(c.str_new(format!("{}(keyword_init: {})", base, if v.truthy() { "true" } else { "false" }).as_bytes()))
        }, 0);
    }
    define_cfunc(c, sk, "keyword_init?", |c, s2, _a, _b| { let v = kw_init(c, s2.get()); Ok(if v == NIL { NIL } else { Value::bool(v.truthy()) }) }, 0);
    if p.get(1) != NIL {
        let n = intern(c.str_bytes(p.get(1)));
        // new_struct: rb_warn and remove_const before the new one
        if c.class(slf.v(c)).consts.contains_key(&n) && c.vm().verbose.get() != NIL {
            let at = source_location(c).map_or(String::new(), |(f, l)| format!("{}:{}: ", f, l));
            let m = format!("{}warning: redefining constant {}::{}\n", at, class_path(c, slf.v(c)), sym_str(n));
            crate::builtins::kernel::warning_write(c, m.as_bytes())?;
        }
        const_set(c, slf.v(c), n, k);
    }
    // rb_class_inherited runs once members and accessors exist, before the block
    crate::builtins::object::call_inherited(c, slf.v(c), k)?;
    if !blk.is_null() { yield_with_self(c, blk, &[k], k, k)?; }
    Ok(k)
    })
});
/// A non-Symbol key of a keyword Struct.new: a String names a member, anything else is a member index (rb_struct_pos).
/// Returns (the member, "") or (a placeholder, the text of an out-of-range index).
fn kw_key_slot(c: &mut Ctx, key: Value, names: &[Sym]) -> Result<(Sym, String), Esc> {
    if is_string(key) { return Ok((crate::builtins::object::to_sym_arg(c, key)?, String::new())); }
    let i = crate::builtins::numeric_methods::num_to_long(c, key)?;
    let len = names.len() as i64;
    let j = if i < 0 { i + len } else { i };
    if (0..len).contains(&j) { Ok((names[j as usize], String::new())) } else { Ok((intern(b""), i.to_string())) }
}
cfa!(st_initialize, |c, a, _b| {
    let slf = a.recv();
    let k = real_class_of(c, slf.v(c));
    let names = member_syms(c, k);
    let n = names.len();
    let kw = kw_init(c, k);
    let (kwt, kwn) = (kw.truthy(), kw == NIL);
    for &m in &names { ivar_set_raw(c, slf.v(c), m, NIL); }
    if (kwt || (kwn && a.len() == 1 && kw_arg(c, &a.vals(c)).is_some())) && !a.is_empty() {
        if a.len() > 1 || !is_hash(a.arg(0).v(c)) { return argc_err(c, a.len(), 0, 0); }
        let mut unknown = vec![];
        let mut i = 0;
        // by slot: to_sym_arg may run Ruby code
        while let Some((key, v)) = c.hash_entry_at(a.arg(0).v(c), i) {
            i += 1;
            if key == UNDEF { continue; }
            let (ks, nm, v) = if key.is_sym() { (key.as_sym(), String::new(), v) } else { c.park(1, |c, p| { p.set(0, v); let (ks, nm) = kw_key_slot(c, key, &names)?; Ok((ks, nm, p.get(0))) })? };
            if !nm.is_empty() { unknown.push(nm); continue; }
            if !names.contains(&ks) { unknown.push(sym_str(ks).to_string()); continue; }
            ivar_set_raw(c, slf.v(c), ks, v);
        }
        if !unknown.is_empty() { return arg_err(c, format!("unknown keywords: {}", unknown.join(", "))); }
        return Ok(NIL);
    }
    if a.len() > n { return arg_err(c, "struct size differs"); }
    for i in 0..a.len() { ivar_set_raw(c, slf.v(c), names[i], a.arg(i).v(c)); }
    Ok(NIL)
});
cfa!(st_to_a, |c, a, _b| {
    let names = member_syms(c, real_class_of(c, a.recv().v(c)));
    Ok(c.ary_from_vec(names.iter().map(|&n| ivar_get(c, a.recv().v(c), n)).collect()))
});
cfa!(st_to_h, |c, a, blk| {
    let slf = a.recv();
    let names = member_syms(c, real_class_of(c, slf.v(c)));
    // slot 0: the Hash, slot 1: the block's result
    c.park(2, |c, p| {
    p.set(0, c.hash_new());
    for n in names {
        let k = Value::sym(n); let v = ivar_get(c, slf.v(c), n);
        if blk.is_null() { hash_set(c, p.get(0), k, v)?; } else {
            p.set(1, yield_block(c, blk, &[k, v])?);
            let Some(pa) = check_array(c, p.get(1))? else { return type_err(c, format!("wrong element type {} (expected array)", class_name_for_err(c, p.get(1)))); };
            if c.ary_len(pa) != 2 { return arg_err(c, format!("element has wrong array length (expected 2, was {})", c.ary_len(pa))); }
            let (k2, v2) = (c.ary_get(pa, 0), c.ary_get(pa, 1));
            hash_aset(c, p.get(0), k2, v2)?;
        }
    }
    Ok(p.get(0))
    })
});
fn idx_of(c: &mut Ctx, slf: impl Rooted, k: impl Rooted) -> Result<Sym, Esc> {
    let names = member_syms(c, real_class_of(c, slf.v(c)));
    if k.v(c).is_sym() || is_string(k.v(c)) {
        let n = if k.v(c).is_sym() { k.v(c).as_sym() } else { intern(c.str_bytes(k.v(c))) };
        if !names.contains(&n) {
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("no member '{}' in struct", sym_str(n)), k.v(c), slf.v(c))?;
            return Err(raise_exc(c, e));
        }
        return Ok(n);
    }
    let i = crate::builtins::numeric_methods::num_to_long(c, k.v(c))?;
    let len = names.len() as i64;
    let j = if i < 0 { i + len } else { i };
    if j < 0 || j >= len {
        return bad_offset(c, i, len);
    }
    Ok(names[j as usize])
}
/// struct.c: the offset is reported through LONG2FIX (wraps at 2**62) and FIX2INT (int range)
#[cold]
fn bad_offset(c: &mut Ctx, i: i64, len: i64) -> Result<Sym, Esc> {
    let f = (i << 1) >> 1;
    if f != f as i32 as i64 { return err(c, c.vm().c_range_error.get(), format!("integer {} too {} to convert to 'int'", f, if f < 0 { "small" } else { "big" })); }
    let msg = if f < 0 { format!("offset {} too small for struct(size:{})", f, len) } else { format!("offset {} too large for struct(size:{})", f, len) };
    err(c, c.vm().c_index_error.get(), msg)
}
cfa!(st_aref, |c, a, _b| { let n = idx_of(c, a.recv(), a.arg(0))?; Ok(ivar_get(c, a.recv().v(c), n)) });
cfa!(st_aset, |c, a, _b| { let n = idx_of(c, a.recv(), a.arg(0))?; check_frozen(c, a.recv().v(c))?; ivar_set_raw(c, a.recv().v(c), n, a.arg(1).v(c)); Ok(a.arg(1).v(c)) });
fn st_cmp_members(c: &mut Ctx, slf: impl Rooted, o: impl Rooted, eql: bool) -> RV {
    if slf.v(c) == o.v(c) { return Ok(TRUE); }
    if !o.v(c).is_heap() || real_class_of(c, o.v(c)) != real_class_of(c, slf.v(c)) { return Ok(FALSE); }
    // rb_exec_recursive_paired: a pair met again compares equal
    let tag = intern(if eql { b"__struct_eql" } else { b"__struct_eq" });
    if !crate::legacy::recursion_enter_paired(slf.v(c), o.v(c), tag) { return Ok(TRUE); }
    let names = member_syms(c, real_class_of(c, slf.v(c)));
    let r: Result<bool, Esc> = (|| {
        for &n in &names {
            let (x, y) = (ivar_get(c, slf.v(c), n), ivar_get(c, o.v(c), n));
            let same = if eql { crate::hash::key_eql(c, x, y)? } else { crate::builtins::array_methods::rb_eq(c, x, y)? };
            if !same { return Ok(false); }
        }
        Ok(true)
    })();
    crate::legacy::recursion_leave_paired(slf.v(c), o.v(c), tag);
    Ok(Value::bool(r?))
}
cfa!(st_eq, |c, a, _b| st_cmp_members(c, a.recv(), a.arg(0), false));
cfa!(st_eql, |c, a, _b| st_cmp_members(c, a.recv(), a.arg(0), true));
cfa!(st_hash, |c, a, _b| {
    let slf = a.recv();
    // the class's bits as a number (not a root read; braces keep heap_audit's `let` lint off it)
    let seed = { real_class_of(c, slf.v(c)).raw() };
    // a recursion inside is cut by the member's rb_hash (hash_of_obj), as for Array#hash
    let h = c.park(1, |c, p| {
        p.set(0, st_to_a::call(c, slf.v(c), &[], Blk::NONE)?);
        let mut h = seed;
        let mut i = 0;
        while i < c.ary_len(p.get(0)) { let x = c.ary_get(p.get(0), i); h = crate::astrust::hash_merge(h, crate::hash::ruby_hash(c, x)?); i += 1; }
        Ok(h)
    })?;
    Ok(Value::fix((h >> 2) as i64))
});
cfa!(st_members, |c, a, _b| { let m = members_of(c, real_class_of(c, a.recv().v(c))); Ok(c.ary_from_vec(c.ary(m).to_vec())) });
// rb_struct_select
cfa!(st_select, |c, a, blk| {
    a.check_argc(c, 0, 0)?;
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, a.recv().v(c), intern(b"select"), &[]); }
    // slot 0: the member values, slot 1: the result
    c.park(2, |c, p| {
    p.set(0, st_to_a::call(c, a.recv().v(c), &[], Blk::NONE)?);
    p.set(1, c.ary_new());
    let mut i = 0;
    while let Some(&x) = c.ary(p.get(0)).get(i) {
        if yield1(c, blk, x)?.truthy() { let x = c.ary_get(p.get(0), i); c.ary_push(p.get(1), x); }
        i += 1;
    }
    Ok(p.get(1))
    })
});
cfa!(st_each, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, a.recv().v(c), s::each, &[]); }
    c.park(1, |c, p| {
    p.set(0, st_to_a::call(c, a.recv().v(c), &[], Blk::NONE)?);
    let mut i = 0;
    while let Some(&x) = c.ary(p.get(0)).get(i) { yield1(c, blk, x)?; i += 1; }
    Ok(a.recv().v(c))
    })
});
cfa!(st_each_pair, |c, a, blk| {
    if blk.is_null() { return crate::builtins::enumerator::enum_for_sized(c, a.recv().v(c), s::each_pair, &[]); }
    let names = member_syms(c, real_class_of(c, a.recv().v(c)));
    for n in names { let k = Value::sym(n); let p = c.ary_new_from(&[k, ivar_get(c, a.recv().v(c), n)]); yield1(c, blk, p)?; }
    Ok(a.recv().v(c))
});
cfa!(st_inspect, |c, a, _b| {
    let slf = a.recv();
    let k = real_class_of(c, slf.v(c));
    let names = member_syms(c, k);
    // rb_str_buf_new2("#<struct ") + appends: the encodings follow the parts; the result parked (the parts' inspects collect)
    c.park(1, |c, p| {
    p.set(0, c.str_new_enc(b"#<struct ", crate::object::ENC_BINARY));
    let lit = |c: &mut Ctx, b: &[u8]| c.rstring_mut(p.get(0)).b.extend_from_slice(b);
    // rb_struct_inspect: the class path unless anonymous (or under an anonymous module)
    let named = c.class(k).name.is_some() && !class_path(c, k).starts_with('#');
    if named { let pa = class_path(c, k); let ps = c.str_new_enc(pa.as_bytes(), if pa.is_ascii() { crate::object::ENC_ASCII } else { crate::object::ENC_UTF8 }); crate::string::str_append_str(c, p.get(0), ps)?; }
    if !rec_enter(c, slf.v(c), s::inspect)? { lit(c, b":...>"); return Ok(p.get(0)); }
    if named { lit(c, b" "); }
    let r = (|| -> Result<(), Esc> {
        for (i, &n) in names.iter().enumerate() {
            if i > 0 { lit(c, b", "); }
            let mv = Value::sym(n);
            let nb = sym_bytes(n);
            // rb_is_local_id || rb_is_const_id: the bare name, else the Symbol's inspect
            let word = |x: u8| x.is_ascii_alphanumeric() || x == b'_' || x >= 0x80;
            let ns = if nb.first().is_some_and(|&x| !x.is_ascii_digit() && word(x)) && nb.iter().all(|&x| word(x)) { crate::builtins::symbol_methods::sym_str_v(c, mv) } else { inspect_value(c, mv)? };
            crate::string::str_append_str(c, p.get(0), ns)?;
            lit(c, b"=");
            let vs = inspect_value(c, ivar_get(c, slf.v(c), n))?;
            crate::string::str_append_str(c, p.get(0), vs)?;
        }
        Ok(())
    })();
    rec_leave(c, slf.v(c), s::inspect);
    r?;
    lit(c, b">");
    Ok(p.get(0))
    })
});
cfa!(st_size, |c, a, _b| { let m = members_of(c, real_class_of(c, a.recv().v(c))); Ok(Value::fix(c.ary_len(m) as i64)) });
cfa!(st_dig, |c, a, _b| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    let (slf, a0) = (a.recv(), a.arg(0));
    let names = member_syms(c, real_class_of(c, slf.v(c)));
    let v = if a0.v(c).is_sym() || is_string(a0.v(c)) {
        let n = if a0.v(c).is_sym() { a0.v(c).as_sym() } else { intern(c.str_bytes(a0.v(c))) };
        if !names.contains(&n) { NIL } else { ivar_get(c, slf.v(c), n) }
    } else {
        let i = crate::builtins::numeric_methods::num_to_long(c, a0.v(c))?;
        let len = names.len() as i64;
        let j = if i < 0 { i + len } else { i };
        if j < 0 || j >= len { NIL } else { ivar_get(c, slf.v(c), names[j as usize]) }
    };
    if a.len() == 1 || v == NIL { return Ok(v); }
    c.park(1, |c, p| {
    p.set(0, v);
    if !respond_to(c, p.get(0), intern(b"dig"), true) { return type_err(c, format!("{} does not have #dig method", { let k = real_class_of(c, p.get(0)); class_path(c, k) })); }
    funcall(c, p.get(0), intern(b"dig"), &a.from(1).vals(c), std::ptr::null())
    })
});
#[cold]
fn values_at_too_big(c: &mut Ctx, n: i64) -> Result<Value, Esc> {
    err(c, c.vm().c_index_error.get(), format!("index {} too big", n))
}
cfa!(st_values_at, |c, a, b| {
    c.park(1, |c, p| {
    p.set(0, st_to_a::call(c, a.recv().v(c), &[], b)?);
    let len = c.ary_len(p.get(0)) as i64;
    for i in 0..a.len() {
        let x = a.arg(i);
        if is_range(x.v(c)) {
            // the too-big message names the range's last index (not the result's length as Array's does)
            let Some((beg, rl)) = crate::range::range_beg_len(c, x.v(c), len, 1)? else { continue };
            let last = beg.saturating_add(rl).saturating_sub(1);
            if rl > 0 && last >= i64::MAX / 8 { return values_at_too_big(c, last); }
            continue;
        }
        let n = crate::builtins::numeric_methods::num_to_long(c, x.v(c))?;
        if n < -len || n >= len { return bad_offset(c, n, len).map(|_| NIL); }
    }
    crate::builtins::array_methods::a_values_at::call(c, p.get(0), &a.vals(c), b)
    })
});
cfa!(st_deconstruct_keys, |c, a, _b| {
    let (slf, a0) = (a.recv(), a.arg(0));
    c.park(1, |c, p| {
    p.set(0, c.hash_new());
    let names = member_syms(c, real_class_of(c, slf.v(c)));
    if a0.v(c) == NIL {
        for &n in &names { let k = Value::sym(n); let v = ivar_get(c, slf.v(c), n); hash_set(c, p.get(0), k, v)?; }
        return Ok(p.get(0));
    }
    if !is_array(a0.v(c)) { return type_err(c, format!("wrong argument type {} (expected Array or nil)", class_name_for_err(c, a0.v(c)))); }
    let len = names.len() as i64;
    if c.ary_len(a0.v(c)) as i64 > len { return Ok(p.get(0)); }
    let mut i = 0;
    while i < c.ary_len(a0.v(c)) {
        let k = c.ary_get(a0.v(c), i);
        let n = if k.is_sym() || is_string(k) {
            let n = if k.is_sym() { k.as_sym() } else { intern(c.str_bytes(k)) };
            if !names.contains(&n) { break; }
            n
        } else {
            // NUM2LEN: anything else through to_int
            let j = crate::builtins::numeric_methods::num_to_long(c, k)?;
            let j = if j < 0 { j + len } else { j };
            if j < 0 || j >= len { break; }
            names[j as usize]
        };
        let v = ivar_get(c, slf.v(c), n);
        let k = c.ary_get(a0.v(c), i);
        hash_aset(c, p.get(0), k, v)?;
        i += 1;
    }
    Ok(p.get(0))
    })
});
cfa!(st_init_copy, |c, a, _b| {
    // the source's ivars by name: a Vec of values would not survive ivar_set_raw
    let names: Vec<Sym> = ivar_list(c, a.arg(0).v(c)).iter().map(|e| e.0).collect();
    for n in names { let v = ivar_get(c, a.arg(0).v(c), n); ivar_set_raw(c, a.recv().v(c), n, v); }
    Ok(a.recv().v(c))
});

/// Defines Struct (under `object`, including `enumerable`) and returns it.
pub fn init(c: &mut Ctx, object: Value, _enumerable: Value) -> Value {
    let st = define_class(c, "Struct", object);
    let vmr = c.vm();
    include_module(c, st, vmr.m_enumerable.get());   // the module again: define_class may have moved the argument
    define_singleton_cfunc(c, st, "new", st_s_new, -1);
    define_private_cfunc(c, st, "initialize", st_initialize, -1);
    define_private_cfunc(c, st, "initialize_copy", st_init_copy, 1);
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, st, n, f, a);
    d(c, "select", st_select, -1); d(c, "filter", st_select, -1);
    d(c, "to_a", st_to_a, 0); d(c, "deconstruct", st_to_a, 0); d(c, "values", st_to_a, 0); d(c, "to_h", st_to_h, 0); d(c, "[]", st_aref, 1); d(c, "[]=", st_aset, 2);
    d(c, "==", st_eq, 1); d(c, "eql?", st_eql, 1); d(c, "hash", st_hash, 0); d(c, "members", st_members, 0); d(c, "each", st_each, 0); d(c, "each_pair", st_each_pair, 0);
    d(c, "inspect", st_inspect, 0); crate::builtins::object::alias_builtin(c, st, "to_s", "inspect"); d(c, "size", st_size, 0); d(c, "length", st_size, 0); d(c, "dig", st_dig, -1);
    d(c, "values_at", st_values_at, -1); d(c, "deconstruct_keys", st_deconstruct_keys, 1);
    st
}
