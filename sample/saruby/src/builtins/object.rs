// BasicObject / Object (Kernel instance methods) / Module / Class.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::{is_heap_float, obj_clear_flags, obj_flags, obj_klass, obj_set_flags, obj_set_klass};
use crate::array::*;
use crate::builtins::kernel::*;
use crate::hash::*;
use crate::string::*;
use crate::symbol::{intern, s, sym_bytes, sym_str};
use crate::value::*;
use crate::vm::*;
use crate::args::Rooted;
use crate::cfa;

fn str_sym_checked(c: &mut Ctx, s: Value) -> Result<Sym, Esc> {
    if c.str_enc(s) == crate::object::ENC_UTF8 { return crate::builtins::string_methods::utf8_to_sym(c, s).map(|v| v.as_sym()); }
    Ok(c.str_to_sym(s).as_sym())
}
pub fn to_sym_arg(c: &mut Ctx, v: Value) -> Result<Sym, Esc> {
    if v.is_sym() { return Ok(v.as_sym()); }
    if is_string(v) { return str_sym_checked(c, v); }
    if v.is_heap() && respond_to(c, v, s::to_str, true) { let s2 = expect_str(c, v)?; return str_sym_checked(c, s2); }
    let ins = inspect_str(c, v)?;
    type_err(c, format!("{} is not a symbol nor a string", ins))
}

// ---- BasicObject --------------------------------------------------------------------

cfa!(bo_initialize, |_c, _a, _b| { Ok(NIL) });
// BasicObject#== entry (function pointers are not reliably unique, so identify it by entry).
cfa!(bo_eq, |c, a, _b| Ok(Value::bool(a.recv().v(c) == a.arg(0).v(c))));
cfa!(bo_not, |c, a, _b| Ok(Value::bool(a.recv().v(c).falsy())));
cfa!(bo_neq, |c, a, _b| {
    let r = funcall(c, a.recv().v(c), crate::symbol::s::eq, &[a.arg(0).v(c)], std::ptr::null())?;
    Ok(Value::bool(r.falsy()))
});
cfa!(bo_id, |c, _a, _b| { Ok(c.int_from_i128(object_id(_a.recv().v(c)) as i128)) });
cfa!(bo_send, |c, a, b| {
    if a.is_empty() { return arg_err(c, "no method name given"); }
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    let kw = kw_arg(c, &a.vals(c)).is_some();
    if c.refinements_on() {
        if let Some(r) = funcall_refined(c, std::ptr::null(), a.recv().v(c), mid, &a.from(1).vals(c), b, CF_FCALL | if kw { CF_KW } else { 0 }) { return r; }
    }
    funcall_kw(c, a.recv().v(c), mid, &a.from(1).vals(c), b, kw)
});
cfa!(k_public_send, |c, a, b| {
    if a.is_empty() { return arg_err(c, "no method name given"); }
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    let kw = kw_arg(c, &a.vals(c)).is_some();
    if c.refinements_on() {
        if let Some(r) = funcall_refined(c, std::ptr::null(), a.recv().v(c), mid, &a.from(1).vals(c), b, CF_PUBLIC_SEND | if kw { CF_KW } else { 0 }) { return r; }
    }
    funcall_flags(c, a.recv().v(c), mid, &a.from(1).vals(c), b, CF_PUBLIC_SEND | if kw { CF_KW } else { 0 })
});
cfa!(bo_instance_eval, |c, a, b| {
    if b.is_null() {
        if a.is_empty() || a.len() > 3 { return argc_err(c, a.len(), 1, 3); }
        let src = expect_str(c, a.arg(0).v(c))?;
        // copied before eval_file_line allocates (src may be a #to_str result)
        let (bytes, enc) = (c.str_bytes(src).to_vec(), c.str_enc(src));
        let (f, l) = (a.get(1).map(|x| x.v(c)), a.get(2).map(|x| x.v(c)));
        let (file, line) = crate::builtins::binding::eval_file_line(c, f, l)?;
        return crate::builtins::binding::eval_with_self(c, a.recv().v(c), &bytes, enc, file, line);
    }
    if !a.is_empty() { return argc_err(c, a.len(), 0, 0); }
    let dc = crate::rt::eval_definee(c, a.recv().v(c));
    yield_with_self(c, b, &[a.recv().v(c)], a.recv().v(c), dc)
});
cfa!(bo_instance_exec, |c, a, b| {
    if b.is_null() { return err(c, c.vm().c_local_jump_error.get(), "no block given (yield)"); }
    let dc = crate::rt::eval_definee(c, a.recv().v(c));
    let kw = kw_given(c);
    yield_with_self_kw(c, b, &a.vals(c), a.recv().v(c), dc, kw)
});
cfa!(bo_method_missing, |c, a, _b| {
    if a.is_empty() { return arg_err(c, "no method name given"); }
    if !a.arg(0).v(c).is_sym() { return arg_err(c, format!("method name must be a Symbol but {} is given", class_name_for_err(c, a.arg(0).v(c)))); }
    let (visi, fcall) = crate::vm::mm_reason_take();
    if let Some(v) = visi { return crate::vm::visibility_raise(c, v, a.arg(0).v(c).as_sym(), a.recv().v(c)); }
    no_method_error_args(c, a.recv().v(c), a.arg(0).v(c).as_sym(), if fcall { CF_FCALL } else { 0 }, &a.from(1).vals(c))
});
cfa!(bo_singleton_method_added, |_c, _a, _b| { Ok(NIL) });

// ---- Kernel instance methods ---------------------------------------------------------------

cfa!(k_class, |c, _a, _b| { Ok(real_class_of(c, _a.recv().v(c))) });
// slots entry: unchill may warn (a GC point), so the receiver is re-read from its root (stale-Value writer: the by-value `slf`)
cfa!(k_singleton_class, |c, a, _b| {
    let slf = a.recv().read(c);
    if slf.v().is_fixnum() || slf.v().is_sym() || slf.v().is_flonum() || is_bignum(slf.v()) || is_heap_float(slf.v()) || crate::rt::is_fstring(c, slf.v()) { return type_err(c, "can't define singleton"); }
    if slf.v().is_heap() && obj_flags(slf.v()) & FL_CHILLED_ANY != 0 { crate::vm::unchill(c, slf.v())?; }
    Ok(singleton_class_exposed(c, a.recv().v(c)))
});
cfa!(k_frozen, |c, a, _b| Ok(Value::bool(is_frozen(a.recv().v(c)))));
cfa!(k_freeze, |c, _a, _b| {
    if _a.recv().v(c).is_heap() {
        obj_set_flags(_a.recv().v(c), FL_FROZEN); obj_clear_flags(_a.recv().v(c), FL_CHILLED_ANY);
        // rb_freeze_singleton_class (not on to a metaclass's metaclass)
        let k = crate::heap::obj_klass(_a.recv().v(c));
        if c.class(k).is_singleton && c.class(k).attached == _a.recv().v(c) && !(is_class_or_module(_a.recv().v(c)) && c.class(_a.recv().v(c)).is_singleton) { obj_set_flags(k, FL_FROZEN); }
        // a Set is one object in CRuby: its table (prelude's hidden __h) freezes with it
        if crate::object::is_object(_a.recv().v(c)) {
            let h = ivar_get(c, _a.recv().v(c), intern(b"__h"));
            if is_hash(h) && const_get_at(c, c.vm().c_object.get(), intern(b"Set")).is_some_and(|k| is_kind_of(c, _a.recv().v(c), k)) { obj_set_flags(h, FL_FROZEN); }
        }
    }
    Ok(_a.recv().v(c))
});
cfa!(k_nil_p, |c, a, _b| Ok(Value::bool(a.recv().v(c) == NIL)));
cfa!(k_eqq, |c, a, _b| {
    if a.recv().v(c) == a.arg(0).v(c) { return Ok(TRUE); }
    let r = funcall(c, a.recv().v(c), s::eq, &[a.arg(0).v(c)], std::ptr::null())?;
    Ok(Value::bool(r.truthy()))
});
cfa!(k_match, |_c, _a, _b| { Ok(NIL) });
cfa!(k_nmatch, |c, a, _b| {
    let r = funcall(c, a.recv().v(c), s::match_op, &[a.arg(0).v(c)], std::ptr::null())?;
    Ok(Value::bool(r.falsy()))
});
cfa!(k_cmp, |c, a, _b| {
    if a.recv().v(c) == a.arg(0).v(c) { return Ok(Value::fix(0)); }
    let r = funcall(c, a.recv().v(c), s::eq, &[a.arg(0).v(c)], std::ptr::null())?;
    Ok(if r.truthy() { Value::fix(0) } else { NIL })
});
cfa!(k_eql, |c, a, _b| Ok(Value::bool(a.recv().v(c) == a.arg(0).v(c))));
cfa!(k_to_s, |c, _a, _b| {
    if _a.recv().v(c) == c.vm().main_obj.get() { return Ok(c.str_new(b"main")); }
    Ok(str_new_rb(c, &any_to_s_str(c, _a.recv().v(c))))
});
// Kernel#instance_variables_to_inspect (private): nil = every ivar
cfa!(k_ivars_to_inspect, |_c, _a, _b| Ok(NIL));
cfa!(k_inspect, |c, _a, _b| {
    if _a.recv().v(c) == c.vm().main_obj.get() { return Ok(c.str_new(b"main")); }
    let is_ivar = |n: &Sym| sym_bytes(*n).first() == Some(&b'@');
    // 4.0: a (private) #instance_variables_to_inspect picks the ivars (shown in the object's order, as CRuby)
    let mut want: Option<Vec<Sym>> = None;
    let vti = intern(b"instance_variables_to_inspect");
    if ivar_list(c, _a.recv().v(c)).iter().any(|(n, _)| is_ivar(n)) {
        // rb_check_funcall: an own respond_to? is asked (false: all ivars)
        let r = crate::string::check_funcall(c, _a.recv().v(c), vti)?.unwrap_or(NIL);
        if r != NIL {
            if !crate::array::is_array(r) { return type_err(c, format!("Expected #instance_variables_to_inspect to return an Array or nil, but it returned {}", class_name_for_err(c, r))); }
            want = Some(c.ary(r).iter().filter(|n| n.is_sym()).map(|n| n.as_sym()).collect());
        }
    }
    let names: Vec<Sym> = ivar_list(c, _a.recv().v(c)).into_iter().filter(|(n, _)| is_ivar(n) && want.as_ref().is_none_or(|w| w.contains(n))).map(|(n, _)| n).collect();
    let k = real_class_of(c, _a.recv().v(c));
    if names.is_empty() { return Ok(str_new_rb(c, &format!("#<{}:{:#018x}>", class_path(c, k), crate::vm::inspect_addr(_a.recv().v(c))))); }
    if !rec_enter(c, _a.recv().v(c), s::inspect)? { return Ok(str_new_rb(c, &format!("#<{}:{:#018x} ...>", class_path(c, k), crate::vm::inspect_addr(_a.recv().v(c))))); }
    let head = format!("#<{}:{:#018x}", class_path(c, k), crate::vm::inspect_addr(_a.recv().v(c)));
    // the values as they are before the first #inspect (rb_ivar_foreach), in a parked Array: one an earlier
    // #inspect replaces was held only by a Vec copy, and freed under stress
    let vals: Vec<Value> = ivar_list(c, _a.recv().v(c)).into_iter().filter(|(n, _)| names.contains(n)).map(|(_, v)| v).collect();
    // slot 0: the values, 1: the result (appended with encoding negotiation, as rb_str_buf_append), 2: the piece being appended
    let r = c.park(3, |c, q| {
        let a = c.ary_from_vec(vals);
        q.set(0, a);
        let h = str_new_rb(c, &head);
        q.set(1, h);
        for (i, n) in names.iter().enumerate() {
            let sep = c.str_new_enc(if i == 0 { b" " } else { b", " }, ENC_ASCII);
            q.set(2, sep);
            crate::string::str_append_str(c, q.get(1), q.get(2))?;
            ivar_inspect_name(c, &q, *n)?;
            let eq = c.str_new_enc(b"=", ENC_ASCII);
            q.set(2, eq);
            crate::string::str_append_str(c, q.get(1), q.get(2))?;
            let v = c.ary_get(q.get(0), i);
            let r = inspect_value(c, v)?;
            q.set(2, r);
            crate::string::str_append_str(c, q.get(1), q.get(2))?;
        }
        let gt = c.str_new_enc(b">", ENC_ASCII);
        q.set(2, gt);
        crate::string::str_append_str(c, q.get(1), q.get(2))?;
        Ok(q.get(1))
    });
    rec_leave(c, _a.recv().v(c), s::inspect);
    r
});
/// Append an ivar name to the Kernel#inspect result in slot 1; one the result cannot take is transcoded into the result's encoding.
fn ivar_inspect_name(c: &mut Ctx, q: &crate::gc::Park<'_>, n: Sym) -> Result<(), Esc> {
    let ne = crate::builtins::symbol_methods::sym_encoding(n);
    let nv = c.str_new_enc(sym_bytes(n), ne);
    q.set(2, nv);
    if crate::builtins::encoding::compatible(c, q.get(1), q.get(2)).is_none() {
        let ae = c.str_enc(q.get(1));
        let bytes = crate::builtins::encoding::transcode(c, sym_bytes(n), ne, ae, &crate::builtins::encoding::TcOpts::default())?;
        let t = c.str_new_enc(&bytes, ae);
        q.set(2, t);
    }
    crate::string::str_append_str(c, q.get(1), q.get(2))
}
cfa!(k_is_a, |c, a, _b| {
    if !is_class_or_module(a.arg(0).v(c)) { return type_err(c, "class or module required"); }
    Ok(Value::bool(is_kind_of(c, a.recv().v(c), a.arg(0).v(c))))
});
cfa!(k_instance_of, |c, a, _b| {
    if !is_class_or_module(a.arg(0).v(c)) { return type_err(c, "class or module required"); }
    Ok(Value::bool(real_class_of(c, a.recv().v(c)) == a.arg(0).v(c)))
});
cfa!(k_respond_to, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    let priv_ = a.len() > 1 && a.arg(1).v(c).truthy();
    if respond_to(c, a.recv().v(c), mid, priv_) { return Ok(TRUE); }
    if c.refinements_on() {
        let me = lookup_method_refined(c, cur_cref(c), class_of(a.recv().v(c)), mid);
        if !me.is_null() && (priv_ || me_visi(c, me) == VISI_PUBLIC) { return Ok(TRUE); }
    }
    let rm = lookup_method(c, class_of(a.recv().v(c)), s::respond_to_missing_p);
    if !rm.is_null() {
        let r = funcall(c, a.recv().v(c), s::respond_to_missing_p, &[Value::sym(mid), Value::bool(priv_)], std::ptr::null())?;
        return Ok(Value::bool(r.truthy()));
    }
    Ok(FALSE)
});
cfa!(k_respond_to_missing, |_c, _a, _b| { Ok(FALSE) });
cfa!(k_ivar_get, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    check_ivar_name(c, n, a.recv().v(c), a.arg(0).v(c))?;
    let v = ivar_get(c, a.recv().v(c), n);
    if crate::builtins::ractor::multi() { crate::builtins::ractor::class_ivar_get_check(c, a.recv().v(c), n, v)?; }
    Ok(v)
});
fn check_ivar_name(c: &mut Ctx, n: Sym, slf: Value, orig: Value) -> Result<(), Esc> {
    let b = sym_bytes(n);
    if b.len() < 2 || b[0] != b'@' || b[1] == b'@' || b[1].is_ascii_digit() {
        let e = make_name_error(c, c.vm().c_name_error.get(), &format!("'{}' is not allowed as an instance variable name", sym_str(n)), orig, slf)?;
        return Err(raise_exc(c, e));
    }
    Ok(())
}
cfa!(k_ivar_set, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    check_ivar_name(c, n, a.recv().v(c), a.arg(0).v(c))?;
    if crate::builtins::ractor::multi() { crate::builtins::ractor::class_ivar_set_check(c, a.recv().v(c), n)?; }
    ivar_set(c, a.recv().v(c), n, a.arg(1).v(c))
});
cfa!(k_ivar_defined, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    check_ivar_name(c, n, a.recv().v(c), a.arg(0).v(c))?;
    Ok(Value::bool(ivar_defined(c, a.recv().v(c), n)))
});
cfa!(k_ivars, |c, _a, _b| {
    // the names first: the Array is allocated after the object was read
    let names: Vec<Value> = ivar_list(c, _a.recv().v(c)).into_iter().filter(|(n, _)| sym_bytes(*n).first() == Some(&b'@')).map(|(n, _)| Value::sym(n)).collect();
    Ok(c.ary_from_vec(names))
});
cfa!(k_remove_ivar, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    let nb = sym_bytes(n);
    if !(nb.len() > 1 && nb[0] == b'@' && nb[1] != b'@' && !nb[1].is_ascii_digit() && nb[1..].iter().all(|x| x.is_ascii_alphanumeric() || *x == b'_' || *x >= 0x80)) {
        let e = make_name_error(c, c.vm().c_name_error.get(), &format!("'{}' is not allowed as an instance variable name", sym_str(n)), Value::sym(n), a.recv().v(c))?;
        return Err(raise_exc(c, e));
    }
    if !a.recv().v(c).is_heap() || is_frozen(a.recv().v(c)) { return Err(raise_frozen(c, a.recv().v(c))); }
    match ivar_remove(c, a.recv().v(c), n) {
        Some(v) => Ok(v),
        None => {
            let ins = inspect_str(c, a.recv().v(c))?;
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("instance variable {} not defined for {}", sym_str(n), ins), Value::sym(n), a.recv().v(c))?;
            Err(raise_exc(c, e))
        }
    }
});
cfa!(k_tap, |c, _a, b| { yield1(c, b, _a.recv().v(c))?; Ok(_a.recv().v(c)) });
cfa!(k_then, |c, _a, b| {
    if b.is_null() { return crate::builtins::enumerator::enum_for(c, _a.recv().v(c), intern(b"then"), &[], Value::fix(1)); }
    yield1(c, b, _a.recv().v(c))
});
cfa!(k_itself, |c, a, _b| Ok(a.recv().v(c)));

pub fn obj_dup(c: &mut Ctx, slf: Value, clone: bool, freeze: Option<bool>) -> RV {
    if !slf.is_heap() { return Ok(slf); }
    // slot 0: slf, slot 1: the copy.  Everything after the copy is made is a GC point (docs/gc_moving_1c.md)
    c.park(2, |c, p| { p.set(0, slf); obj_dup_parked(c, p, clone, freeze) })
}
fn obj_dup_parked(c: &mut Ctx, p: crate::gc::Park<'_>, clone: bool, freeze: Option<bool>) -> RV {
    let slf = p.get(0);   // good until the copy is allocated
    // the copied payload is built before the allocation; slf (a local) keeps its Values alive
    let body = match c.body_of(slf) {
        Body::Object(iv) => Body::Object(iv.clone()),
        Body::String(s) => Body::String(s.clone()),
        Body::Array(a) => Body::Array(a.clone()),
        Body::Hash(_) => {
            let k = real_class_of(c, slf);
            let n = c.hash_dup(slf);
            obj_set_klass(n, k);
            p.set(1, n);
            return finish_dup(c, p, clone, freeze);
        }
        Body::Float(f) => Body::Float(*f),
        Body::Bignum(b) => Body::Bignum(b.clone()),
        Body::Range(a, b, x) => Body::Range(*a, *b, *x),
        Body::Proc(p) => Body::Proc(Box::new(ProcData { blk: p.blk.clone(), is_lambda: p.is_lambda, from_method: p.from_method })),
        Body::Method(m) => Body::Method(Box::new(MethodObj { recv: m.recv, me: m.me, name: m.name, unbound: m.unbound, owner: m.owner, via_super: m.via_super })),
        Body::Class(_) => {
            let n = crate::builtins::module::clone_class(c, slf)?;
            p.set(1, n);
            return finish_dup(c, p, clone, freeze);
        }
        Body::Env(v, p) => Body::Env(v.clone(), *p),
        Body::Data(_) => {
            if let Some(n) = crate::builtins::dup_data(c, slf)? { p.set(1, n); return finish_dup(c, p, clone, freeze); }
            let k = real_class_of(c, p.get(0));
            return type_err(c, format!("allocator undefined for {}", class_path(c, k)));
        }
        Body::Free(_) => unreachable!(),
    };
    let n = c.alloc(real_class_of(c, slf), body);
    if is_proc(n) { c.proc_data_mut(n).blk.proc_val.set(n); }
    p.set(1, n);
    finish_dup(c, p, clone, freeze)
}

// slf and the copy are read from the park at each use: every call here may collect
fn finish_dup(c: &mut Ctx, p: crate::gc::Park<'_>, clone: bool, freeze: Option<bool>) -> RV {
    crate::builtins::misc::copy_finalizer(c, p.get(0), p.get(1))?;
    if obj_flags(p.get(0)) & FL_PRIVATE_CALL != 0 { obj_set_flags(p.get(1), FL_PRIVATE_CALL); }   // an ivar in CRuby
    if obj_flags(p.get(0)) & FL_EXIVAR != 0 { for (k, v) in ivar_list(c, p.get(0)) { ivar_set_raw(c, p.get(1), k, v); } }
    if clone {
        // singleton class copy
        let k = obj_klass(p.get(0));
        if c.class(k).is_singleton && !is_class_or_module(p.get(0)) { clone_singleton(c, k, p.get(1)); }
    }
    if obj_flags(p.get(0)) & FL_KWHASH != 0 { obj_set_flags(p.get(1), FL_KWHASH); }
    let mid = if clone { s::mid_initialize_clone } else { s::mid_initialize_dup };
    let me = lookup_method(c, class_of(p.get(1)), mid);
    if !me.is_null() && !matches!(me_kind(c, me), Some(MKind::Cfunc(..))) {
        if clone && freeze.is_some() { call_init_clone_kw(c, p.get(1), p.get(0), mid, freeze.unwrap_or(false))?; }
        else { funcall(c, p.get(1), mid, &[p.get(0)], std::ptr::null())?; }
    } else {
        funcall(c, p.get(1), s::initialize_copy, &[p.get(0)], std::ptr::null())?;
    }
    if clone {
        let fz = freeze.unwrap_or(obj_flags(p.get(0)) & FL_FROZEN != 0);
        if fz { obj_set_flags(p.get(1), FL_FROZEN); } else { obj_clear_flags(p.get(1), FL_FROZEN); }
        if freeze.is_none() { obj_set_flags(p.get(1), obj_flags(p.get(0)) & FL_CHILLED_ANY); }
        let k = obj_klass(p.get(1));
        // rb_freeze_singleton_class: a Class's metaclass too (it is made with the copy, before the flag)
        if c.class(k).is_singleton && c.class(k).attached == p.get(1) {
            if fz { obj_set_flags(k, FL_FROZEN); } else { obj_clear_flags(k, FL_FROZEN); }
        }
    }
    Ok(p.get(1))
}

/// The copy n's singleton class with k's methods, modules and constants (n, new, parked while it is made).
#[cold]
#[inline(never)]
fn clone_singleton(c: &mut Ctx, k: Value, n: Value) {
    c.park_low(1, |c, p| {
        p.set(0, n);
        let sk = singleton_class(c, n);
        // entries owned by the copy (rb_singleton_class_clone: Method#owner is the new singleton class)
        let mt: Vec<(Sym, MethodEntry)> = c.class(k).mtbl.iter().filter_map(|(a, b)| c.me_ref(*b).map(|o| (*a, o.derive(sk, o.visi.get(), if o.orig_owner.get() == k { sk } else { o.orig_owner.get() })))).collect();
        let nt = &mut c.class_mut(sk).mtbl;
        // rb_singleton_class_clone makes these private in the copy
        for (m, e) in mt { if is_special_private(m) { e.visi.set(VISI_PRIVATE); } nt.insert(m, Box::into_raw(Box::new(e))); }
        let inc = c.class(k).includes.clone();
        for m in inc { include_module_c(c, sk, m); }
        let cs: Vec<(Sym, Value)> = c.class(k).consts.iter().map(|(a, b)| (*a, *b)).collect();
        for (n, v) in cs { c.class_mut(sk).consts.insert(n, v); }
    })
}
/// n.initialize_clone(slf, freeze: f) (n, new, parked while the keywords are made)
#[cold]
#[inline(never)]
fn call_init_clone_kw(c: &mut Ctx, n: Value, slf: Value, mid: Sym, f: bool) -> Result<(), Esc> {
    c.park(3, |c, p| {
        p.set(0, n); p.set(1, slf);
        let h = c.hash_new();
        p.set(2, h);
        hash_aset(c, p.get(2), crate::vm::sym_value("freeze"), Value::bool(f))?;
        funcall_kw(c, p.get(0), mid, &[p.get(1), p.get(2)], std::ptr::null(), true)?;
        Ok(())
    })
}
cfa!(k_dup, |c, _a, _b| { obj_dup(c, _a.recv().v(c), false, None) });
cfa!(k_clone, |c, a, _b| {
    let mut fz = None;
    if let Some(h) = a.kw(c) {
        if let Some(v) = hash_get_opt(c, h.v(c), sym_value("freeze"))? {
            if v != NIL && v != TRUE && v != FALSE { let n = crate::builtins::kernel::class_name_for_err(c, v); return arg_err(c, format!("unexpected value for freeze: {}", n)); }
            if v != NIL { fz = Some(v == TRUE); }
        }
    }
    if !a.recv().v(c).is_heap() || is_heap_float(a.recv().v(c)) || is_bignum(a.recv().v(c)) {
        if fz == Some(false) { return arg_err(c, format!("can't unfreeze {}", class_path(c, real_class_of(c, a.recv().v(c))))); }
        return Ok(a.recv().v(c));
    }
    obj_dup(c, a.recv().v(c), true, fz)
});
cfa!(k_init_copy, |c, a, _b| {
    if a.recv().v(c) == a.arg(0).v(c) { return Ok(a.recv().v(c)); }
    check_frozen(c, a.recv().v(c))?;
    if real_class_of(c, a.recv().v(c)) != real_class_of(c, a.arg(0).v(c)) { return type_err(c, "initialize_copy should take same class object"); }
    Ok(a.recv().v(c))
});
cfa!(k_init_dup, |c, a, _b| {
    // initialize_clone is arity -1 (freeze:): the one positional argument is checked here
    let (pos, _) = a.kw_split(c);
    pos.check_argc(c, 1, 1)?;
    funcall(c, a.recv().v(c), s::initialize_copy, &[pos.arg(0).v(c)], std::ptr::null())?;
    Ok(a.recv().v(c))
});
cfa!(k_extend, |c, a, _b| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    for i in (0..a.len()).rev() {
        let m = a.arg(i);
        if !is_class_or_module(m.v(c)) || !c.class(m.v(c)).is_module {
            return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, m.v(c))));
        }
        if c.class(m.v(c)).refined { return type_err(c, "Cannot extend object with refinement"); }
        funcall(c, m.v(c), intern(b"extend_object"), &[a.recv().v(c)], std::ptr::null())?;
        funcall(c, m.v(c), s::extended, &[a.recv().v(c)], std::ptr::null())?;
    }
    Ok(a.recv().v(c))
});
cfa!(m_extend_object, |c, a, _b| {
    if !c.class(a.recv().v(c)).is_module { return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, a.recv().v(c)))); }
    if c.class(a.recv().v(c)).refined { return arg_err(c, "refinement module is not allowed"); }
    if is_frozen(a.arg(0).v(c)) && a.arg(0).v(c).is_heap() { return Err(raise_frozen(c, a.arg(0).v(c))); }
    let k = singleton_class(c, a.arg(0).v(c));
    if k == NIL { return type_err(c, "can't define singleton"); }
    include_module_c(c, k, a.recv().v(c));
    crate::gc::live(a.arg(0).raw(), "a module's extended_by"); c.class_mut(a.recv().v(c)).extended_by.push(a.arg(0).raw());
    Ok(a.arg(0).v(c))
});
cfa!(k_display, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    if let Some(port) = a.get(0) { funcall(c, port.v(c), intern(b"write"), &[a.recv().v(c)], Blk::NONE)?; return Ok(NIL); }
    let s = to_s_value(c, a.recv().v(c))?;
    let b = c.str_bytes(s).to_vec();
    stdout_write(c, &b)?;
    Ok(NIL)
});
cfa!(k_hash, |c, a, b| { obj_hash(c, a.recv().v(c), &a.vals(c), b) });

fn me_kind(c: &Ctx, me: *const MethodEntry) -> Option<MKind> { c.me_ref(me).map(|m| m.kind) }
fn me_owner(c: &Ctx, me: *const MethodEntry) -> Value { c.me_ref(me).map_or(NIL, |m| m.owner.get()) }
fn me_visi(c: &Ctx, me: *const MethodEntry) -> u8 { c.me_ref(me).map_or(VISI_PUBLIC, |m| m.visi.get()) }
/// A copy of an entry, to define under another owner / name.
fn me_copy(c: &Ctx, me: *const MethodEntry) -> Option<MethodEntry> {
    c.me_ref(me).map(|o| o.derive(o.owner.get(), o.visi.get(), o.orig_owner.get()))
}
/// The lexical scope the running builtin was called under.
fn cur_cref(c: &Ctx) -> *const Cref { c.cur_frame().map_or(std::ptr::null(), |f| f.cref()) }
fn caller_cref(c: &Ctx) -> *const Cref { c.caller_frame().map_or(std::ptr::null(), |f| f.cref()) }

pub fn method_list(c: &mut Ctx, slf_class: Value, filter: impl Fn(u8) -> bool, inherit: bool) -> Value {
    let slf_class = crate::args::Fixed::class(slf_class).get();   // a class / module: non-moving space
    let a = c.ary_new();
    let mut seen = std::collections::HashSet::new();
    let mut anc = ancestors(c, slf_class).to_vec();
    // without inherited ones: from the origin (modules prepended to the class are not its own)
    if !inherit { if let Some(i) = anc.iter().position(|&k| k == slf_class) { anc.drain(..i); } }
    else if c.class(slf_class).refined { let k = c.class(slf_class).attached; anc.extend(ancestors(c, k).iter().copied()); }
    for k in anc {
        if !inherit && k != slf_class && !(c.class(k).is_singleton) && !c.class(slf_class).is_singleton { break; }
        let mut names: Vec<(Sym, *const MethodEntry)> = c.class(k).mtbl.iter().map(|(a, b)| (*a, *b)).collect();
        names.sort_by_key(|x| x.0);
        for (n, me) in names {
            if !seen.insert(n) { continue; }
            let Some(me) = c.me_ref(me) else { continue };
            if matches!(me.kind, MKind::Undef) { continue; }
            if filter(me.visi.get()) { c.ary_push(a, Value::sym(n)); }
        }
        if !inherit && k == slf_class { break; }
    }
    a
}

cfa!(k_methods, |c, a, b| {
    let all = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    if !all { return k_singleton_methods::call(c, a.recv().v(c), &[FALSE], b); }
    Ok(method_list(c, class_of(a.recv().v(c)), |v| v != VISI_PRIVATE, true))
});
cfa!(k_public_methods, |c, a, _b| { Ok(obj_method_list(c, a.recv().v(c), |v| v == VISI_PUBLIC, a.get(0).is_none_or(|v| v.v(c).truthy()))) });
/// class_instance_method_list(obj = 1): without recursion, the singleton classes and modules above the
/// object's class of its own, through its first ordinary class.
fn obj_method_list(c: &mut Ctx, slf: Value, filter: impl Fn(u8) -> bool, recur: bool) -> Value {
    let k = class_of(slf);
    if recur { return method_list(c, k, filter, true); }
    let a = c.ary_new();
    let mut seen = std::collections::HashSet::new();
    for m in ancestors(c, k).to_vec() {
        let mut names: Vec<(Sym, *const MethodEntry)> = c.class(m).mtbl.iter().map(|(a, b)| (*a, *b)).collect();
        names.sort_by_key(|x| x.0);
        for (n, me) in names {
            if !seen.insert(n) { continue; }
            let Some(me) = c.me_ref(me) else { continue };
            if !matches!(me.kind, MKind::Undef) && filter(me.visi.get()) { c.ary_push(a, Value::sym(n)); }
        }
        if !c.class(m).is_singleton && !c.class(m).is_module { break; }
    }
    a
}
cfa!(k_private_methods, |c, a, _b| { Ok(obj_method_list(c, a.recv().v(c), |v| v == VISI_PRIVATE, a.get(0).is_none_or(|v| v.v(c).truthy()))) });
cfa!(k_protected_methods, |c, a, _b| { Ok(obj_method_list(c, a.recv().v(c), |v| v == VISI_PROTECTED, a.get(0).is_none_or(|v| v.v(c).truthy()))) });
// rb_obj_singleton_methods: the singleton class, then (all = true) the modules and singleton classes
// above it up to the first ordinary class; the first entry of a name decides, private / undef ones hide it.
cfa!(k_singleton_methods, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    let all = a.get(0).is_none_or(|v| v.v(c).truthy());
    // the class read before the result Array is allocated
    let k = if a.recv().v(c).is_heap() { obj_klass(a.recv().v(c)) } else { NIL };
    let out = c.ary_new();
    if k == NIL { return Ok(out); }
    if !c.class(k).is_singleton { return Ok(out); }
    let chain: Vec<Value> = ancestors(c, k).to_vec();
    let start = chain.iter().position(|&x| x == k).unwrap_or(0);
    // up to the first ordinary class, less the modules prepended to it
    let mut end = chain.iter().skip(start + 1).position(|&x| !c.class(x).is_singleton && !c.class(x).is_module).map_or(chain.len(), |j| j + start + 1);
    if end < chain.len() { let ce = chain[end]; end -= ancestors(c, ce).iter().position(|&x| x == ce).unwrap_or(0); }
    if !all { end = start + 1; }
    let mut seen: Vec<Sym> = vec![];
    for (i, &m) in chain.iter().enumerate().take(end) {
        if i < start { continue; }   // prepended to the singleton class: CRuby's origin is skipped too
        let mut names: Vec<(Sym, *const MethodEntry)> = c.class(m).mtbl.iter().map(|(a, b)| (*a, *b)).collect();
        names.sort_by_key(|x| x.0);
        for (n, me) in names {
            if seen.contains(&n) { continue; }
            seen.push(n);
            if me_visi(c, me) != VISI_PRIVATE && !matches!(me_kind(c, me), Some(MKind::Undef)) { c.ary_push(out, Value::sym(n)); }
        }
    }
    Ok(out)
});
cfa!(k_method, |c, a, _b| {
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    crate::builtins::proc::method_object(c, a.recv().v(c), mid, false)
});
cfa!(k_public_method, |c, a, _b| {
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    crate::builtins::proc::method_object(c, a.recv().v(c), mid, true)
});
cfa!(k_singleton_method, |c, a, _b| {
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    if a.recv().v(c).is_heap() {
        let k = obj_klass(a.recv().v(c));
        if c.class(k).is_singleton {
            let found = ancestors(c, k).iter().copied().take_while(|&m| c.class(m).is_singleton || c.class(m).is_module)
                .find_map(|m| c.class(m).mtbl.get(&mid).copied()).is_some_and(|me| !matches!(me_kind(c, me), Some(MKind::Undef)));
            if found { return crate::builtins::proc::method_object(c, a.recv().v(c), mid, false); }
        }
    }
    let ins = inspect_str(c, a.recv().v(c))?;
    let e = make_name_error(c, c.vm().c_name_error.get(), &format!("undefined singleton method '{}' for {}", sym_str(mid), ins), Value::sym(mid), a.recv().v(c))?;
    Err(raise_exc(c, e))
});
cfa!(k_define_singleton_method, |c, a, b| {
    let k = singleton_class(c, a.recv().v(c));
    m_define_method::call(c, k, &a.vals(c), b)
});
cfa!(k_enum_for, |c, a, b| {
    let mid = if a.is_empty() { s::each } else { to_sym_arg(c, a.arg(0).v(c))? };
    let size_fn = if b.is_null() { NIL } else { block_to_proc(c, b)? };
    // the receiver and the arguments read after the conversions above
    let e = crate::builtins::enumerator::enum_for(c, a.recv().v(c), mid, &a.from(1).vals(c), size_fn)?;
    if b.is_null() { crate::builtins::enumerator::renum_mut(c, e).lz |= crate::builtins::lazy::SIZE_EXACT; }
    Ok(e)
});

// ---- Module --------------------------------------------------------------------------------

pub fn call_method_added(c: &mut Ctx, klass: Value, mid: Sym) -> Result<(), Esc> {
    call_method_hook(c, klass, mid, s::method_added, s::singleton_method_added)
}
/// CALL_METHOD_HOOK: klass.hook(mid), or the attached object's singleton_hook(mid) for a singleton class.
/// The default (Module's / BasicObject's empty one) is skipped; an undefined hook goes to method_missing.
pub fn call_method_hook(c: &mut Ctx, klass: Value, mid: Sym, hook: Sym, singleton_hook: Sym) -> Result<(), Esc> {
    let (recv, h, dflt) = if c.class(klass).is_singleton { (c.class(klass).attached, singleton_hook, c.vm().c_basic_object.get()) } else { (klass, hook, c.vm().c_module.get()) };
    let me = lookup_method(c, class_of(recv), h);
    // the default runs only when traced (its c-call event)
    if (me.is_null() && crate::rt::booted()) || (!me.is_null() && (me_owner(c, me) != dflt || crate::vm::trace_mask() & crate::vm::EV_C_CALL != 0)) {
        funcall(c, recv, h, &[Value::sym(mid)], std::ptr::null())?;
    }
    Ok(())
}

pub fn call_inherited(c: &mut Ctx, sup: Value, k: Value) -> Result<(), Esc> {
    let me = lookup_method(c, class_of(sup), s::inherited);
    if !me.is_null() && me_owner(c, me) != c.vm().c_class.get() {
        funcall(c, sup, s::inherited, &[k], std::ptr::null())?;
    }
    Ok(())
}

/// Alias entries keep the original name; __callee__ finds the alias name in Vm.alias_names.
pub fn callee_name(c: &Ctx, me: *const MethodEntry) -> Sym {
    match c.vm().alias_names.borrow().get(&(me as usize)) { Some(&n) => n, None => c.me_ref(me).map_or(Sym(0), |m| m.name) }
}

/// A copy of an alias entry (visibility change, module_function) is still called by the alias' name.
fn keep_alias_name(c: &Ctx, from: *const MethodEntry, to: *const MethodEntry) {
    let n = c.vm().alias_names.borrow().get(&(from as usize)).copied();
    if let Some(n) = n { c.vm().alias_names.borrow_mut().insert(to as usize, n); }
}

/// rb_define_alias at boot: Method#original_name and backtrace labels show `old`, as CRuby's.
pub fn alias_builtin(c: &mut Ctx, klass: Value, new: &str, old: &str) {
    alias_method(c, klass, intern(new.as_bytes()), intern(old.as_bytes())).unwrap_or_else(|_| panic!("alias {}", new));
}
#[cold]
#[inline(never)]
fn alias_fallback_warn(c: &mut Ctx, klass: Value, oldname: Sym) -> Result<(), Esc> {
    let msg = format!("the fallback to Object for alias of '{}' in module '{}' is deprecated and will be removed in Ruby 4.3", sym_str(oldname), class_path(c, klass));
    crate::builtins::kernel::warn_deprecated(c, &msg)
}
#[cold]
#[inline(never)]
fn alias_undef_err(c: &mut Ctx, klass: Value, oldname: Sym) -> Result<(), Esc> {
    let msg = format!("undefined method '{}' for {} '{}'", sym_str(oldname), if c.class(klass).is_module { "module" } else { "class" }, class_path(c, klass));
    let e = make_name_error(c, c.vm().c_name_error.get(), &msg, Value::sym(oldname), klass)?;
    Err(raise_exc(c, e))
}
pub fn alias_method(c: &mut Ctx, klass: Value, newname: Sym, oldname: Sym) -> Result<(), Esc> {
    let klass = crate::args::Fixed::class(klass).get();   // a class / module: non-moving space
    check_frozen(c, klass)?;
    let mut me = search_method(c, klass, oldname);
    // a module's `private :m` (ZSuper) has nothing above it to alias
    let zs = me.is_null() && c.class(klass).is_module && crate::vm::ancestors(c, klass).iter().any(|&k| c.class(k).mtbl.get(&oldname).is_some_and(|&m| matches!(me_kind(c, m), Some(MKind::ZSuper))));
    if !zs && (me.is_null() || matches!(me_kind(c, me), Some(MKind::Undef))) && c.class(klass).is_module {
        me = search_method(c, c.vm().c_object.get(), oldname);
        if !me.is_null() && !matches!(me_kind(c, me), Some(MKind::Undef)) && crate::rt::booted() { alias_fallback_warn(c, klass, oldname)?; }
    }
    if zs || me.is_null() || matches!(me_kind(c, me), Some(MKind::Undef)) { return alias_undef_err(c, klass, oldname); }
    let Some(o) = me_copy(c, me) else { return Ok(()) };
    if is_special_private(newname) { o.visi.set(VISI_PRIVATE); }
    // the alias belongs to klass (Method#owner); super still searches from the original's class (orig_owner)
    o.owner.set(klass);
    let oname = o.name;
    let n = Box::into_raw(Box::new(o)) as *const MethodEntry;
    if newname != oname { c.vm().alias_names.borrow_mut().insert(n as usize, newname); }
    crate::rt::note_redefinition(c, klass, newname);
    define_user_method(c, klass, newname, n)?;
    call_method_added(c, klass, newname)?;
    Ok(())
}

/// rb_undef / remove_method: object_id, __send__ and initialize warn (rb_warn: a Warning.warn that raises stops the call).
#[inline]
fn serious_problems_warn(c: &mut Ctx, what: &str, mid: Sym) -> Result<(), Esc> {
    if mid == s::object_id || mid == s::__send__ || mid == s::initialize { return serious_problems_warn_cold(c, what, mid); }
    Ok(())
}
#[cold]
#[inline(never)]
fn serious_problems_warn_cold(c: &mut Ctx, what: &str, mid: Sym) -> Result<(), Esc> {
    // saruby's lazily loaded stdlib (CRuby has it loaded at boot, before any $VERBOSE)
    if c.cur_frame().is_some_and(|f| frame_file(f).starts_with("<internal:")) { return Ok(()); }
    crate::builtins::kernel::gvar_warn(c, &format!("{} '{}' may cause serious problems", what, sym_str(mid)), false)
}
pub fn undef_method(c: &mut Ctx, klass: Value, mid: Sym) -> Result<(), Esc> {
    let klass = crate::args::Fixed::class(klass).get();   // a class / module: non-moving space
    if crate::rt::booted() { check_frozen(c, klass)?; serious_problems_warn(c, "undefining", mid)?; }
    let mut me = search_method(c, klass, mid);
    // a refinement may undef a method of the class it refines
    if me.is_null() && c.class(klass).refined { me = search_method(c, c.class(klass).attached, mid); }
    if me.is_null() || matches!(me_kind(c, me), Some(MKind::Undef)) {
        // rb_print_undef: a class's (module's) singleton class is named by the class
        let att = c.class(klass).attached;
        let shown = if c.class(klass).is_singleton && is_class_or_module(att) { class_path(c, att) } else { class_path(c, klass) };
        let msg = format!("undefined method '{}' for {} '{}'", sym_str(mid), if c.class(klass).is_module { "module" } else { "class" }, shown);
        let e = make_name_error(c, c.vm().c_name_error.get(), &msg, Value::sym(mid), klass)?;
        return Err(raise_exc(c, e));
    }
    if crate::builtins::misc::warning_category_enabled(2) { warn_opt_redefinition(c, klass, mid, std::ptr::null())?; }
    define_method_me(c, klass, mid, new_me(mid, klass, VISI_PUBLIC, MKind::Undef));
    crate::rt::note_redefinition(c, klass, mid);
    if crate::rt::booted() { call_method_hook(c, klass, mid, intern(b"method_undefined"), intern(b"singleton_method_undefined"))?; }
    Ok(())
}

cfa!(m_alias_method, |c, a, _b| {
    a.check_argc(c, 2, 2)?;
    let n = to_sym_arg(c, a.arg(0).v(c))?; let o = to_sym_arg(c, a.arg(1).v(c))?;
    alias_method(c, a.recv().v(c), n, o)?;
    Ok(Value::sym(n))
});
cfa!(m_undef_method, |c, a, _b| {
    for i in 0..a.len() { let m = to_sym_arg(c, a.arg(i).v(c))?; undef_method(c, a.recv().v(c), m)?; }
    Ok(a.recv().v(c))
});
cfa!(m_remove_method, |c, a, _b| {
    for i in 0..a.len() {
        let m = to_sym_arg(c, a.arg(i).v(c))?;
        check_frozen(c, a.recv().v(c))?;
        serious_problems_warn(c, "removing", m)?;
        if crate::builtins::misc::warning_category_enabled(2) { warn_opt_redefinition(c, a.recv().v(c), m, std::ptr::null())?; }
        // an `undef`ed name is not a method of the class to remove (CRuby: "not defined", the undef stays)
        let undefd = c.class(a.recv().v(c)).mtbl.get(&m).is_some_and(|&me| matches!(me_kind(c, me), Some(MKind::Undef)));
        if undefd || c.class_mut(a.recv().v(c)).mtbl.remove(&m).is_none() {
            let msg = format!("method '{}' not defined in {}", sym_str(m), class_path(c, a.recv().v(c)));
            let e = make_name_error(c, c.vm().c_name_error.get(), &msg, Value::sym(m), a.recv().v(c))?;
            return Err(raise_exc(c, e));
        }
        bump_method_serial(); c.vm().mcache.borrow_mut().clear();
        crate::rt::note_redefinition(c, a.recv().v(c), m);
        call_method_hook(c, a.recv().v(c), m, intern(b"method_removed"), intern(b"singleton_method_removed"))?;
    }
    Ok(a.recv().v(c))
});

fn attr_names(c: &mut Ctx, a: &[Value]) -> Result<Vec<Sym>, Esc> {
    let mut v = vec![];
    for &x in a {
        let n = to_sym_arg(c, x)?;
        let b = sym_bytes(n);
        let ok = !b.is_empty() && (b[0].is_ascii_alphabetic() || b[0] == b'_' || b[0] >= 0x80) && b.iter().all(|&x| x.is_ascii_alphanumeric() || x == b'_' || x >= 0x80 || x == b'?' || x == b'!');
        if !ok || b.ends_with(b"?") || b.ends_with(b"!") {
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("invalid attribute name '{}'", sym_str(n)), Value::sym(n), NIL)?;
            return Err(raise_exc(c, e));
        }
        v.push(n);
    }
    Ok(v)
}
fn def_attr(c: &mut Ctx, k: Value, n: Sym, reader: bool, writer: bool) -> Result<(), Esc> {
    let k = crate::args::Fixed::class(k).get();   // a class / module: non-moving space
    let visi = match scope_visi(c, k) { VISI_MODFUNC => VISI_PRIVATE, v => v };
    let iv = intern(format!("@{}", sym_str(n)).as_bytes());
    if reader { crate::rt::note_redefinition(c, k, n); define_user_method(c, k, n, new_me(n, k, visi, MKind::AttrReader(iv)))?; call_method_added(c, k, n)?; }
    if writer {
        let w = intern(format!("{}=", sym_str(n)).as_bytes());
        crate::rt::note_redefinition(c, k, w);
        define_user_method(c, k, w, new_me(w, k, visi, MKind::AttrWriter(iv)))?;
        call_method_added(c, k, w)?;
    }
    Ok(())
}
fn cur_default_visi(c: &Ctx) -> u8 {
    let Some(p) = c.caller_frame() else { return VISI_PUBLIC };
    if p.kind == FK_CLASS { if p.visi == VISI_MODFUNC { VISI_PRIVATE } else { p.visi } } else { VISI_PUBLIC }
}
cfa!(m_attr_reader, |c, a, _b| {
    let names = attr_names(c, &a.vals(c))?;
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        for n in names { def_attr(c, a.recv().v(c), n, true, false)?; c.ary_push(q.get(0), Value::sym(n)); }
        Ok(q.get(0))
    })
});
cfa!(m_attr_writer, |c, a, _b| {
    let names = attr_names(c, &a.vals(c))?;
    // the result parked: def_attr allocates (and may warn)
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        for n in names { def_attr(c, a.recv().v(c), n, false, true)?; c.ary_push(q.get(0), Value::sym(intern(format!("{}=", sym_str(n)).as_bytes()))); }
        Ok(q.get(0))
    })
});
cfa!(m_attr_accessor, |c, a, _b| {
    let names = attr_names(c, &a.vals(c))?;
    c.park(1, |c, q| {
        q.set(0, c.ary_new());
        for n in names { def_attr(c, a.recv().v(c), n, true, true)?; c.ary_push(q.get(0), Value::sym(n)); c.ary_push(q.get(0), Value::sym(intern(format!("{}=", sym_str(n)).as_bytes()))); }
        Ok(q.get(0))
    })
});
cfa!(m_attr, |c, a, b| {
    if a.len() == 2 && (a.arg(1).v(c) == TRUE || a.arg(1).v(c) == FALSE) {
        // rb_category_warning(DEPRECATED): verbose and Warning[:deprecated]
        if c.vm().verbose.get() == TRUE && crate::builtins::misc::warning_category_enabled(0) {
            let at = c.caller_frame().map(|f| format!("{}:{}: ", frame_file(f), f.line())).unwrap_or_default();
            crate::builtins::kernel::warning_write(c, format!("{}warning: optional boolean argument is obsoleted\n", at).as_bytes())?;
        }
        let n = to_sym_arg(c, a.arg(0).v(c))?;
        def_attr(c, a.recv().v(c), n, true, a.arg(1).v(c) == TRUE)?;
        if a.arg(1).v(c) == TRUE { let w = Value::sym(intern(format!("{}=", sym_str(n)).as_bytes())); return Ok(c.ary_new_from(&[Value::sym(n), w])); }
        return Ok(c.ary_new_from(&[Value::sym(n)]));
    }
    m_attr_reader::call(c, a.recv().v(c), &a.vals(c), b)
});

/// private/public/protected/module_function with or without names.
// the names read from the call's slots (to_sym_arg and the allocations move them); slf is a class (no move)
fn set_visibility(c: &mut Ctx, slf: Value, a: crate::args::Args<'_>, visi: u8) -> RV {
    if a.is_empty() {
        // a class_eval / Class.new body block keeps its default for the rest of that block
        let set = c.caller_frame().is_some_and(|p| p.kind == FK_CLASS || p.kind == FK_TOP || p.kind == FK_EVAL || (p.kind == FK_BLOCK && p.defined_class() == slf));
        if set { c.set_caller_visi(visi); }
        return Ok(NIL);
    }
    let list: Vec<Value> = if a.len() == 1 && is_array(a.arg(0).v(c)) { c.ary(a.arg(0).v(c)).to_vec() } else { a.vals(c).to_vec() };
    let keep = c.ary_new_from(&list);
    // parked, each name re-read by index (to_sym_arg may run Ruby code; the Vec copy is no root)
    c.park(1, |c, q| {
        q.set(0, keep);
        for i in 0..c.ary_len(q.get(0)) {
            let x = c.ary_get(q.get(0), i);
            let m = to_sym_arg(c, x)?;
            // from the origin: a prepended module's method is not the one changed
            let anc = ancestors(c, slf);
            let first = anc[anc.iter().position(|&k| k == slf).unwrap_or(0)..].iter().find_map(|&k| c.class(k).mtbl.get(&m).copied());
            let me = match first {
                Some(f) if matches!(me_kind(c, f), Some(MKind::ZSuper)) => if me_owner(c, f) == slf { f } else { search_method(c, slf, m) },
                Some(f) => f,
                None => search_method(c, slf, m),
            };
            // a refinement changes the visibility of the refined class's method
            let me = if me.is_null() && c.class(slf).refined { search_method(c, c.class(slf).attached, m) } else { me };
            let me = if me.is_null() && c.class(slf).is_module { search_method(c, c.vm().c_object.get(), m) } else { me };
            if me.is_null() || matches!(me_kind(c, me), Some(MKind::Undef)) {
                let msg = format!("undefined method '{}' for {} '{}'", sym_str(m), if c.class(slf).is_module { "module" } else { "class" }, class_path(c, slf));
                let e = make_name_error(c, c.vm().c_name_error.get(), &msg, Value::sym(m), slf)?;
                return Err(raise_exc(c, e));
            }
            let Some(o) = me_copy(c, me) else { continue };
            // a private Integer#+ leaves the fast path too (CRuby raises NoMethodError)
            crate::rt::note_redefinition(c, slf, m);
            if visi == VISI_MODFUNC {
                let n = Box::into_raw(Box::new(o.derive(slf, VISI_PRIVATE, o.orig_owner.get())));
                keep_alias_name(c, me, n);
                define_method_me(c, slf, m, n);   // its own entry turns private in place: no redefinition
                let sk = singleton_class(c, slf);
                let n2 = Box::into_raw(Box::new(o.derive(sk, VISI_PUBLIC, sk)));
                keep_alias_name(c, me, n2);
                define_user_method(c, sk, m, n2)?;
                call_method_added(c, sk, m)?;
                continue;
            }
            // rb_export_method: the entry found first (a ZSuper one included) changes in place when it is slf's own
            if o.owner.get() == slf { c.me_set_visi(me, visi); bump_method_serial(); c.vm().mcache.borrow_mut().clear(); }
            else if o.visi.get() == visi { continue; }   // an inherited one already so is left alone
            else if c.class(slf).refined {
                // in a refinement: a copy with the new visibility (refined lookups do not follow ZSuper entries)
                let n = Box::into_raw(Box::new(o.derive(slf, visi, o.orig_owner.get())));
                keep_alias_name(c, me, n);
                define_method_me(c, slf, m, n);
            } else {
                // a ZSuper entry: calls reach the method above (a later redefinition there too)
                define_method_me(c, slf, m, new_me(m, slf, visi, MKind::ZSuper));
                crate::builtins::object::call_method_added(c, slf, m)?;
            }
        }
        Ok(())
    })?;
    Ok(if a.len() == 1 { a.arg(0).v(c) } else { let v = a.vals(c); c.ary_new_from(&v) })
}
cfa!(m_private, |c, a, _b| { set_visibility(c, a.recv().v(c), a, VISI_PRIVATE) });
cfa!(m_public, |c, a, _b| { set_visibility(c, a.recv().v(c), a, VISI_PUBLIC) });
cfa!(m_protected, |c, a, _b| { set_visibility(c, a.recv().v(c), a, VISI_PROTECTED) });
cfa!(m_module_function, |c, a, _b| {
    if !c.class(a.recv().v(c)).is_module { return type_err(c, "module_function must be called for modules"); }
    set_visibility(c, a.recv().v(c), a, VISI_MODFUNC)
});
cfa!(top_private, |c, a, _b| { set_visibility(c, c.vm().c_object.get(), a, VISI_PRIVATE) });
cfa!(top_public, |c, a, _b| { set_visibility(c, c.vm().c_object.get(), a, VISI_PUBLIC) });
cfa!(m_private_class_method, |c, a, _b| { let k = singleton_class(c, a.recv().v(c)); set_visibility(c, k, a, VISI_PRIVATE)?; Ok(NIL) });
cfa!(m_public_class_method, |c, a, _b| { let k = singleton_class(c, a.recv().v(c)); set_visibility(c, k, a, VISI_PUBLIC)?; Ok(NIL) });

// a private constant referenced with a scope: (receiver, name) for the const_missing it calls
thread_local! { pub static PRIVATE_REF: std::cell::Cell<Option<(Value, Sym)>> = const { std::cell::Cell::new(None) }; }
/// GC root: PRIVATE_REF's receiver.
pub fn visit_roots<V: crate::gc::EdgeVisitor<crate::gc::Saruby> + ?Sized>(m: &mut V) {
    PRIVATE_REF.with(|r| if let Some((mut v, s)) = r.get() { m.visit(&mut v); r.set(Some((v, s))); });
}
/// The scope visibility define_method uses (rb_vm_cref_in_context(mod, mod)): the caller's default when it
/// runs in `m` itself (class body, class_exec block), public otherwise.
fn scope_visi(c: &Ctx, m: Value) -> u8 {
    let Some(p) = c.caller_frame() else { return VISI_PUBLIC };
    if p.fp[0].get() != m { return VISI_PUBLIC; }
    // a plain block run where it was made (each { define_method }): its class body's default; a class_eval block has its own
    if (p.kind == FK_BLOCK || p.kind == FK_LAMBDA) && p.defined_class() == NIL && p.visi == VISI_PUBLIC { return crate::rt::home_scope_visi(c, p); }
    let in_m = if p.kind == FK_BLOCK { p.defined_class() == m } else { c.cref_ref(p.cref()).map_or(c.vm().c_object.get(), |r| r.klass.get()) == m };
    if !in_m { return VISI_PUBLIC; }
    if p.kind != FK_BLOCK || p.visi != VISI_PUBLIC { return p.visi; }
    // a block inside the scope shares its visibility (CRuby keeps it in the cref): the enclosing blocks' setting
    let mut f = c.prev_frame(p);
    while let Some(x) = f {
        if x.kind == FK_CFUNC { f = c.prev_frame(x); continue; }
        if x.kind != FK_BLOCK || x.fp[0].get() != m || x.defined_class() != m { break; }
        if x.visi != VISI_PUBLIC { return x.visi; }
        f = c.prev_frame(x);
    }
    VISI_PUBLIC
}
fn is_special_private(mid: Sym) -> bool {
    mid == s::initialize || mid == s::initialize_copy || mid == s::respond_to_missing_p || mid == s::mid_initialize_dup || mid == s::mid_initialize_clone
}
cfa!(m_define_method, |c, a, b| {
    a.check_argc(c, 1, 2)?;
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    let sv = scope_visi(c, a.recv().v(c));
    let visi = if is_special_private(mid) && sv != VISI_MODFUNC { VISI_PRIVATE } else { sv };
    let modfunc = visi == VISI_MODFUNC;
    let visi = if modfunc { VISI_PRIVATE } else { visi };
    check_frozen(c, a.recv().v(c))?;
    let me = if a.len() == 2 {
        let body = a.arg(1);
        if is_proc(body.v(c)) {
            new_bmethod_me(mid, a.recv().v(c), visi, body.v(c))
        } else if is_method_obj(body.v(c)) {
            let Some(o) = me_copy(c, c.method_obj(body.v(c)).me) else { return type_err(c, "bad method object") };
            if !c.class(o.owner.get()).is_module && !is_kind_of_class(c, a.recv().v(c), o.owner.get()) {
                if c.class(o.owner.get()).is_singleton { return type_err(c, "can't bind singleton method to a different class"); }
                return type_err(c, format!("bind argument must be a subclass of {}", class_path(c, o.owner.get())));
            }
            // like an alias: __method__ stays the original name, __callee__ is the new one
            let n = Box::into_raw(Box::new(o.derive(a.recv().v(c), visi, a.recv().v(c))));
            if mid != o.name { c.vm().alias_names.borrow_mut().insert(n as usize, mid); }
            n as *const MethodEntry
        } else {
            return type_err(c, format!("wrong argument type {} (expected Proc/Method/UnboundMethod)", class_path(c, real_class_of(c, body.v(c)))));
        }
    } else {
        if b.is_null() { return arg_err(c, "tried to create Proc object without a block"); }
        let p = block_to_proc(c, b)?;
        // define_method's block body.v(c) runs with lambda semantics
        let np = obj_dup(c, p, false, None)?;
        c.proc_data_mut(np).is_lambda = true;
        new_bmethod_me(mid, a.recv().v(c), visi, np)
    };
    crate::rt::note_redefinition(c, a.recv().v(c), mid);
    define_user_method(c, a.recv().v(c), mid, me)?;
    if modfunc {
        // the singleton class is made first: me_copy's body (the proc) is a Value in a Rust local
        let sk = singleton_class(c, a.recv().v(c));
        let Some(o) = me_copy(c, me) else { return Ok(Value::sym(mid)) };
        let n =Box::into_raw(Box::new(o.derive(sk, VISI_PUBLIC, sk)));
        keep_alias_name(c, me, n);
        crate::rt::note_redefinition(c, sk, mid);
        define_user_method(c, sk, mid, n)?;
    }
    call_method_added(c, a.recv().v(c), mid)?;
    Ok(Value::sym(mid))
});

fn is_kind_of_class(c: &Ctx, k: Value, owner: Value) -> bool { k == owner || ancestors(c, k).contains(&owner) }

cfa!(m_instance_method, |c, a, _b| {
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    crate::builtins::proc::unbound_method_object(c, a.recv().v(c), mid, false)
});
cfa!(m_public_instance_method, |c, a, _b| {
    let mid = to_sym_arg(c, a.arg(0).v(c))?;
    crate::builtins::proc::unbound_method_object(c, a.recv().v(c), mid, true)
});
fn method_defined_impl(c: &mut Ctx, slf: Value, a: &[Value], f: impl Fn(u8) -> bool) -> RV { let slf = crate::args::Fixed::class(slf).get(); check_argc(c, a, 1, 2)?;
    let mid = to_sym_arg(c, a[0])?;
    let inherit = a.len() < 2 || a[1].truthy();
    let me = if inherit { search_method(c, slf, mid) } else { c.class(slf).mtbl.get(&mid).copied().unwrap_or(std::ptr::null()) };
    if me.is_null() || matches!(me_kind(c, me), Some(MKind::Undef)) { return Ok(FALSE); }
    Ok(Value::bool(f(me_visi(c, me))))
}
// method_defined?(name, inherit = true, include_private = false)
cfa!(m_method_defined, |c, a, _b| {
    let v = a.vals(c);
    check_argc(c, &v, 1, 3)?;
    let priv_too = v.len() == 3 && v[2].truthy();
    method_defined_impl(c, a.recv().v(c), &v[..v.len().min(2)], |vi| priv_too || vi != VISI_PRIVATE)
});
cfa!(m_public_method_defined, |c, a, _b| { method_defined_impl(c, a.recv().v(c), &a.vals(c), |v| v == VISI_PUBLIC) });
cfa!(m_private_method_defined, |c, a, _b| { method_defined_impl(c, a.recv().v(c), &a.vals(c), |v| v == VISI_PRIVATE) });
cfa!(m_protected_method_defined, |c, a, _b| { method_defined_impl(c, a.recv().v(c), &a.vals(c), |v| v == VISI_PROTECTED) });
cfa!(m_instance_methods, |c, a, _b| { a.check_argc(c, 0, 1)?;
    let inherit = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    Ok(method_list(c, a.recv().v(c), |v| v != VISI_PRIVATE, inherit))
});
cfa!(m_public_instance_methods, |c, a, _b| { a.check_argc(c, 0, 1)?;
    let inherit = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    Ok(method_list(c, a.recv().v(c), |v| v == VISI_PUBLIC, inherit))
});
cfa!(m_private_instance_methods, |c, a, _b| { a.check_argc(c, 0, 1)?;
    let inherit = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    Ok(method_list(c, a.recv().v(c), |v| v == VISI_PRIVATE, inherit))
});
cfa!(m_protected_instance_methods, |c, a, _b| { a.check_argc(c, 0, 1)?;
    let inherit = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    Ok(method_list(c, a.recv().v(c), |v| v == VISI_PROTECTED, inherit))
});

cfa!(m_name, |c, _a, _b| {
    match c.class(_a.recv().v(c)).name { Some(n) => Ok(n), None => Ok(NIL) }
});
// Module#set_temporary_name: a name for an anonymous module (nil removes it); modules named under it follow.
cfa!(m_set_temporary_name, |c, a, _b| {
    if has_perm_name(c, a.recv().v(c)) { return err(c, c.vm().c_runtime_error.get(), "can't change permanent name"); }
    let name = if a.arg(0).v(c) == NIL { None } else {
        let s = expect_str(c, a.arg(0).v(c))?;
        let b = c.str_bytes(s).to_vec();
        if b.is_empty() { return arg_err(c, "empty class/module name"); }
        let seg_ok = |p: &[u8]| !p.is_empty() && p[0].is_ascii_uppercase() && p.iter().all(|x| x.is_ascii_alphanumeric() || *x == b'_' || *x >= 0x80);
        let t = b.strip_prefix(b"::").unwrap_or(&b);
        let segs: Vec<&[u8]> = t.split(|&x| x == b':').collect();
        // "A::B": the parts between "::" (pairs of ':') are all constant names
        if segs.len() % 2 == 1 && segs.iter().enumerate().all(|(i, p)| if i % 2 == 1 { p.is_empty() } else { seg_ok(p) }) {
            return arg_err(c, "the temporary name must not be a constant path to avoid confusion");
        }
        Some(String::from_utf8_lossy(&b).into_owned())
    };
    set_temp_name(c, a.recv().v(c), name, &mut vec![]);
    Ok(a.recv().v(c))
});
/// `seen`: modules renamed so far (a nested module may refer back: m::N::Back = m).
fn set_temp_name(c: &mut Ctx, k: Value, name: Option<String>, seen: &mut Vec<Value>) {
    if seen.contains(&k) { return; }
    seen.push(k);
    let v = name.as_ref().map(|n| c.str_new_frozen(n.as_bytes()));
    let cd = c.class_mut(k);
    cd.name = v; cd.temp_name = v.is_some();
    let consts: Vec<(Sym, Value)> = cd.consts.iter().map(|(a, b)| (*a, *b)).collect();
    for (cn, cv) in consts {
        if is_class_or_module(cv) && c.class(cv).temp_name && c.class(cv).lexical_parent == k && c.class(cv).base_name == cn {
            set_temp_name(c, cv, name.as_ref().map(|n| format!("{}::{}", n, sym_str(cn))), seen);
        }
    }
}
cfa!(m_to_s, |c, _a, _b| {
    let cd = c.class(_a.recv().v(c));
    if cd.refined {
        let (k, at) = (cd.attached, ivar_get(c, _a.recv().v(c), intern(b"__defined_at__")));
        let s = format!("#<refinement:{}@{}>", inspect_str(c, k)?, inspect_str(c, at)?);
        return Ok(c.str_new(s.as_bytes()));
    }
    if cd.is_singleton {
        let att = cd.attached;
        let inner = if is_class_or_module(att) { inspect_str(c, att)? } else { crate::builtins::kernel::any_to_s_str(c, att) };
        return Ok(str_new_rb(c, &format!("#<Class:{}>", inner)));
    }
    let n = class_path(c, _a.recv().v(c));
    if c.class(_a.recv().v(c)).name.is_some() { return Ok(c.str_new_enc(n.as_bytes(), if n.is_ascii() { ENC_ASCII } else { ENC_UTF8 })); }
    Ok(str_new_rb(c, &n))
});
cfa!(m_eqq, |c, a, _b| { Ok(Value::bool(is_kind_of(c, a.arg(0).v(c), a.recv().v(c)))) });
cfa!(m_lt, |c, a, _b| {
    if !is_class_or_module(a.arg(0).v(c)) { return type_err(c, "compared with non class/module"); }
    if a.recv().v(c) == a.arg(0).v(c) { return Ok(FALSE); }
    if ancestors(c, a.recv().v(c)).contains(&a.arg(0).v(c)) { return Ok(TRUE); }
    if ancestors(c, a.arg(0).v(c)).contains(&a.recv().v(c)) { return Ok(FALSE); }
    Ok(NIL)
});
cfa!(m_le, |c, a, b| { if a.recv().v(c) == a.arg(0).v(c) { return Ok(TRUE); } m_lt::slots(c, a.recv_slot(), a.slots(), b) });
cfa!(m_gt, |c, a, b| {
    if !is_class_or_module(a.arg(0).v(c)) { return type_err(c, "compared with non class/module"); }
    m_lt::call(c, a.arg(0).v(c), &[a.recv().v(c)], b)
});
cfa!(m_ge, |c, a, b| { if a.recv().v(c) == a.arg(0).v(c) { return Ok(TRUE); } m_gt::call(c, a.recv().v(c), &a.vals(c), b) });
cfa!(m_cmp, |c, a, _b| {
    let o = a.arg(0);
    if a.recv().v(c) == o.v(c) { return Ok(Value::fix(0)); }
    if !is_class_or_module(o.v(c)) { return Ok(NIL); }
    if ancestors(c, a.recv().v(c)).contains(&o.v(c)) { return Ok(Value::fix(-1)); }
    if ancestors(c, o.v(c)).contains(&a.recv().v(c)) { return Ok(Value::fix(1)); }
    Ok(NIL)
});
cfa!(m_ancestors, |c, _a, _b| {
    let v = ancestors_listed(c, _a.recv().v(c));
    Ok(c.ary_from_vec(v))
});
cfa!(m_include, |c, a, _b| {
    if c.class(a.recv().v(c)).refined { return type_err(c, "Refinement#include has been removed"); }
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    for i in 0..a.len() {
        let m = a.arg(i);
        if !is_class_or_module(m.v(c)) || !c.class(m.v(c)).is_module {
            return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, m.v(c))));
        }
        if c.class(m.v(c)).refined { return type_err(c, "Cannot include refinement"); }
        if m.v(c) == a.recv().v(c) { return arg_err(c, "cyclic include detected"); }
    }
    for i in (0..a.len()).rev() {
        funcall(c, a.arg(i).v(c), intern(b"append_features"), &[a.recv().v(c)], std::ptr::null())?;
        funcall(c, a.arg(i).v(c), s::included, &[a.recv().v(c)], std::ptr::null())?;
    }
    Ok(a.recv().v(c))
});
cfa!(m_append_features, |c, a, _b| { features_check(c, a.recv().v(c), a.arg(0).v(c), "include")?; include_module_c(c, a.arg(0).v(c), a.recv().v(c)); Ok(a.recv().v(c)) });
/// rb_include_module / rb_prepend_module's checks: a class receiver (rebound), frozen target, cycles.
fn features_check(c: &mut Ctx, m: Value, target: Value, what: &str) -> Result<(), Esc> {
    let m = crate::args::Fixed::class(m).get();   // a class / module: non-moving space
    if !c.class(m).is_module { return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, m))); }
    if c.class(m).refined { return arg_err(c, "refinement module is not allowed"); }
    if !is_class_or_module(target) { return type_err(c, format!("wrong argument type {} (expected Class)", class_name_for_err(c, target))); }
    let target = crate::args::Fixed::class(target).get();   // now a class / module: non-moving space
    check_frozen(c, target)?;
    if m == target || ancestors(c, m).contains(&target) { return arg_err(c, format!("cyclic {} detected", what)); }
    Ok(())
}
cfa!(m_prepend, |c, a, _b| {
    if c.class(a.recv().v(c)).refined { return type_err(c, "Refinement#prepend has been removed"); }
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    for i in 0..a.len() {
        let m = a.arg(i);
        if !is_class_or_module(m.v(c)) || !c.class(m.v(c)).is_module {
            return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, m.v(c))));
        }
        if c.class(m.v(c)).refined { return type_err(c, "Cannot prepend refinement"); }
    }
    for i in (0..a.len()).rev() {
        funcall(c, a.arg(i).v(c), intern(b"prepend_features"), &[a.recv().v(c)], std::ptr::null())?;
        funcall(c, a.arg(i).v(c), s::prepended, &[a.recv().v(c)], std::ptr::null())?;
    }
    Ok(a.recv().v(c))
});
cfa!(m_prepend_features, |c, a, _b| { features_check(c, a.recv().v(c), a.arg(0).v(c), "prepend")?; prepend_module(c, a.arg(0).v(c), a.recv().v(c)); Ok(a.recv().v(c)) });
cfa!(m_hook_noop, |_c, _a, _b| { Ok(NIL) });
cfa!(m_include_p, |c, a, _b| {
    if !is_class_or_module(a.arg(0).v(c)) || !c.class(a.arg(0).v(c)).is_module { return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, a.arg(0).v(c)))); }
    Ok(Value::bool(a.recv().v(c) != a.arg(0).v(c) && ancestors(c, a.recv().v(c)).contains(&a.arg(0).v(c))))
});
cfa!(m_included_modules, |c, _a, _b| {
    let v: Vec<Value> = ancestors(c, _a.recv().v(c)).iter().copied().filter(|&k| k != _a.recv().v(c) && c.class(k).is_module).collect();
    Ok(c.ary_from_vec(v))
});
cfa!(m_class_eval, |c, a, b| {
    if b.is_null() {
        if a.is_empty() || a.len() > 3 { return argc_err(c, a.len(), 1, 3); }
        // 0 the module, 1 / 2 the file and line arguments, 3 the source: to_str and the file name conversion run Ruby code
        return c.park(4, |c, p| {
            p.set(0, a.recv().v(c)); if let Some(x) = a.get(1) { p.set(1, x.v(c)); } if let Some(x) = a.get(2) { p.set(2, x.v(c)); }
            let src = expect_str(c, a.arg(0).v(c))?;
            p.set(3, src);
            let (file, line) = crate::builtins::binding::eval_file_line(c, a.get(1).map(|_| p.get(1)), a.get(2).map(|_| p.get(2)))?;
            let bytes = c.str_bytes(p.get(3)).to_vec();
            let enc = c.str_enc(p.get(3));
            crate::builtins::binding::eval_in_class(c, p.get(0), &bytes, enc, file, line)
        });
    }
    if !a.is_empty() { return argc_err(c, a.len(), 0, 0); }
    yield_with_self(c, b, &[a.recv().v(c)], a.recv().v(c), a.recv().v(c))
});
cfa!(m_class_exec, |c, a, b| {
    if b.is_null() { return err(c, c.vm().c_local_jump_error.get(), "no block given (yield)"); }
    let kw = kw_given(c);
    yield_with_self_kw(c, b, &a.vals(c), a.recv().v(c), a.recv().v(c), kw)
});
/// rb_is_const_name: an uppercase letter, then identifier characters.
pub fn is_const_name(b: &[u8]) -> bool {
    let t = String::from_utf8_lossy(b);
    let mut ch = t.chars();
    // titlecase (Lt) starts one too
    ch.next().is_some_and(|f| f.is_uppercase() || (f.is_alphabetic() && !f.is_lowercase() && f.to_lowercase().next() != Some(f))) && ch.all(|x| x.is_alphanumeric() || x == '_' || !x.is_ascii())
}
fn wrong_const_name(c: &mut Ctx, slf: Value, p: &[u8]) -> Esc {
    let n = Value::sym(intern(p));
    match make_name_error(c, c.vm().c_name_error.get(), &format!("wrong constant name {}", String::from_utf8_lossy(p)), n, slf) { Ok(e) => raise_exc(c, e), Err(e) => e }
}
/// One constant of `cur` for const_get / const_defined? (rb_const_get / _from / _at): `top` is the first
/// part of a path not starting with "::" (a module then sees Object's constants); later parts skip Object's.
fn const_part(c: &mut Ctx, cur: Value, sym: Sym, inherit: bool, top: bool, define_only: bool) -> Result<Option<Value>, Esc> {
    let cur = crate::args::Fixed::class(cur).get();   // a class / module: non-moving space
    let o = c.vm().c_object.get();
    if !inherit {
        if let Some(v) = const_get_at(c, cur, sym) { return Ok(Some(v)); }
        if !c.class(cur).autoload.contains_key(&sym) { return Ok(None); }
        if define_only { return Ok(autoload_defined(c, cur, sym).then_some(NIL)); }
        return do_autoload(c, cur, sym);
    }
    for &k in ancestors(c, cur).iter() {
        if !top && k == o && cur != o { break; }
        if let Some(v) = const_get_at(c, k, sym) { return Ok(Some(v)); }
        if c.class(k).autoload.contains_key(&sym) {
            if define_only { if autoload_defined(c, k, sym) { return Ok(Some(NIL)); } continue; }
            if let Some(v) = do_autoload(c, k, sym)? { return Ok(Some(v)); }
        }
    }
    if top && c.class(cur).is_module {
        if let Some(v) = const_get_at(c, o, sym) { return Ok(Some(v)); }
        if c.class(o).autoload.contains_key(&sym) {
            if define_only { return Ok(autoload_defined(c, o, sym).then_some(NIL)); }
            return do_autoload(c, o, sym);
        }
    }
    Ok(None)
}
/// rb_mod_const_get / rb_mod_const_defined: a Symbol is one name; a String may be a path "A::B" / "::A".
fn const_path(c: &mut Ctx, slf: Value, a: &[Value], defined: bool) -> RV {
    let slf = crate::args::Fixed::class(slf).get();   // a class / module: non-moving space
    check_argc(c, a, 1, 2)?;
    let inherit = a.len() < 2 || a[1].truthy();
    let (name, is_sym, sval) = if a[0].is_sym() { (sym_bytes(a[0].as_sym()).to_vec(), true, a[0]) } else { let s = expect_str(c, a[0])?; (c.str_bytes(s).to_vec(), false, s) };
    if is_sym || !name.windows(2).any(|w| w == b"::") {
        if !is_const_name(&name) { return Err(wrong_const_name(c, slf, &name)); }
        let sym = if is_sym { sval.as_sym() } else { c.str_to_sym(sval).as_sym() };
        return match const_part(c, slf, sym, inherit, true, defined)? {
            Some(v) => {
                if !defined {
                    // the check may warn (Ruby code): v and slf parked
                    return c.park(2, |c, p| {
                        p.set(0, v); p.set(1, slf);
                        const_access_check(c, slf, sym, false)?;
                        if crate::builtins::ractor::multi() { crate::builtins::ractor::const_check(c, p.get(1), false, sym, p.get(0))?; }
                        Ok(p.get(0))
                    });
                }
                Ok(TRUE)
            }
            None if defined => Ok(FALSE),
            None => const_missing(c, slf, sym),
        };
    }
    let mut cur = slf;
    let mut rest: &[u8] = &name;
    let mut top = true;
    if rest.starts_with(b"::") { cur = c.vm().c_object.get(); rest = &rest[2..]; top = false; if rest.is_empty() { return Err(wrong_const_name(c, slf, &name)); } }
    let parts: Vec<&[u8]> = { let mut v = vec![]; let mut r = rest; loop { match r.windows(2).position(|w| w == b"::") { Some(i) => { v.push(&r[..i]); r = &r[i + 2..]; } None => { v.push(r); break; } } } v };
    for (i, p) in parts.iter().enumerate() {
        // a trailing "::" is a wrong name before this segment is looked up
        if i + 2 == parts.len() && parts[i + 1].is_empty() { return Err(wrong_const_name(c, slf, &name)); }
        if !is_const_name(p) { return Err(wrong_const_name(c, slf, if p.is_empty() { &name } else { p })); }
        if !is_class_or_module(cur) { return type_err(c, format!("{} does not refer to class/module", String::from_utf8_lossy(&name))); }
        let sym = intern(p);
        let last = i + 1 == parts.len();
        // cur is a class / module here (checked above): non-moving space
        let parent = crate::args::Fixed::class(cur).get();
        let nv = match const_part(c, parent, sym, inherit, top && i == 0, defined && last)? {
            Some(v) => v,
            None if defined => return Ok(FALSE),
            None => const_missing(c, parent, sym)?,
        };
        // the ractor check runs Ruby code: the constant's value (any object) parked
        cur = if !defined && crate::builtins::ractor::multi() {
            c.park(1, |c, p| { p.set(0, nv); crate::builtins::ractor::const_check(c, parent, false, sym, p.get(0))?; Ok(p.get(0)) })?
        } else { nv };
    }
    Ok(if defined { TRUE } else { cur })
}
cfa!(m_const_get, |c, a, _b| { const_path(c, a.recv().v(c), &a.vals(c), false) });
cfa!(m_const_defined, |c, a, _b| { const_path(c, a.recv().v(c), &a.vals(c), true) });
// rb_mod_const_source_location: [file, line] of the constant, [] for one defined in Rust, nil when undefined.
cfa!(m_const_source_location, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    let inherit = a.len() < 2 || a.arg(1).v(c).truthy();
    let name = if a.arg(0).v(c).is_sym() { sym_str(a.arg(0).v(c).as_sym()).to_string() } else { let s = expect_str(c, a.arg(0).v(c))?; String::from_utf8_lossy(c.str_bytes(s)).into_owned() };
    let bad = |c: &mut Ctx, p: &str| -> RV {
        let e = make_name_error(c, c.vm().c_name_error.get(), &format!("wrong constant name {}", p), Value::sym(intern(p.as_bytes())), a.recv().v(c))?;
        Err(raise_exc(c, e))
    };
    if a.arg(0).v(c).is_sym() && name.contains("::") { return bad(c, &name); }
    let parts: Vec<&str> = name.split("::").collect();
    // a Module (classes and modules never move)
    let mut cur; cur = a.recv().v(c);
    for (i, p) in parts.iter().enumerate() {
        if p.is_empty() { if i == 0 && parts.len() > 1 { cur = c.vm().c_object.get(); continue; } return bad(c, &name); }
        let b = p.as_bytes();
        if !(b[0].is_ascii_uppercase() || (b[0] >= 0x80 && p.chars().next().is_some_and(|ch| ch.is_uppercase()))) || !b.iter().all(|x| x.is_ascii_alphanumeric() || *x == b'_' || *x >= 0x80) { return bad(c, p); }
        let sym = intern(b);
        if !is_class_or_module(cur) { return type_err(c, format!("{} does not refer to class/module", name)); }
        if i + 1 < parts.len() {
            cur = if inherit { match const_get_inherit(c, cur, sym)? { Some(v) => v, None => const_missing(c, cur, sym)? } }
                  else { match const_get_at(c, cur, sym) { Some(v) => v, None => const_missing(c, cur, sym)? } };
            continue;
        }
        // classes and modules: non-moving space
        let mut list: Vec<crate::args::Fixed> = if inherit { ancestors(c, cur).iter().map(|&k| crate::args::Fixed::class(k)).collect() } else { vec![crate::args::Fixed::class(cur)] };
        if inherit && c.class(cur).is_module { list.push(crate::args::Fixed::class(c.vm().c_object.get())); }
        for k in list {
            let k = k.get();
            let loc = if c.class(k).consts.contains_key(&sym) { Some(c.class(k).const_loc_of(sym)) }
                else if c.class(k).autoload.contains_key(&sym) {
                    match autoload_state(c, k, sym) {
                        Autoload::Own(Some(_), l) => Some(l),
                        Autoload::Ready(_) | Autoload::Own(None, _) => Some(c.class(k).const_loc_of(sym)),
                        _ => None,
                    }
                } else { None };
            if let Some(loc) = loc {
                return Ok(match loc {
                    Some((f, l)) => { let fs = c.str_new(f.as_bytes()); c.ary_new_from(&[fs, Value::fix(l as i64)]) }
                    None => c.ary_new(),
                });
            }
        }
        return Ok(NIL);
    }
    Ok(NIL)
});
cfa!(m_const_set, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    let b = sym_bytes(n);
    if !is_const_name(b) {
        let e = make_name_error(c, c.vm().c_name_error.get(), &format!("wrong constant name {}", sym_str(n)), Value::sym(n), a.recv().v(c))?;
        return Err(raise_exc(c, e));
    }
    check_frozen(c, a.recv().v(c))?;
    if crate::builtins::ractor::multi() { crate::builtins::ractor::cdecl_check(c, a.arg(1).v(c))?; }
    const_set_here(c, a.recv().v(c), n, a.arg(1).v(c))?;
    Ok(a.arg(1).v(c))
});
cfa!(m_constants, |c, a, _b| { a.check_argc(c, 0, 1)?;
    let inherit = a.get(0).map(|v| v.v(c).truthy()).unwrap_or(true);
    let out = c.ary_new();
    let mut seen = std::collections::HashSet::new();
    let list: Vec<Value> = if inherit { ancestors(c, a.recv().v(c)).to_vec() } else { vec![a.recv().v(c)] };
    for k in list {
        if inherit && k == c.vm().c_object.get() && a.recv().v(c) != c.vm().c_object.get() { break; }
        for &n in c.class(k).const_order.clone().iter() {
            if c.class(k).consts.contains_key(&n) && !c.class(k).private_consts.contains(&n) && is_const_name(sym_bytes(n)) && seen.insert(n) { c.ary_push(out, Value::sym(n)); }
        }
        for (&n, _) in c.class(k).autoload.clone().iter() { if is_const_name(sym_bytes(n)) && seen.insert(n) { c.ary_push(out, Value::sym(n)); } }
    }
    Ok(out)
});
// Module.constants: with no argument, the constants of the caller's lexical scopes and Object's.
cfa!(m_s_constants, |c, a, b| {
    if !a.is_empty() || a.recv().v(c) != c.vm().c_module.get() { return m_constants::call(c, a.recv().v(c), &a.vals(c), b); }
    let mut scopes = vec![];
    let mut cr = c.caller_frame().map_or(std::ptr::null(), |f| f.cref());
    while let Some(r) = c.cref_ref(cr) { if !r.prev.is_null() { scopes.push(r.klass.get()); } cr = r.prev; }
    // the result (slot 0) and the list being merged (slot 1) parked: m_constants and ary_push are GC points
    c.park(2, |c, p| {
        let out = c.ary_new();
        p.set(0, out);
        let o = c.vm().c_object.get();
        for k in scopes {
            let l = m_constants::call(c, k, &[FALSE], Blk::NONE)?;
            p.set(1, l);
            for i in 0..c.ary_len(p.get(1)) { let v = c.ary_get(p.get(1), i); if !c.ary(p.get(0)).contains(&v) { c.ary_push(p.get(0), v); } }
        }
        let l = m_constants::call(c, o, &[], Blk::NONE)?;
        p.set(1, l);
        for i in 0..c.ary_len(p.get(1)) { let v = c.ary_get(p.get(1), i); if !c.ary(p.get(0)).contains(&v) { c.ary_push(p.get(0), v); } }
        Ok(p.get(0))
    })
});
cfa!(m_remove_const, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    check_frozen(c, a.recv().v(c))?;
    let removed = match c.class_mut(a.recv().v(c)).consts.remove(&n) {
        Some(v) => Some(v),
        None => c.class_mut(a.recv().v(c)).autoload.remove(&n).map(|_| NIL),   // an autoload: nil
    };
    if removed.is_some() && c.class(a.recv().v(c)).is_deprecated(n) { warn_deprecated_const(c, a.recv().v(c), n)?; }
    match removed {
        Some(v) => {
            let cd = c.class_mut(a.recv().v(c));
            if let Some(x) = cd.cx.as_mut() { x.deprecated.retain(|y| *y != n); x.const_loc.remove(&n); }
            cd.const_order.retain(|x| *x != n); cd.private_consts.retain(|x| *x != n);
            c.vm().const_serial.set(c.vm().const_serial.get() + 1);
            Ok(v)
        }
        None => {
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("constant {}::{} not defined", class_path(c, a.recv().v(c)), sym_str(n)), Value::sym(n), a.recv().v(c))?;
            Err(raise_exc(c, e))
        }
    }
});
cfa!(m_private_constant, |c, a, _b| { set_const_visi(c, a.recv().v(c), &a.vals(c), true) });
cfa!(m_public_constant, |c, a, _b| { set_const_visi(c, a.recv().v(c), &a.vals(c), false) });
fn set_const_visi(c: &mut Ctx, slf: Value, a: &[Value], private: bool) -> RV {
    let slf = crate::args::Fixed::class(slf).get();   // a class / module: non-moving space
    for &x in a {
        let n = to_sym_arg(c, x)?;
        if !c.class(slf).consts.contains_key(&n) && !c.class(slf).autoload.contains_key(&n) {
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("constant {}::{} not defined", class_path(c, slf), sym_str(n)), Value::sym(n), slf)?;
            return Err(raise_exc(c, e));
        }
        if !private { c.class_mut(slf).private_consts.retain(|x| *x != n); }
        else if !c.class(slf).private_consts.contains(&n) { c.class_mut(slf).private_consts.push(n); }
        CONST_VIS.store(true, std::sync::atomic::Ordering::Relaxed);
        c.vm().const_serial.set(c.vm().const_serial.get() + 1);
    }
    Ok(NIL)
}
pub fn private_ref_error(c: &mut Ctx, n: Sym) -> Result<Option<Esc>, Esc> {
    let Some((k, pn)) = PRIVATE_REF.take() else { return Ok(None) };
    if pn != n { return Ok(None); }
    let e = make_name_error(c, c.vm().c_name_error.get(), &format!("private constant {}::{} referenced", class_path(c, k), sym_str(n)), Value::sym(n), k)?;
    Ok(Some(raise_exc(c, e)))
}
/// name_err_mesg_to_str: a module is shown by its #name, else its #inspect (errors fall back to the path).
pub fn mesg_receiver_name(c: &mut Ctx, k: Value) -> String {
    // k is a module (no move)
    let r = crate::vm::with_esc_saved(c, |c, sv| {
        for m in [intern(b"name"), s::inspect] {
            match funcall(c, k, m, &[], std::ptr::null()) {
                Ok(v) if is_string(v) => return Some(String::from_utf8_lossy(c.str_bytes(v)).into_owned()),
                Ok(_) => {}
                Err(_) => sv.restore(c),
            }
        }
        None
    });
    r.unwrap_or_else(|| class_path(c, k))
}
cfa!(m_const_missing, |c, a, _b| {
    // a private constant referenced with a scope comes here first (rb_const_missing after private_const_reference)
    if a.arg(0).v(c).is_sym() { if let Some(e) = private_ref_error(c, a.arg(0).v(c).as_sym())? { return Err(e); } }
    // the name may be any object (rb_mod_const_missing formats it with %s)
    let ns = if a.arg(0).v(c).is_sym() { sym_str(a.arg(0).v(c).as_sym()).to_string() } else { to_rstring(c, a.arg(0).v(c))? };
    let msg = if a.recv().v(c) == c.vm().c_object.get() { format!("uninitialized constant {}", ns) } else { format!("uninitialized constant {}::{}", mesg_receiver_name(c, a.recv().v(c)), ns) };
    let e = make_name_error(c, c.vm().c_name_error.get(), &msg, a.arg(0).v(c), a.recv().v(c))?;
    Err(raise_exc(c, e))
});
/// rb_is_class_name: NameError naming the argument as given (a String stays a String).
pub fn check_cvar_name(c: &mut Ctx, n: Sym, slf: Value, orig: Value) -> Result<(), Esc> {
    let nb = sym_bytes(n);
    if nb.len() > 2 && nb.starts_with(b"@@") && !nb[2].is_ascii_digit() && nb[2..].iter().all(|x| x.is_ascii_alphanumeric() || *x == b'_' || *x >= 0x80) { return Ok(()); }
    let e = make_name_error(c, c.vm().c_name_error.get(), &format!("'{}' is not allowed as a class variable name", sym_str(n)), orig, slf)?;
    Err(raise_exc(c, e))
}
cfa!(m_cvar_get, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    check_cvar_name(c, n, a.recv().v(c), a.arg(0).v(c))?;
    if crate::builtins::ractor::multi() { crate::builtins::ractor::cvar_check(c, a.recv().v(c), n)?; }
    match crate::rt::cvar_lookup_checked(c, a.recv().v(c), n)? {
        Some((_, v)) => Ok(v),
        None => {
            let e = make_name_error(c, c.vm().c_name_error.get(), &format!("uninitialized class variable {} in {}", sym_str(n), class_path(c, a.recv().v(c))), Value::sym(n), a.recv().v(c))?;
            Err(raise_exc(c, e))
        }
    }
});
cfa!(m_cvar_set, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    let nb = sym_bytes(n);
    if !(nb.len() > 2 && nb.starts_with(b"@@") && !nb[2].is_ascii_digit() && nb[2..].iter().all(|x| x.is_ascii_alphanumeric() || *x == b'_' || *x >= 0x80)) {
        let e = make_name_error(c, c.vm().c_name_error.get(), &format!("'{}' is not allowed as a class variable name", sym_str(n)), a.arg(0).v(c), a.recv().v(c))?;
        return Err(raise_exc(c, e));
    }
    check_frozen(c, a.recv().v(c))?;
    if crate::builtins::ractor::multi() { crate::builtins::ractor::cvar_check(c, a.recv().v(c), n)?; }
    match crate::rt::cvar_lookup_checked(c, a.recv().v(c), n)? { Some((o, _)) => { c.class_mut(o).cvars.insert(n, a.arg(1).raw()); } None => { c.class_mut(a.recv().v(c)).cvars.insert(n, a.arg(1).raw()); } }
    Ok(a.arg(1).v(c))
});
cfa!(m_cvar_defined, |c, a, _b| {
    let n = to_sym_arg(c, a.arg(0).v(c))?;
    check_cvar_name(c, n, a.recv().v(c), a.arg(0).v(c))?;
    Ok(Value::bool(crate::rt::cvar_lookup(c, a.recv().v(c), n).is_some()))
});
cfa!(m_cvars, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    let inherit = a.get(0).is_none_or(|v| v.v(c).truthy());
    let out = c.ary_new();
    let anc = if inherit { ancestors(c, a.recv().v(c)).to_vec() } else { vec![a.recv().v(c)] };
    for &k in anc.iter() {
        let names: Vec<Sym> = c.class(k).cvars.keys().copied().collect();
        for n in names { if !c.ary(out).contains(&Value::sym(n)) { c.ary_push(out, Value::sym(n)); } }
    }
    Ok(out)
});
cfa!(m_freeze, |c, a, b| { k_freeze::call(c, a.recv().v(c), &a.vals(c), b) });
// Module#initialize: the block runs as module_eval.
cfa!(m_initialize, |c, a, b| {
    // a Class receiver is rb_class_initialize (CRuby master has no Class#initialize of its own)
    if uninit_class(c, a.recv().v(c)) { return c_initialize::call(c, a.recv().v(c), &a.vals(c), b); }
    // checked in its frame: the ArgumentError is Module#initialize's
    a.check_argc(c, 0, 0)?;
    if !b.is_null() { yield_with_self(c, b, &[a.recv().v(c)], a.recv().v(c), a.recv().v(c))?; }
    Ok(NIL)
});
cfa!(m_singleton_class_p, |c, _a, _b| { Ok(Value::bool(c.class(_a.recv().v(c)).is_singleton)) });
fn refinements_of(c: &mut Ctx, m: Value) -> Value {
    let m = crate::args::Fixed::class(m).get();   // a class / module: non-moving space
    let key = intern(b"__refinements");
    let l = ivar_get(c, m, key);
    if l != NIL { return l; }
    let l = c.ary_new();
    ivar_set_raw(c, m, key, l);
    l
}
cfa!(m_refine, |c, a, b| {
    let (slf, k) = (a.recv(), a.arg(0));
    if !is_class_or_module(k.v(c)) { return type_err(c, format!("wrong argument type {} (expected Class or Module)", class_name_for_err(c, k.v(c)))); }
    if b.is_null() { return arg_err(c, "no block given"); }
    let list = refinements_of(c, slf.v(c));
    let found = c.ary(list).iter().copied().find(|&r| c.class(r).attached == k.v(c));
    // parked: 0 the refinement module, 1 the Array of the active refinements; self and the class from their slots
    c.park(2, |c, q| {
    match found {
        Some(r) => q.set(0, r),
        None => {
            q.set(0, new_module(c));
            if let Some(rc) = const_get_at(c, c.vm().c_object.get(), intern(b"Refinement")) { obj_set_klass(q.get(0), rc); }
            let cd = c.class_mut(q.get(0));
            cd.refined = true; cd.attached = k.raw();
            ivar_set_raw(c, q.get(0), intern(b"__defined_at__"), slf.v(c));
            let list = refinements_of(c, slf.v(c));
            c.ary_push(list, q.get(0));
            // refine blocks run before see it too (a module's refinements are activated together)
            let act = ivar_get(c, slf.v(c), intern(b"__activated"));
            if act != NIL { for x in c.ary(act).to_vec() { if !c.ary(x).contains(&q.get(0)) { c.ary_push(x, q.get(0)); } } }
        }
    }
    // the body sees its module's refinements, this one included
    let Some(mut blk) = c.block_copy(b) else { return arg_err(c, "no block given") };
    let outer = cref_refinements(blk.cref);
    let list = refinements_of(c, slf.v(c));
    let mut v = if outer != NIL { c.ary(outer).to_vec() } else { vec![] };
    for &x in c.ary(list) { if !v.contains(&x) { v.push(x); } }
    q.set(1, c.ary_from_vec(v));
    if ivar_get(c, slf.v(c), intern(b"__activated")) == NIL { let n = c.ary_new(); ivar_set_raw(c, slf.v(c), intern(b"__activated"), n); }
    let act = ivar_get(c, slf.v(c), intern(b"__activated"));
    c.ary_push(act, q.get(1));
    let cr = new_cref(q.get(0), blk.cref);
    c.cref_set_refinements(cr, q.get(1));
    c.set_refinements_on();
    // the copy was taken before the allocations above: the block's self / env again from the caller's
    if let Some(now) = c.block_copy(b) { blk = now; }
    blk.cref = cr;
    let r = q.get(0);
    yield_with_self(c, &blk, &[r], r, r)?;
    Ok(q.get(0))
    })
});
/// rb_top_main_class: the wrapper module in a wrapped load, else Object.
fn top_main_class(c: &mut Ctx, method: &str) -> RV {
    let w = crate::builtins::kernel::top_wrapper();
    if w == NIL { return Ok(c.vm().c_object.get()); }
    if c.vm().verbose.get() == TRUE { crate::builtins::kernel::gvar_warn(c, &format!("main.{} in the wrapped load is effective only in wrapper module", method), false)?; }
    Ok(w)
}
// main.using: only at the top level (of a wrapped load too).
cfa!(top_using, |c, a, b| {
    let cr = caller_cref(c);
    let next = c.cref_ref(cr).map_or(std::ptr::null(), |x| x.prev);
    let next = if crate::builtins::kernel::top_wrapper() != NIL { c.cref_ref(next).map_or(std::ptr::null(), |x| x.prev) } else { next };
    if !next.is_null() || c.caller_frame().is_some_and(|f| f.kind == FK_METHOD) {
        return err(c, c.vm().c_runtime_error.get(), "main.using is permitted only at toplevel");
    }
    m_using::call(c, a.recv().v(c), &a.vals(c), b)
});
// `using mod`: the caller's cref is replaced by a copy that has mod's refinements activated.
cfa!(m_using, |c, a, _b| {
    let m = a.arg(0);
    if !is_class_or_module(m.v(c)) || !c.class(m.v(c)).is_module { return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, m.v(c)))); }
    let Some(pkind) = c.caller_frame().map(|f| f.kind) else { return Ok(a.recv().v(c)) };
    if pkind == FK_METHOD { return err(c, c.vm().c_runtime_error.get(), "Module#using is not permitted in methods"); }
    if c.caller_frame().is_some_and(|f| f.fp[0].get() != a.recv().v(c)) { return err(c, c.vm().c_runtime_error.get(), "Module#using is not called on self"); }
    let old = caller_cref(c);
    let outer = cref_refinements(old);
    let mut v = if outer != NIL && is_array(outer) { c.ary(outer).to_vec() } else { vec![] };
    for &anc in ancestors(c, m.v(c)).iter().rev() {
        let l = ivar_get(c, anc, intern(b"__refinements"));
        if l == NIL { continue; }
        for &x in c.ary(l) { v.retain(|&y| y != x); v.push(x); }
    }
    let active = c.ary_from_vec(v);
    let (klass, prev) = match c.cref_ref(old) { None => (c.vm().c_object.get(), std::ptr::null()), Some(o) => (o.klass.get(), o.prev) };
    let cr = new_cref(klass, prev);
    c.cref_set_refinements(cr, active);
    c.set_caller_cref(cr);
    c.set_refinements_on();
    bump_method_serial();
    Ok(a.recv().v(c))
});
/// The refinements active at the caller, in CRuby's cref table order: refined classes by first activation,
/// each class's refinements latest first.  Refinements are Values the caller reads out again before any GC point.
fn used_refinements_ordered(c: &mut Ctx) -> Vec<Value> {
    let r = cref_refinements(caller_cref(c));
    let mut flat: Vec<Value> = vec![];
    if r != NIL { for &x in c.ary(r).iter() { if !flat.contains(&x) { flat.push(x); } } }
    let mut classes: Vec<Value> = vec![];
    for &x in &flat { let t = c.class(x).attached; if !classes.contains(&t) { classes.push(t); } }
    let mut out = vec![];
    for k in classes { for &x in flat.iter().rev() { if c.class(x).attached == k { out.push(x); } } }
    out
}
// Module.used_refinements: the refinements active where it is called.
cfa!(m_s_used_refinements, |c, _a, _b| {
    let v = used_refinements_ordered(c);
    Ok(c.ary_from_vec(v))
});
// Module.used_modules: the modules those refinements were defined in, once each.
cfa!(m_s_used_modules, |c, _a, _b| {
    let v = used_refinements_ordered(c);
    let mut mods: Vec<Value> = vec![];
    for x in v { let m = ivar_get(c, x, intern(b"__defined_at__")); if m != NIL && !mods.contains(&m) { mods.push(m); } }
    Ok(c.ary_from_vec(mods))
});
cfa!(m_refinements, |c, _a, _b| {
    let l = ivar_get(c, _a.recv().v(c), intern(b"__refinements"));
    Ok(if l == NIL { c.ary_new() } else { c.ary_from_vec(c.ary(l).to_vec()) })
});
cfa!(refinement_target, |c, _a, _b| { Ok(c.class(_a.recv().v(c)).attached) });
// Refinement#import_methods: copies of the modules' Ruby-defined methods.
cfa!(refinement_import_methods, |c, a, _b| {
    if a.is_empty() { return argc_err(c, 0, 1, -1); }
    for i in 0..a.len() {
        let m = a.arg(i);
        if !is_class_or_module(m.v(c)) || !c.class(m.v(c)).is_module { return type_err(c, format!("wrong argument type {} (expected Module)", class_name_for_err(c, m.v(c)))); }
        if ancestors(c, m.v(c)).len() > 1 {
            let msg = format!("{} has ancestors, but Refinement#import_methods doesn't import their methods", class_path(c, m.v(c)));
            crate::builtins::kernel::gvar_warn(c, &msg, false)?;
        }
    }
    for i in 0..a.len() {
        let m = a.arg(i);
        let mt: Vec<(Sym, *const MethodEntry)> = c.class(m.v(c)).mtbl.iter().map(|(a, b)| (*a, *b)).collect();
        for (name, me) in mt {
            let Some(me) = me_copy(c, me) else { continue };
            match me.kind {
                MKind::Iseq(_) | MKind::Bmethod | MKind::AttrReader(_) | MKind::AttrWriter(_) => {
                    // the copies run under the refine block's scope (its refinements are active)
                    let cref = if c.caller_frame().is_none() { me.cref } else { caller_cref(c) };
                    let n = new_me_cref_body(name, a.recv().v(c), me.visi.get(), me.kind, cref, me.body.get());
                    crate::rt::note_redefinition(c, a.recv().v(c), name);
                    define_user_method(c, a.recv().v(c), name, n)?;
                }
                _ => return arg_err(c, format!("Can't import method which is not defined with Ruby code: {}#{}", class_path(c, m.v(c)), sym_str(name))),
            }
        }
    }
    Ok(a.recv().v(c))
});
cfa!(m_attached_object, |c, _a, _b| {
    if !c.class(_a.recv().v(c)).is_singleton { return type_err(c, format!("'{}' is not a singleton class", class_path(c, _a.recv().v(c)))); }
    Ok(c.class(_a.recv().v(c)).attached)
});

// ---- Class ----------------------------------------------------------------------------------

pub fn alloc_instance(c: &mut Ctx, klass: Value) -> RV { alloc_instance_x::<false>(c, klass) }
/// STRICT: Class#allocate itself (Class, Struct and Data have no allocator there)
#[inline(always)]
fn alloc_instance_x<const STRICT: bool>(c: &mut Ctx, klass: Value) -> RV {
    let klass = crate::args::Fixed::class(klass).get();   // a class / module: non-moving space
    let cd = c.class(klass);
    if cd.is_singleton { return type_err(c, "can't create instance of singleton class"); }
    Ok(match cd.alloc {
        AllocKind::Object | AllocKind::Exception => {
            if STRICT && cd.name.is_some_and(|n| { let b = c.str_bytes(n); (b.len() == 4 && b == b"Data") || (b.len() == 6 && klass == c.vm().c_struct.get()) }) { return no_allocator_err(c, klass); }
            new_object(c, klass)
        }
        AllocKind::String => c.alloc(klass, Body::String(RString::new(crate::sbuf::SBuf::new(), ENC_BINARY))),
        AllocKind::Array => c.alloc(klass, Body::Array(crate::avec::AVec::new())),
        AllocKind::Hash => { let h = c.hash_new(); obj_set_klass(h, klass); h }
        AllocKind::Range => c.alloc(klass, Body::Range(NIL, NIL, false)),
        // rb_class_s_alloc: no superclass until Class#initialize
        AllocKind::Class => { if STRICT { return no_allocator_err(c, klass); } new_class(c, NIL) }
        AllocKind::Module => { let m = new_module(c); obj_set_klass(m, klass); m }
        AllocKind::Proc | AllocKind::None => {
            if let Some(v) = crate::builtins::alloc_data(c, klass)? { return Ok(v); }
            // a Class#dup / #clone of a data class: its allocator is the original's
            let (mut k, key) = (klass, intern(b"__alloc_of"));
            while k != NIL {
                let o = ivar_get(c, k, key);
                if o != NIL { if let Some(v) = crate::builtins::alloc_data(c, o)? { obj_set_klass(v, klass); return Ok(v); } break; }
                k = c.class(k).superclass;
            }
            return type_err(c, format!("allocator undefined for {}", class_path(c, klass)));
        }
    })
}

// CRuby 4.1 has no uninitialized classes (Class.new allocates through alloc_instance); Struct and Data have no allocator.
// Data is defined by the prelude (lazy constant): found by its name. The checks ride alloc_instance's own class read
// (a separate one cost +30 instructions per Foo.allocate).
cfa!(c_allocate, |c, _a, _b| { alloc_instance_x::<true>(c, _a.recv().v(c)) });
// out of line: keeps the format! off the Class#allocate path
#[cold]
#[inline(never)]
fn no_allocator_err(c: &mut Ctx, k: Value) -> RV {
    let k = crate::args::Fixed::class(k).get();
    let m = format!("allocator undefined for {}", class_path(c, k));
    type_err(c, m)
}
cfa!(c_new, |c, a, b| {
    // the class does not move (non-moving space)
    let slf = crate::args::Fixed::class(a.recv().raw());
    if uninit_class(c, slf.v(c)) { return type_err(c, "can't instantiate uninitialized class"); }
    // looked up before allocating: allocating a class (Class.new) moves the hierarchy serial, which a lookup after pays for
    let me = lookup_method(c, slf.v(c), s::initialize);
    let o = alloc_instance(c, slf.v(c))?;
    debug_assert!(class_of(o) == slf.v(c));
    // the new object in a slot while #initialize runs; the arguments are read from theirs (the allocation may have moved them)
    c.park(1, |c, p| {
        p.set(0, o);
        let kw = kw_arg(c, &a.vals(c)).is_some();
        match me_kind(c, me) {
            Some(MKind::Cfunc(..)) if me == c.vm().ids.bo_init.get() => {
                if !a.is_empty() && c.class(slf.v(c)).alloc == AllocKind::Object && me_owner(c, me) == c.vm().c_basic_object.get() {
                    return crate::vm::cfunc_arity_err(c, me, std::ptr::null(), a.len(), 0);   // inside BasicObject#initialize's frame
                }
                return Ok(p.get(0));
            }
            Some(MKind::Iseq(is)) if !kw && trace_mask() & EV_CALLS == 0 => {
                let done = c.with_iseq(is, |c, is| -> Result<bool, Esc> {
                    let Some(is) = is else { return Ok(false) };
                    if !(is.lead_only && is.params.lead.len() == a.len()) { return Ok(false); }
                    // initialize with only required params: call it directly
                    let base = c.top();
                    stack_check(c, a.len() + 4)?;
                    for i in 0..a.len() { base[2 + i].set(a.arg(i).v(c)); }
                    c.set_sp(base, 2 + a.len());
                    let r = invoke_iseq_simple(c, me, is, p.get(0), base, a.len() as u32, b);
                    c.set_sp(base, 0);
                    r?;
                    Ok(true)
                })?;
                if done { return Ok(p.get(0)); }
            }
            // a builtin initialize (Hash's, Class's, ...): the entry found here, without a second lookup
            Some(MKind::Cfunc(..)) => { crate::builtins::enum_native::call_me(c, me, p.get(0), s::initialize, &a.vals(c), b)?; return Ok(p.get(0)); }
            _ => {}
        }
        funcall_kw(c, p.get(0), s::initialize, &a.vals(c), b, kw)?;
        Ok(p.get(0))
    })
});
/// A class from Class.allocate (no superclass yet).
fn uninit_class(c: &Ctx, k: Value) -> bool { let cd = c.class(k); cd.superclass == NIL && !cd.is_module && !cd.is_singleton && k != c.vm().c_basic_object.get() }
cfa!(c_superclass, |c, _a, _b| {
    if uninit_class(c, _a.recv().v(c)) { return type_err(c, "uninitialized class"); }
    let mut s = c.class(_a.recv().v(c)).superclass;
    while s != NIL && c.class(s).is_module { s = c.class(s).superclass; }
    Ok(s)
});
cfa!(c_subclasses, |c, _a, _b| {
    let v: Vec<Value> = c.class(_a.recv().v(c)).subclasses.iter().rev().copied().filter(|&k| !c.class(k).is_singleton).collect();
    Ok(c.ary_from_vec(v))
});
cfa!(c_inherited, |_c, _a, _b| { Ok(NIL) });
// Class#initialize: every class saruby has is made initialized (Class.new does not call this).
// rb_class_initialize: an allocated class gets its superclass (Object by default), then inherited and the block.
cfa!(c_initialize, |c, a, b| {
    a.check_argc(c, 0, 1)?;
    if !uninit_class(c, a.recv().v(c)) { return type_err(c, "already initialized class"); }
    let sup = if a.is_empty() { c.vm().c_object.get() } else { a.arg(0).v(c) };
    if !is_class_or_module(sup) || c.class(sup).is_module { return type_err(c, format!("superclass must be an instance of Class (given an instance of {})", class_name_for_err(c, sup))); }
    if c.class(sup).is_singleton { return type_err(c, "can't make subclass of singleton class"); }
    if sup == c.vm().c_class.get() { return type_err(c, "can't make subclass of Class"); }
    init_class(c, a.recv().v(c), sup);
    call_inherited(c, sup, a.recv().v(c))?;
    if !b.is_null() { yield_with_self(c, b, &[a.recv().v(c)], a.recv().v(c), a.recv().v(c))?; }
    Ok(NIL)
});

cfa!(main_to_s, |c, _a, _b| Ok(c.str_new(b"main")));
// the receiver is main, the method acts on Object (or the class main includes into): rooted here for the slots entry
cfa!(top_include, |c, a, b| { let k = top_main_class(c, "include")?; crate::args::rooted(c, k, |c, ks| m_include::slots(c, ks, a.slots(), b)) });
cfa!(top_define_method, |c, a, b| { let k = c.vm().c_object.get(); crate::args::rooted(c, k, |c, ks| m_define_method::slots(c, ks, a.slots(), b)) });
/// Method identities object::init records (Vm.ids).
pub struct InitIds { pub bo_init: *const MethodEntry, pub bo_eq: *const MethodEntry, pub kernel_hash: *const MethodEntry, pub m_eqq: *const MethodEntry, pub c_new: *const MethodEntry }

/// Boot: BasicObject / Kernel / Module / Class methods.
pub fn init(c: &mut Ctx) -> InitIds {
    let vmr = c.vm();
    let bo = vmr.c_basic_object.get();
    define_private_cfunc(c, bo, "initialize", bo_initialize, -1);
    let id_bo_init = search_method(c, bo, s::initialize);
    define_cfunc(c, bo, "==", bo_eq, 1);
    let id_bo_eq = search_method(c, bo, s::eq);
    define_cfunc(c, bo, "equal?", bo_eq, 1);
    define_cfunc(c, bo, "!", bo_not, 0);
    define_cfunc(c, bo, "!=", bo_neq, 1);
    define_cfunc(c, bo, "__id__", bo_id, 0);
    define_cfunc(c, bo, "__send__", bo_send, -1);
    define_cfunc(c, bo, "instance_eval", bo_instance_eval, -1);
    define_cfunc(c, bo, "instance_exec", bo_instance_exec, -1);
    define_private_cfunc(c, bo, "method_missing", bo_method_missing, -1);
    define_private_cfunc(c, bo, "singleton_method_added", bo_singleton_method_added, -1);
    define_private_cfunc(c, bo, "singleton_method_removed", bo_singleton_method_added, -1);
    define_private_cfunc(c, bo, "singleton_method_undefined", bo_singleton_method_added, -1);

    let k = vmr.m_kernel.get();
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, k, n, f, a);
    d(c, "class", k_class, 0);
    d(c, "singleton_class", k_singleton_class, 0);
    d(c, "frozen?", k_frozen, 0);
    d(c, "freeze", k_freeze, 0);
    d(c, "nil?", k_nil_p, 0);
    d(c, "===", k_eqq, 1);
    // Kernel#=~ is gone (4.0); NilClass#=~ is in core.rb
    d(c, "!~", k_nmatch, 1);
    d(c, "<=>", k_cmp, 1);
    d(c, "eql?", k_eql, 1);
    d(c, "to_s", k_to_s, 0);
    d(c, "inspect", k_inspect, 0);
    d(c, "is_a?", k_is_a, 1);
    d(c, "kind_of?", k_is_a, 1);
    d(c, "instance_of?", k_instance_of, 1);
    d(c, "respond_to?", k_respond_to, -1);
    define_private_cfunc(c, k, "respond_to_missing?", k_respond_to_missing, 2);
    d(c, "instance_variable_get", k_ivar_get, 1);
    d(c, "instance_variable_set", k_ivar_set, 2);
    d(c, "instance_variable_defined?", k_ivar_defined, 1);
    d(c, "instance_variables", k_ivars, 0);
    d(c, "remove_instance_variable", k_remove_ivar, 1);
    d(c, "tap", k_tap, 0);
    d(c, "then", k_then, 0);
    alias_builtin(c, k, "yield_self", "then");
    d(c, "itself", k_itself, 0);
    d(c, "dup", k_dup, 0);
    d(c, "clone", k_clone, -1);
    define_private_cfunc(c, k, "instance_variables_to_inspect", k_ivars_to_inspect, 0);
    define_private_cfunc(c, k, "initialize_copy", k_init_copy, 1);
    define_private_cfunc(c, k, "initialize_dup", k_init_dup, 1);
    define_private_cfunc(c, k, "initialize_clone", k_init_dup, -1);
    d(c, "extend", k_extend, -1);
    d(c, "display", k_display, -1);
    d(c, "hash", k_hash, 0);
    let id_kernel_hash = search_method(c, k, s::hash);
    d(c, "object_id", bo_id, 0);
    d(c, "send", bo_send, -1);
    d(c, "public_send", k_public_send, -1);
    d(c, "methods", k_methods, -1);
    d(c, "public_methods", k_public_methods, -1);
    d(c, "private_methods", k_private_methods, -1);
    d(c, "protected_methods", k_protected_methods, -1);
    d(c, "singleton_methods", k_singleton_methods, -1);
    d(c, "method", k_method, 1);
    d(c, "public_method", k_public_method, 1);
    d(c, "singleton_method", k_singleton_method, 1);
    d(c, "define_singleton_method", k_define_singleton_method, -1);
    d(c, "enum_for", k_enum_for, -1);
    d(c, "to_enum", k_enum_for, -1);

    let m = vmr.c_module.get();
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, m, n, f, a);
    d(c, "alias_method", m_alias_method, -1);
    d(c, "undef_method", m_undef_method, -1);
    d(c, "remove_method", m_remove_method, -1);
    d(c, "attr_reader", m_attr_reader, -1);
    d(c, "attr_writer", m_attr_writer, -1);
    d(c, "attr_accessor", m_attr_accessor, -1);
    d(c, "attr", m_attr, -1);
    define_private_cfunc(c, m, "private", m_private, -1);
    define_private_cfunc(c, m, "public", m_public, -1);
    define_private_cfunc(c, m, "protected", m_protected, -1);
    define_private_cfunc(c, m, "module_function", m_module_function, -1);
    d(c, "private_class_method", m_private_class_method, -1);
    d(c, "public_class_method", m_public_class_method, -1);
    d(c, "define_method", m_define_method, -1);
    d(c, "instance_method", m_instance_method, 1);
    d(c, "public_instance_method", m_public_instance_method, 1);
    d(c, "method_defined?", m_method_defined, -1);
    d(c, "public_method_defined?", m_public_method_defined, -1);
    d(c, "private_method_defined?", m_private_method_defined, -1);
    d(c, "protected_method_defined?", m_protected_method_defined, -1);
    d(c, "instance_methods", m_instance_methods, -1);
    d(c, "public_instance_methods", m_public_instance_methods, -1);
    d(c, "private_instance_methods", m_private_instance_methods, -1);
    d(c, "protected_instance_methods", m_protected_instance_methods, -1);
    d(c, "name", m_name, 0);
    d(c, "set_temporary_name", m_set_temporary_name, 1);
    d(c, "to_s", m_to_s, 0);
    alias_builtin(c, m, "inspect", "to_s");
    d(c, "===", m_eqq, 1);
    let id_m_eqq = search_method(c, m, s::eqq);
    d(c, "<", m_lt, 1);
    d(c, "<=", m_le, 1);
    d(c, ">", m_gt, 1);
    d(c, ">=", m_ge, 1);
    d(c, "<=>", m_cmp, 1);
    d(c, "ancestors", m_ancestors, 0);
    d(c, "include", m_include, -1);
    d(c, "prepend", m_prepend, -1);
    define_private_cfunc(c, m, "append_features", m_append_features, 1);
    define_private_cfunc(c, m, "prepend_features", m_prepend_features, 1);
    define_private_cfunc(c, m, "extend_object", m_extend_object, 1);
    define_private_cfunc(c, m, "included", m_hook_noop, 1);
    define_private_cfunc(c, m, "extended", m_hook_noop, 1);
    define_private_cfunc(c, m, "prepended", m_hook_noop, 1);
    define_private_cfunc(c, m, "method_added", m_hook_noop, 1);
    define_private_cfunc(c, m, "method_removed", m_hook_noop, 1);
    define_private_cfunc(c, m, "method_undefined", m_hook_noop, 1);
    define_private_cfunc(c, m, "const_added", m_hook_noop, 1);
    d(c, "include?", m_include_p, 1);
    d(c, "included_modules", m_included_modules, 0);
    d(c, "class_eval", m_class_eval, -1);
    d(c, "module_eval", m_class_eval, -1);
    d(c, "class_exec", m_class_exec, -1);
    d(c, "module_exec", m_class_exec, -1);
    d(c, "const_get", m_const_get, -1);
    d(c, "const_set", m_const_set, 2);
    d(c, "const_source_location", m_const_source_location, -1);
    d(c, "const_defined?", m_const_defined, -1);
    d(c, "constants", m_constants, -1);
    define_private_cfunc(c, m, "remove_const", m_remove_const, 1);
    d(c, "private_constant", m_private_constant, -1);
    d(c, "public_constant", m_public_constant, -1);
    d(c, "const_missing", m_const_missing, 1);
    d(c, "class_variable_get", m_cvar_get, 1);
    d(c, "class_variable_set", m_cvar_set, 2);
    d(c, "class_variable_defined?", m_cvar_defined, 1);
    d(c, "class_variables", m_cvars, -1);
    d(c, "freeze", m_freeze, 0);
    d(c, "==", bo_eq, 1);
    d(c, "singleton_class?", m_singleton_class_p, 0);
    define_private_cfunc(c, m, "refine", m_refine, 1);
    define_private_cfunc(c, m, "using", m_using, 1);
    d(c, "refinements", m_refinements, 0);
    let rf = define_class(c, "Refinement", vmr.c_module.get());
    define_cfunc(c, rf, "target", refinement_target, 0);
    define_private_cfunc(c, rf, "import_methods", refinement_import_methods, -1);
    for n in ["extend_object", "append_features", "prepend_features"] { undef_method(c, rf, intern(n.as_bytes())).expect("Module's method"); }
    define_singleton_cfunc(c, m, "used_refinements", m_s_used_refinements, 0);
    define_singleton_cfunc(c, m, "used_modules", m_s_used_modules, 0);
    define_cfunc(c, vmr.c_class.get(), "attached_object", m_attached_object, 0);
    define_singleton_cfunc(c, m, "constants", m_s_constants, -1);

    let kc = vmr.c_class.get();
    for n in ["module_function", "extend_object", "append_features", "prepend_features", "refine"] { undef_method(c, kc, intern(n.as_bytes())).expect("Module's method"); }
    // Class#dup / #clone are Class's own entries in CRuby (they copy through Module#initialize_copy)
    define_cfunc(c, kc, "dup", k_dup, 0);
    define_cfunc(c, kc, "clone", k_clone, -1);
    define_cfunc(c, kc, "allocate", c_allocate, 0);
    define_cfunc(c, kc, "new", c_new, -1);
    let id_c_new = search_method(c, kc, crate::symbol::intern_str("new"));
    define_cfunc(c, kc, "superclass", c_superclass, 0);
    define_cfunc(c, kc, "subclasses", c_subclasses, 0);
    define_private_cfunc(c, kc, "inherited", c_inherited, 1);
    define_private_cfunc(c, vmr.c_module.get(), "initialize", m_initialize, -1);
    // Class.new / Module.new are Class#new: allocate, then #initialize (rb_class_initialize / rb_mod_initialize)
    define_singleton_cfunc(c, kc, "allocate", c_allocate, 0);
    // Module.allocate (and a Module subclass's): undefined, as rb_undef_alloc_func + rb_undef_method(Module singleton)
    let msk = singleton_class(c, vmr.c_module.get());
    define_method_me(c, msk, intern(b"allocate"), new_me(intern(b"allocate"), msk, VISI_PUBLIC, MKind::Undef));

    let main = vmr.main_obj.get();
    define_singleton_cfunc(c, main, "to_s", main_to_s, 0);
    define_singleton_cfunc(c, main, "inspect", main_to_s, 0);
    let sk = singleton_class(c, main);
    define_private_cfunc(c, sk, "private", top_private, -1);
    define_private_cfunc(c, sk, "public", top_public, -1);
    define_private_cfunc(c, sk, "include", top_include, -1);
    define_private_cfunc(c, sk, "define_method", top_define_method, -1);
    define_private_cfunc(c, sk, "using", top_using, 1);
    InitIds { bo_init: id_bo_init, bo_eq: id_bo_eq, kernel_hash: id_kernel_hash, m_eqq: id_m_eqq, c_new: id_c_new }
}
