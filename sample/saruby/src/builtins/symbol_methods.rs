// Symbol.
#![forbid(unsafe_code)]
use crate::array::*;
use crate::builtins::kernel::*;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::string::*;
use crate::symbol::sym_bytes;
use crate::value::*;
use crate::vm::*;
use crate::args::Rooted;
use crate::{cfa, cfa_pairs};

/// The encoding of a symbol's String: its own (crate::symbol::intern_enc), else US-ASCII or UTF-8.
pub fn sym_encoding(s: crate::value::Sym) -> u8 {
    if let Some(e) = crate::symbol::sym_enc(s) { return e; }
    if is_ascii(sym_bytes(s)) { ENC_ASCII } else { ENC_UTF8 }
}
pub fn sym_str_v(c: &mut Ctx, v: Value) -> Value { let s = v.as_sym(); c.str_new_enc(sym_bytes(s), sym_encoding(s)) }

cfa!(sym_to_s, |c, a, _b| { let k = a.recv().v(c).as_sym(); Ok(c.str_new_chilled(sym_bytes(k), sym_encoding(k), crate::object::FL_CHILLED_SYM)) });
cfa!(sym_name, |c, a, _b| Ok(sym_name_str(c, a.recv().v(c))));
/// Symbol#name: the frozen name, made once and held by vm.sym_names (rb_sym2str; a root, non-moving)
pub fn sym_name_str(c: &mut Ctx, s: Value) -> Value {
    let k = s.as_sym();
    if let Some(&v) = c.vm().sym_names.borrow().get(&k) { return v; }
    let v = sym_str_v(c, s); obj_set_flags(v, FL_FROZEN);
    let v = crate::gc::fixed(c, v);
    c.vm().sym_names.borrow_mut().insert(k, v);
    v
}
cfa!(sym_inspect, |c, a, _b| {
    let k = a.recv().v(c).as_sym();
    let e = crate::symbol::sym_enc(k).unwrap_or(ENC_UTF8);
    let (r, re) = crate::string::sym_inspect(sym_bytes(k), e);
    Ok(c.str_new_enc(&r, re))
});
cfa!(sym_to_proc, |c, a, _b| crate::builtins::proc::sym_to_proc(c, a.recv().v(c)));
cfa!(sym_eq, |c, a, _b| Ok(Value::bool(a.recv().v(c) == a.arg(0).v(c))));
cfa!(sym_to_sym, |c, a, _b| Ok(a.recv().v(c)));
cfa!(sym_length, |c, a, b| {
    let k = a.recv().v(c).as_sym();
    if crate::symbol::sym_enc(k).is_some() { return via_str(c, a.recv().v(c), crate::builtins::string_methods::s_length, a, b); }
    Ok(Value::fix(utf8_len(sym_bytes(k)) as i64))
});
cfa!(sym_cmp, |c, a, _b| {
    if !a.arg(0).v(c).is_sym() { return Ok(NIL); }
    Ok(Value::fix(sym_bytes(a.recv().v(c).as_sym()).cmp(sym_bytes(a.arg(0).v(c).as_sym())) as i64))
});
// String's builtin, not a dispatch: Symbol#upcase must not see a user's String#upcase (CRuby)
fn via_str(c: &mut Ctx, s: Value, f: crate::vm::CFunc, a: crate::args::Args<'_>, b: Blk) -> RV {
    // f's receiver has no staged slot: the frozen name, which sym_names holds (CRuby's rb_sym2str); the arguments read
    // after it is made
    let st = sym_name_str(c, s);
    f(c, st, &a.vals(c), b)
}
cfa!(sym_upcase, |c, a, b| { let r = via_str(c, a.recv().v(c), crate::builtins::string_methods::s_upcase, a, b)?; Ok(c.str_to_sym(r)) });
cfa!(sym_downcase, |c, a, b| { let r = via_str(c, a.recv().v(c), crate::builtins::string_methods::s_downcase, a, b)?; Ok(c.str_to_sym(r)) });
cfa!(sym_capitalize, |c, a, b| { let r = via_str(c, a.recv().v(c), crate::builtins::string_methods::s_capitalize, a, b)?; Ok(c.str_to_sym(r)) });
cfa!(sym_swapcase, |c, a, b| { let r = via_str(c, a.recv().v(c), crate::builtins::string_methods::s_swapcase, a, b)?; Ok(c.str_to_sym(r)) });
cfa!(sym_succ, |c, a, b| { let r = via_str(c, a.recv().v(c), crate::builtins::string_methods::s_succ, a, b)?; Ok(c.str_to_sym(r)) });
cfa!(sym_aref, |c, a, b| via_str(c, a.recv().v(c), crate::builtins::string_methods::s_aref, a, b));
cfa!(sym_start_with, |c, a, b| via_str(c, a.recv().v(c), crate::builtins::string_methods::s_start_with, a, b));
cfa!(sym_end_with, |c, a, b| via_str(c, a.recv().v(c), crate::builtins::string_methods::s_end_with, a, b));
cfa!(sym_match, |c, a, b| via_str(c, a.recv().v(c), crate::builtins::string_methods::s_match_op, a, b));
cfa!(sym_match_m, |c, a, b| via_str(c, a.recv().v(c), crate::builtins::string_methods::s_match, a, b));
cfa!(sym_match_p, |c, a, b| { a.check_argc(c, 1, 2)?; via_str(c, a.recv().v(c), crate::builtins::string_methods::s_match_p, a, b) });
cfa!(sym_empty, |c, a, _b| Ok(Value::bool(sym_bytes(a.recv().v(c).as_sym()).is_empty())));
cfa!(sym_casecmp, |c, a, b| { if !a.arg(0).v(c).is_sym() { return Ok(NIL); } { let st = sym_name_str(c, a.recv().v(c)); crate::args::rooted(c, st, |c, st| { let o = sym_name_str(c, a.arg(0).v(c)); crate::builtins::string_methods::s_casecmp(c, st.get(), &[o], b) }) } });
cfa!(sym_casecmp_p, |c, a, b| { if !a.arg(0).v(c).is_sym() { return Ok(NIL); } { let st = sym_name_str(c, a.recv().v(c)); crate::args::rooted(c, st, |c, st| { let o = sym_name_str(c, a.arg(0).v(c)); crate::builtins::string_methods::s_casecmp_p(c, st.get(), &[o], b) }) } });
cfa!(sym_all, |c, a, _b| {
    c.park(1, |c, p| {
        p.set(0, c.ary_new());
        for i in 1..crate::symbol::all_count() { c.ary_push(p.get(0), Value::sym(Sym(i as u32))); }
        Ok(p.get(0))
    })
});
cfa!(sym_encoding_m, |c, a, _b| crate::builtins::misc::encoding_value(c, sym_encoding(a.recv().v(c).as_sym())));

// nil / true / false #to_s: one frozen US-ASCII String each (rb_cNilClass_to_s ...)
static NIL_S: crate::heap::Global = crate::heap::Global::new();
static TRUE_S: crate::heap::Global = crate::heap::Global::new();
static FALSE_S: crate::heap::Global = crate::heap::Global::new();
cfa!(special_to_s, |c, a, _b| { let s = a.recv().read(c); Ok(if s.v() == NIL { NIL_S.get(c) } else if s.v() == TRUE { TRUE_S.get(c) } else { FALSE_S.get(c) }) });
cfa!(nil_inspect, |c, a, _b| Ok(c.str_new_enc(b"nil", ENC_ASCII)));
pub fn init(c: &mut Ctx, _k: Value) {
    cfa_pairs!(sym_to_s, sym_name, sym_inspect, sym_to_proc, sym_eq, sym_to_sym, sym_length, sym_cmp, sym_upcase, sym_downcase, sym_capitalize, sym_swapcase, sym_succ, sym_aref, sym_start_with, sym_end_with, sym_match, sym_match_m, sym_match_p, sym_empty, sym_casecmp, sym_casecmp_p, sym_all, sym_encoding_m, special_to_s, nil_inspect);
    for (g, t) in [(&NIL_S, &b""[..]), (&TRUE_S, b"true"), (&FALSE_S, b"false")] { let v = c.str_new_enc(t, ENC_ASCII); obj_set_flags(v, crate::object::FL_FROZEN); g.set(c, v); }
    for kk in [c.vm().c_nil.get(), c.vm().c_true.get(), c.vm().c_false.get()] { define_cfunc(c, kk, "to_s", special_to_s, 0); }
    define_cfunc(c, c.vm().c_nil.get(), "inspect", nil_inspect, 0);
    // rb_undef_method(CLASS_OF(rb_cSymbol / rb_cNilClass / rb_cTrueClass / rb_cFalseClass), "new")
    let vmr = c.vm();
    for kk in [crate::vm::vm().c_symbol.get(), vmr.c_nil.get(), vmr.c_true.get(), vmr.c_false.get()] { let sk = singleton_class(c, kk); define_method_me(c, sk, crate::symbol::s::new, new_me(crate::symbol::s::new, sk, VISI_PUBLIC, MKind::Undef)); }
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, crate::vm::vm().c_symbol.get(), n, f, a);
    d(c, "to_s", sym_to_s, 0); crate::builtins::object::alias_builtin(c, crate::vm::vm().c_symbol.get(), "id2name", "to_s"); d(c, "name", sym_name, 0); d(c, "inspect", sym_inspect, 0);
    d(c, "to_proc", sym_to_proc, 0); d(c, "to_sym", sym_to_sym, 0); d(c, "length", sym_length, 0); d(c, "size", sym_length, 0);
    d(c, "<=>", sym_cmp, 1); d(c, "upcase", sym_upcase, -1); d(c, "downcase", sym_downcase, -1); d(c, "capitalize", sym_capitalize, -1);
    d(c, "swapcase", sym_swapcase, -1); d(c, "succ", sym_succ, 0); d(c, "next", sym_succ, 0); d(c, "[]", sym_aref, -1); d(c, "slice", sym_aref, -1);
    d(c, "start_with?", sym_start_with, -1); d(c, "end_with?", sym_end_with, -1); d(c, "=~", sym_match, 1); d(c, "match", sym_match_m, -1);
    d(c, "match?", sym_match_p, -1); d(c, "empty?", sym_empty, 0); d(c, "casecmp", sym_casecmp, 1); d(c, "casecmp?", sym_casecmp_p, 1);
    d(c, "encoding", sym_encoding_m, 0); d(c, "==", sym_eq, 1); d(c, "===", sym_eq, 1); crate::builtins::object::alias_builtin(c, crate::vm::vm().c_symbol.get(), "intern", "to_sym");
    define_singleton_cfunc(c, crate::vm::vm().c_symbol.get(), "all_symbols", sym_all, 0);
    let _ = inspect_str;
}
