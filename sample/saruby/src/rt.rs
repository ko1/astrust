// Out-of-line runtime support for the nodes in node.def (slow paths).
use crate::heap::{is_heap_float, obj_flags, obj_klass, obj_set_flags};
use crate::compile::*;
use crate::hash::*;
use crate::node::*;
use crate::object::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_body::*;   // no object accessor (docs/safe_heap.md)
use crate::string::*;
use crate::symbol::{intern, s, sym_str};
use crate::value::*;
use crate::vm::*;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

// ---- redefinition flags for operator fast paths -----------------------------------------

pub const R_INT_PLUS: u64 = 1 << 0;
pub const R_INT_MINUS: u64 = 1 << 1;
pub const R_INT_MUL: u64 = 1 << 2;
pub const R_INT_DIV: u64 = 1 << 3;
pub const R_INT_MOD: u64 = 1 << 4;
pub const R_INT_LT: u64 = 1 << 5;
pub const R_INT_LE: u64 = 1 << 6;
pub const R_INT_GT: u64 = 1 << 7;
pub const R_INT_GE: u64 = 1 << 8;
pub const R_INT_EQ: u64 = 1 << 9;
pub const R_INT_AND: u64 = 1 << 10;
pub const R_INT_OR: u64 = 1 << 11;
pub const R_FLO_PLUS: u64 = 1 << 12;
pub const R_FLO_MINUS: u64 = 1 << 13;
pub const R_FLO_MUL: u64 = 1 << 14;
pub const R_FLO_DIV: u64 = 1 << 15;
pub const R_FLO_LT: u64 = 1 << 16;
pub const R_FLO_LE: u64 = 1 << 17;
pub const R_FLO_GT: u64 = 1 << 18;
pub const R_FLO_GE: u64 = 1 << 19;
pub const R_FLO_EQ: u64 = 1 << 20;
pub const R_ARY_LTLT: u64 = 1 << 21;
pub const R_ARY_AREF: u64 = 1 << 22;
pub const R_ARY_ASET: u64 = 1 << 23;
pub const R_HASH_AREF: u64 = 1 << 24;
pub const R_HASH_ASET: u64 = 1 << 25;
pub const R_INT_LSHIFT: u64 = 1 << 26;
pub const R_INT_RSHIFT: u64 = 1 << 27;
pub const R_INT_XOR: u64 = 1 << 28;
pub const R_STR_LTLT: u64 = 1 << 29;
pub const R_FLO_POW: u64 = 1 << 30;
// == of nil / true / false / Symbol
pub const R_IMM_EQ: u64 = 1 << 31;
// === of the patterns `when` decides without a call (BOP_EQQ)
pub const R_INT_EQQ: u64 = 1 << 32;
pub const R_SYM_EQQ: u64 = 1 << 33;
pub const R_NIL_EQQ: u64 = 1 << 34;
pub const R_TRUE_EQQ: u64 = 1 << 35;
pub const R_FALSE_EQQ: u64 = 1 << 36;
pub const R_STR_EQQ: u64 = 1 << 37;
pub const R_STR_EQ: u64 = 1 << 40;
// ! of nil / true / false / Integer / Float / Symbol (node_opt_not decides it for them without a lookup)
pub const R_IMM_NOT: u64 = 1 << 41;
// to_s of Integer / Symbol / nil in an interpolation (srb_tostr, srb_dstr_append)
pub const R_IMM_TO_S: u64 = 1 << 42;
// <=> of Integer / Float / String: OPTIMIZED_CMP's BOP_CMP (sort, min, max, sort_by, ...)
pub const R_INT_CMP: u64 = 1 << 43;
pub const R_FLO_CMP: u64 = 1 << 44;
pub const R_STR_CMP: u64 = 1 << 45;
// inspect of Integer / nil (inspect_value answers them without a call)
pub const R_IMM_INSPECT: u64 = 1 << 46;
// Hash#default (rb_hash_default_value)
pub const R_HASH_DEFAULT: u64 = 1 << 47;
// String#freeze / String#-@ ("lit".freeze, -"lit": opt_str_freeze / opt_str_uminus)
pub const R_STR_FREEZE: u64 = 1 << 48;
pub const R_STR_UMINUS: u64 = 1 << 49;
// Symbol#to_proc (a block argument `&:sym`)
pub const R_SYM_TO_PROC: u64 = 1 << 50;
// to_str / to_ary on Integer / Float / Symbol / nil / true / false, nil.to_a (the conversions skip immediates)
pub const R_IMM_CONV: u64 = 1 << 51;
// Array#each / Range#each (the Enumerable methods Array / Range answer natively)
pub const R_ARY_EACH: u64 = 1 << 52;
pub const R_RANGE_EACH: u64 = 1 << 53;
// Array#max / Array#min (`[a, b].max`: opt_newarray_send)
pub const R_ARY_MAX: u64 = 1 << 54;
pub const R_ARY_MIN: u64 = 1 << 55;
// Integer#succ / #coerce: numeric.rb's times loop, ArithmeticSequence#each's rb_num_coerce_relop
pub const R_INT_SUCC: u64 = 1 << 56;
pub const R_INT_COERCE: u64 = 1 << 57;
// Array#size: each_slice / each_cons ask for it (limit_by_enum_size)
pub const R_ARY_SIZE: u64 = 1 << 58;
// Symbol#<=> (Array#<=> compares Symbol pairs inline)
pub const R_SYM_CMP: u64 = 1 << 59;

pub static REDEF: AtomicU64 = AtomicU64::new(0);
pub static BOOTED: AtomicBool = AtomicBool::new(false);
#[inline(always)] pub fn booted() -> bool { BOOTED.load(Relaxed) }

// Integer#+ - * / % < <= > >= == & | << >> ^: the fixnum paths of operator nodes test all of them at once
// (c.int_redef()), so that one test covers every operator of a straight run of baked code
pub const R_INT_ALL: u64 = R_INT_PLUS | R_INT_MINUS | R_INT_MUL | R_INT_DIV | R_INT_MOD | R_INT_LT | R_INT_LE | R_INT_GT
    | R_INT_GE | R_INT_EQ | R_INT_AND | R_INT_OR | R_INT_LSHIFT | R_INT_RSHIFT | R_INT_XOR;
// (R_INT_ALL stays in bits 0..30: one `test` with an imm32 against the 64-bit word)
// === of the immediate patterns (node_when_lit, eqq_imm): one test, as CRuby's opt_case_dispatch
pub const R_EQQ_IMM: u64 = R_INT_EQQ | R_SYM_EQQ | R_NIL_EQQ | R_TRUE_EQQ | R_FALSE_EQQ;

#[inline(always)]
pub fn redef(f: u64) -> bool { REDEF.load(Relaxed) & f != 0 }
pub fn redef_word() -> u64 { REDEF.load(Relaxed) }
/// Might v answer to_str / to_ary?  Immediates only once one of those is defined for them.
#[inline(always)]
pub fn conv_target(v: Value) -> bool { v.is_heap() || redef(R_IMM_CONV) }

/// Called when a method is (re)defined after boot: disable affected fast paths.
pub fn note_redefinition(c: &mut Ctx, klass: Value, mid: Sym) {
    redef_note(c, klass, mid);
    c.redef = redef_word();
}

/// REDEF for (klass, mid); true if it changed.  The running context must then copy it (note_redefinition).
pub fn redef_note(c: &Ctx, klass: Value, mid: Sym) -> bool {
    if !booted() { return false; }
    if mid == s::puts || matches!(crate::symbol::sym_bytes(mid), b"write" | b"putc") { crate::builtins::io::note_out_method(c, klass); }
    if mid == s::lambda { LAMBDA_REDEF.store(true, Relaxed); }
    if mid == s::set_backtrace { crate::vm::SET_BACKTRACE_DEFINED.store(true, Relaxed); }
    if mid == s::method_missing || mid == s::respond_to_p || mid == s::respond_to_missing_p { crate::string::note_mm_redef(); }
    let before = redef_word();
    // a refinement of a basic operation turns its inline fast path off everywhere
    let klass = if c.class(klass).refined { c.class(klass).attached } else { klass };
    let vm = vm();
    let (int, flo, ary, hash, str) = (vm.c_integer.get(), vm.c_float.get(), vm.c_array.get(), vm.c_hash.get(), vm.c_string.get());
    let (nil, tru, fal, sym) = (vm.c_nil.get(), vm.c_true.get(), vm.c_false.get(), vm.c_symbol.get());
    let table: &[(Value, Sym, u64)] = &[
        (int, s::plus, R_INT_PLUS), (int, s::minus, R_INT_MINUS), (int, s::mul, R_INT_MUL), (int, s::div, R_INT_DIV),
        (int, s::modulo, R_INT_MOD), (int, s::lt, R_INT_LT), (int, s::le, R_INT_LE), (int, s::gt, R_INT_GT),
        (int, s::ge, R_INT_GE), (int, s::eq, R_INT_EQ), (int, s::and, R_INT_AND), (int, s::or, R_INT_OR),
        (int, s::ltlt, R_INT_LSHIFT), (int, s::gtgt, R_INT_RSHIFT), (int, s::xor, R_INT_XOR), (int, s::eqq, R_INT_EQQ),
        // != takes the == flag: the != shortcuts test that one (a bit of its own in R_INT_ALL would not fit an imm32)
        (int, s::neq, R_INT_EQ),
        (flo, s::plus, R_FLO_PLUS), (flo, s::minus, R_FLO_MINUS), (flo, s::mul, R_FLO_MUL), (flo, s::div, R_FLO_DIV),
        (flo, s::lt, R_FLO_LT), (flo, s::le, R_FLO_LE), (flo, s::gt, R_FLO_GT), (flo, s::ge, R_FLO_GE),
        (flo, s::eq, R_FLO_EQ), (flo, s::neq, R_FLO_EQ), (flo, s::pow, R_FLO_POW),
        (ary, s::ltlt, R_ARY_LTLT), (ary, s::aref, R_ARY_AREF), (ary, s::aset, R_ARY_ASET),
        (hash, s::aref, R_HASH_AREF), (hash, s::aset, R_HASH_ASET),
        (str, s::ltlt, R_STR_LTLT), (str, s::eqq, R_STR_EQQ), (str, s::eq, R_STR_EQ),
        (nil, s::eq, R_IMM_EQ), (tru, s::eq, R_IMM_EQ), (fal, s::eq, R_IMM_EQ), (sym, s::eq, R_IMM_EQ),
        (nil, s::eqq, R_NIL_EQQ), (tru, s::eqq, R_TRUE_EQQ), (fal, s::eqq, R_FALSE_EQQ), (sym, s::eqq, R_SYM_EQQ),
        (nil, s::not, R_IMM_NOT), (tru, s::not, R_IMM_NOT), (fal, s::not, R_IMM_NOT), (int, s::not, R_IMM_NOT),
        (flo, s::not, R_IMM_NOT), (sym, s::not, R_IMM_NOT),
        (int, s::to_s, R_IMM_TO_S), (sym, s::to_s, R_IMM_TO_S), (nil, s::to_s, R_IMM_TO_S),
        (int, s::cmp, R_INT_CMP), (flo, s::cmp, R_FLO_CMP), (str, s::cmp, R_STR_CMP), (sym, s::cmp, R_SYM_CMP),
        (int, s::inspect, R_IMM_INSPECT), (nil, s::inspect, R_IMM_INSPECT),
        (hash, s::default, R_HASH_DEFAULT), (str, s::freeze, R_STR_FREEZE), (str, s::uminus, R_STR_UMINUS),
        (sym, s::to_proc, R_SYM_TO_PROC), (ary, s::each, R_ARY_EACH), (ary, s::max, R_ARY_MAX), (ary, s::min, R_ARY_MIN), (vm.c_range.get(), s::each, R_RANGE_EACH),
        (int, s::to_str, R_IMM_CONV), (flo, s::to_str, R_IMM_CONV), (sym, s::to_str, R_IMM_CONV), (nil, s::to_str, R_IMM_CONV),
        (tru, s::to_str, R_IMM_CONV), (fal, s::to_str, R_IMM_CONV), (int, s::to_ary, R_IMM_CONV), (flo, s::to_ary, R_IMM_CONV),
        (sym, s::to_ary, R_IMM_CONV), (nil, s::to_ary, R_IMM_CONV), (tru, s::to_ary, R_IMM_CONV), (fal, s::to_ary, R_IMM_CONV),
        (nil, s::to_a, R_IMM_CONV), (int, s::succ, R_INT_SUCC), (int, s::coerce, R_INT_COERCE), (ary, s::size, R_ARY_SIZE),
    ];
    for &(k, m, f) in table {
        if m == mid && (klass == k || ancestors(c, k).contains(&klass)) { REDEF.fetch_or(f, Relaxed); }
    }
    if redef_word() == before { return false; }
    if redef(R_ARY_AREF) { FAST_ARY_AREF.store(0, Relaxed); }
    if redef(R_ARY_ASET) { FAST_ARY_ASET.store(0, Relaxed); }
    if redef(R_ARY_LTLT) { FAST_ARY_LTLT.store(0, Relaxed); }
    if redef(R_STR_LTLT) { FAST_STR_LTLT.store(0, Relaxed); }
    true
}

// The Array class while Array#[] / Array#[]= / Array#<< are the builtins, else 0 (no object's class): an index
// or `<<` site tests the receiver's class and the redefinition in one compare.  Set on the first miss after boot.
pub static FAST_ARY_AREF: AtomicU64 = AtomicU64::new(0);
pub static FAST_ARY_ASET: AtomicU64 = AtomicU64::new(0);
pub static FAST_ARY_LTLT: AtomicU64 = AtomicU64::new(0);
/// The String class while String#<< is the builtin, else 0: as FAST_ARY_LTLT.
pub static FAST_STR_LTLT: AtomicU64 = AtomicU64::new(0);
#[inline(always)]
pub fn fast_ary_aref() -> u64 { FAST_ARY_AREF.load(Relaxed) }
#[inline(always)]
pub fn fast_ary_aset() -> u64 { FAST_ARY_ASET.load(Relaxed) }
#[inline(always)]
pub fn fast_ary_ltlt() -> u64 { FAST_ARY_LTLT.load(Relaxed) }
#[inline(always)]
pub fn fast_str_ltlt() -> u64 { FAST_STR_LTLT.load(Relaxed) }

/// `a[b]` when the site's inline path did not apply: everything, starting with the Array and Hash cases.
#[inline(never)]
#[cold]
pub fn srb_aref_out(c: &mut Ctx, a: Value, b: Value, line: Pos, cc: &OpCc) -> RV {
    if booted() && !redef(R_ARY_AREF) { FAST_ARY_AREF.store(vm().c_array.get().raw(), Relaxed); }
    use crate::builtins::{array_methods as am, hash_methods as hm};
    if is_array(a) && obj_klass(a) == vm().c_array.get() && !redef(R_ARY_AREF) {
        if b.is_fixnum() { return Ok(am::ary_entry(c, a, b.as_fix())); }
        // rb_ary_aref1: any index, raising from this line
        c.frame_mut().pos = line;
        return am::a_aref::call(c, a, &[b], Blk::NONE);
    }
    if is_hash(a) && obj_klass(a) == vm().c_hash.get() && !redef(R_HASH_AREF) {
        c.frame_mut().pos = line;
        return hm::h_aref::call(c, a, &[b], Blk::NONE);
    }
    // Integer#[] (optcarrot's bit tests): its body when the site's cache holds it, without the call
    use crate::inline_builtin::*;
    // a is a Fixnum here (bi_hit): rebuilt after the body, which may collect; a heap b (a Bignum) is parked
    if cc.peek().is_some_and(|cc| bi_hit(cc, a, BI_INT_AREF)) {
        let af = a.as_fix();
        if b.is_fixnum() {
            let bf = b.as_fix();
            if let Some(v) = bi_body(c, BI_INT_AREF, a, b) { return Ok(v); }
            return srb_binop(c, Value::fix(af), Value::fix(bf), s::aref, line, cc);
        }
        return c.park(1, |c, p| {
            p.set(0, b);
            if let Some(v) = bi_body(c, BI_INT_AREF, Value::fix(af), b) { return Ok(v); }
            srb_binop(c, Value::fix(af), p.get(0), s::aref, line, cc)
        });
    }
    srb_binop(c, a, b, s::aref, line, cc)
}

/// `a << b` when the site's inline path did not apply: Array#<< / String#<< raise from this line, as CRuby.
#[inline(never)]
#[cold]
pub fn srb_ltlt_out(c: &mut Ctx, a: Value, b: Value, line: Pos, cc: &OpCc) -> RV {
    if booted() && !redef(R_ARY_LTLT) { FAST_ARY_LTLT.store(vm().c_array.get().raw(), Relaxed); }
    if booted() && !redef(R_STR_LTLT) { FAST_STR_LTLT.store(vm().c_string.get().raw(), Relaxed); }
    if is_array(a) && obj_klass(a) == vm().c_array.get() && !redef(R_ARY_LTLT) {
        c.frame_mut().pos = line;
        return crate::builtins::array_methods::a_ltlt::call(c, a, &[b], Blk::NONE);
    }
    if is_string(a) && obj_klass(a) == vm().c_string.get() && !redef(R_STR_LTLT) {
        c.frame_mut().pos = line;
        return crate::builtins::string_methods::s_ltlt::call(c, a, &[b], Blk::NONE);
    }
    srb_binop(c, a, b, s::ltlt, line, cc)
}

/// `a[b] = v`, as srb_aref_out.
#[inline(never)]
#[cold]
pub fn srb_aset_out(c: &mut Ctx, a: Value, b: Value, v: Value, line: Pos, cc: &OpCc) -> RV {
    if booted() && !redef(R_ARY_ASET) { FAST_ARY_ASET.store(vm().c_array.get().raw(), Relaxed); }
    use crate::builtins::{array_methods as am, hash_methods as hm};
    // Array#[]= / Hash#[]= themselves: errors (frozen, index) with this line and no frame of their own, as CRuby
    if b.is_fixnum() && is_array(a) && obj_klass(a) == vm().c_array.get() && !redef(R_ARY_ASET) {
        c.frame_mut().pos = line;
        return am::ary_store(c, a, b.as_fix(), v);
    }
    if is_hash(a) && obj_klass(a) == vm().c_hash.get() && !redef(R_HASH_ASET) {
        c.frame_mut().pos = line;
        return hm::h_aset::call(c, a, &[b, v], Blk::NONE);
    }
    srb_aset(c, a, b, v, line, cc)
}

// ---- literals ----------------------------------------------------------------------------

/// node_str_freeze_lit off its cached path: a fresh copy once the method (freeze: um 0, -@: um 1) is redefined.
#[inline(never)]
pub fn srb_fstr_recv(c: &mut Ctx, s: Str, enc: u32, um: u32, lc: &LitCache) -> Value {
    if c.redef_any(if um == 0 { R_STR_FREEZE } else { R_STR_UMINUS }) { return c.str_new_enc(s, enc as u8); }
    match lc.v.get() { Some(v) => v, None => srb_fstr(c, s, enc, lc) }
}

pub fn srb_fstr(c: &mut Ctx, s: Str, enc: u32, lc: &LitCache) -> Value {
    // frozen literals share the -"str" pool, like CRuby's fstring table
    let found = vm().frozen_lits.borrow().get(s).copied();   // not borrowed across the allocation below
    let v = match found {
        // a pool entry made by String#-@ from a frozen receiver may be movable: the node then gets its own fixed copy
        Some(v) if c.str_enc(v) == enc as u8 && crate::gc::is_fixed(v) => v,
        other => {
            let pooled = other.is_some();   // the pool keeps its entry
            let v = c.str_new_enc(s, enc as u8);
            obj_set_flags(v, FL_FROZEN);
            let v = crate::gc::fixed(c, v);
            if pooled { vm().node_values.borrow_mut().push(v); } else { vm().frozen_lits.borrow_mut().insert(s.to_vec(), v); }
            v
        }
    };
    lc.v.set(Some(v));
    v
}

/// Append an interpolated value to the string being built (acc is fresh: mutable, unshared).
// hd holds acc (read again after srb_tostr, a GC point)
pub fn srb_dstr_append(c: &mut Ctx, hd: &crate::gc::Held, acc: Value, v: Value) -> Result<(), Esc> {
    if is_string(v) {
        let (a, others) = c.str_mut_and(acc);
        let n = match others.rstring(v) {
            Some(b) if a.enc() == b.enc() => { a.b.extend_from_slice(&b.b); b.b.len() }
            _ => return dstr_append_slow(c, hd, acc, v),
        };
        c.malloc_increase(n);
        return Ok(());
    }
    if v.is_fixnum() && !redef(R_IMM_TO_S) {
        // an empty acc would take the Integer string's US-ASCII encoding: left to the slow path
        let a = c.rstring_mut(acc);
        if !a.b.is_empty() && a.enc() <= ENC_ASCII {
            let mut buf = [0u8; 20];
            let i = v.as_fix();
            let mut u = i.unsigned_abs();
            let mut k = buf.len();
            loop { k -= 1; buf[k] = b'0' + (u % 10) as u8; u /= 10; if u == 0 { break; } }
            if i < 0 { k -= 1; buf[k] = b'-'; }
            a.b.extend_from_slice(&buf[k..]);
            return Ok(());
        }
    }
    let s = srb_tostr(c, v)?;
    dstr_append_slow(c, hd, hd.get(acc), s)
}

/// The first part of a dstr that starts with an interpolation: the result takes its encoding.
pub fn srb_dstr_lead(c: &mut Ctx, hd: &crate::gc::Held, acc: Value, v: Value) -> Result<(), Esc> {
    let s = srb_tostr(c, v)?;
    let e = c.str_enc(s);
    c.str_append_enc(hd.get(acc), s, e);
    Ok(())
}

/// rb_str_concat_literals: a US-ASCII result takes the encoding of a later part that is not US-ASCII.
#[inline(never)]
fn dstr_append_slow(c: &mut Ctx, hd: &crate::gc::Held, acc: Value, s: Value) -> Result<(), Esc> {
    let e = c.str_enc(s);   // s's encoding is read before the append (a GC point); acc is read back from hd
    str_append_str(c, acc, s)?;
    let acc = hd.get(acc);
    if e != ENC_ASCII && c.str_enc(acc) == ENC_ASCII { c.rstring_mut(acc).set_enc(e); }
    Ok(())
}

pub fn srb_tostr(c: &mut Ctx, v: Value) -> RV {
    if is_string(v) { return Ok(v); }
    if crate::vm::refinements_on() { return tostr_refined(c, v); }
    tostr_plain(c, v)
}

// a refined #to_s may collect: v parked, and the unrefined steps read it again
#[cold]
#[inline(never)]
fn tostr_refined(c: &mut Ctx, v: Value) -> RV {
    c.park(1, |c, p| {
        p.set(0, v);
        if let Some(r) = funcall_refined(c, std::ptr::null(), v, s::to_s, &[], std::ptr::null(), CF_FCALL) { let r = r?; if is_string(r) { return Ok(r); } }
        tostr_plain(c, p.get(0))
    })
}

#[inline(always)]
fn tostr_plain(c: &mut Ctx, v: Value) -> RV {
    if !redef(R_IMM_TO_S) {
        if v.is_fixnum() { return Ok(c.str_new_enc(v.as_fix().to_string().as_bytes(), crate::object::ENC_ASCII)); }
        if v.is_sym() { return Ok(c.str_new_enc(crate::symbol::sym_bytes(v.as_sym()), crate::builtins::symbol_methods::sym_encoding(v.as_sym()))); }
        if v == NIL { return Ok(c.str_new_enc(b"", crate::object::ENC_ASCII)); }
    }
    // v parked: #to_s may collect and the fallback reads v again
    c.park(1, |c, p| {
        p.set(0, v);
        let r = funcall(c, v, s::to_s, &[], std::ptr::null())?;
        if is_string(r) { return Ok(r); }
        let t = crate::builtins::kernel::any_to_s_str(c, p.get(0));
        Ok(c.str_new(t.as_bytes()))
    })
}

pub fn srb_regex_lit(c: &mut Ctx, src: Str, opts: u32, lc: &LitCache) -> RV {
    let r = crate::regexp::regexp_new_lit(c, src, opts)?;
    obj_set_flags(r, FL_FROZEN);
    let r = crate::gc::fixed(c, r);
    vm().node_values.borrow_mut().push(r);
    lc.v.set(Some(r));
    Ok(r)
}

pub fn srb_dregex_once(c: &mut Ctx, s: Value, opts: u32, lc: &LitCache) -> RV {
    let r = crate::regexp::regexp_new_dyn(c, s, opts)?;
    let r = crate::gc::fixed(c, r);
    vm().node_values.borrow_mut().push(r);
    lc.v.set(Some(r));
    Ok(r)
}

/// The object of a literal's bytes (compile.rs lit_put_num): Integer, Float, Rational, Complex(0, x).
pub fn srb_lit_load(c: &mut Ctx, b: &[u8]) -> Value {
    fn u32_at(b: &[u8], i: &mut usize) -> u32 { let v = u32::from_le_bytes(b[*i..*i + 4].try_into().unwrap()); *i += 4; v }
    fn load(c: &mut Ctx, b: &[u8], i: &mut usize) -> Value {
        let t = b[*i]; *i += 1;
        match t {
            b'i' => {
                let neg = b[*i] != 0; *i += 1;
                let n = u32_at(b, i) as usize;
                let words: Vec<u32> = (0..n).map(|_| u32_at(b, i)).collect();
                let big = crate::bignum::BigInt::from_words(neg, &words);
                c.big_to_value(big)
            }
            b'f' => { let bits = u64::from_le_bytes(b[*i..*i + 8].try_into().unwrap()); *i += 8; c.float_new(f64::from_bits(bits)) }
            b'r' => {
                let num = load(c, b, i);
                c.park_low(1, |c, p| { p.set(0, num); let den = load(c, b, i); crate::builtins::rational::rat_new(c, p.get(0), den) })
            }
            b'c' => {
                let re = load(c, b, i);
                c.park_low(1, |c, p| { p.set(0, re); let im = load(c, b, i); crate::builtins::complex::cpx_raw(c, p.get(0), im) })
            }
            _ => unreachable!("literal bytes"),
        }
    }
    let mut i = 0;
    let v = load(c, b, &mut i);
    // the literal itself is pinned (a node holds its address); a Rational / Complex may refer to movable components
    // (a fixed object is old at birth and remembered: runtime/gc/copy_gen.rs alloc_fixed)
    crate::gc::fixed(c, v)
}

/// `a`: the slot of the Array being built (read after #to_a, which may collect).
pub fn srb_splat_into(c: &mut Ctx, a: &crate::slots::Slot, v: Value) -> Result<(), Esc> {
    let arr = splat_to_array(c, v)?;
    let n = c.ary(arr).len();
    for i in 0..n { let x = c.ary(arr)[i]; c.ary_push(a.get(), x); }
    Ok(())
}

/// *v: Array as is, nil → [], to_a if defined, else [v].
pub fn splat_to_array(c: &mut Ctx, v: Value) -> RV {
    if is_array(v) { return Ok(v); }
    if v == NIL { return Ok(c.ary_new()); }
    splat_convert(c, v)
}
// v parked across #respond_to? / #to_a (callers may hold it in no slot: srb_call_splat1)
#[cold]
#[inline(never)]
fn splat_convert(c: &mut Ctx, v: Value) -> RV {
    c.park(1, |c, p| {
        p.set(0, v);
        if check_respond(c, v, s::to_a)? {
            let r = funcall(c, p.get(0), s::to_a, &[], std::ptr::null())?;
            if is_array(r) { return Ok(r); }
            let v = p.get(0);
            if r == NIL { return Ok(c.ary_new_from(&[v])); }
            return type_err(c, format!("can't convert {} into Array ({}#to_a gives {})", class_path(c, real_class_of(c, v)), class_path(c, real_class_of(c, v)), class_path(c, real_class_of(c, r))));
        }
        Ok(c.ary_new_from(&[p.get(0)]))
    })
}

pub fn srb_hash_merge_kw(c: &mut Ctx, h: Value, v: Value) -> Result<(), Esc> {
    if v == NIL { return Ok(()); }
    if is_hash(v) { return crate::hash::hash_copy_entries(c, h, v); }
    // h parked while **v's #to_hash runs
    crate::args::rooted(c, h, |c, h| { let src = srb_kw_to_hash(c, v)?; crate::hash::hash_copy_entries(c, h.get(), src) })
}

// **v of a non-Hash: v parked while #respond_to? / #to_hash run
fn srb_kw_to_hash(c: &mut Ctx, v: Value) -> RV {
    c.park(1, |c, p| {
        p.set(0, v);
        if !respond_to(c, v, s::to_hash, true) {
            return type_err(c, format!("no implicit conversion of {} into Hash", crate::builtins::kernel::class_name_for_err(c, p.get(0))));
        }
        let r = funcall(c, p.get(0), s::to_hash, &[], std::ptr::null())?;
        if !is_hash(r) {
            let rc = real_class_of(c, r);
            let cls = class_path(c, real_class_of(c, p.get(0)));
            return type_err(c, format!("can't convert {} into Hash ({}#to_hash gives {})", cls, cls, class_path(c, rc)));
        }
        Ok(r)
    })
}

pub fn srb_range_new(c: &mut Ctx, b: Value, e: Value, excl: bool) -> RV {
    crate::range::range_new_checked(c, b, e, excl)
}

pub fn srb_range_lit(c: &mut Ctx, b: Value, e: Value, excl: bool, lc: &LitCache) -> Value {
    let r = c.range_new(b, e, excl);
    obj_set_flags(r, FL_FROZEN);
    let r = crate::gc::fixed(c, r);
    vm().node_values.borrow_mut().push(r);
    lc.v.set(Some(r));
    r
}

// ---- variables ----------------------------------------------------------------------------

pub fn srb_ivar_get(c: &Ctx, slf: Value, name: Sym, ic: &IvarCache) -> Value {
    if is_object(slf) {
        let k = real_class_of(c, slf);
        if let Some(&i) = c.class(k).ivar_index.get(&name) {
            if obj_klass(slf) == k { ic.klass.set(k.raw()); ic.idx.set(i); }
        }
    }
    let v = ivar_get(c, slf, name);
    // a class's ivar in a non-main Ractor: checked at the next check point (this path cannot raise)
    if crate::builtins::ractor::multi() { crate::builtins::ractor::class_ivar_read(c, slf, name, v); }
    v
}

/// A site's way out of its inline path: the cache without the baked slot first (a stale slot stays cheap), then the miss.
#[cold]
#[inline(never)]
pub fn srb_ivar_get_out(slf: Value, name: Sym, ic: &IvarCache, c: &Ctx) -> Value {
    if slf.is_heap() && obj_klass(slf).raw() == ic.klass.get() {
        if let Some(ivs) = c.obj_ivars(slf) {
            return match ivs.get(ic.idx.get() as usize) { Some(v) if v != UNDEF => v, _ => NIL };
        }
    }
    srb_ivar_get(c, slf, name, ic)
}

#[cold]
#[inline(never)]
pub fn srb_ivar_set_out(c: &mut Ctx, slf: Value, name: Sym, v: Value, ic: &IvarCache) -> RV {
    if slf.is_heap() && obj_klass(slf).raw() == ic.klass.get() && obj_flags(slf) & FL_FROZEN == 0 {
        if let Some(ivs) = c.obj_ivars_mut(slf) {
            if ivs.set(ic.idx.get() as usize, v) { return Ok(v); }
        }
    }
    srb_ivar_set(c, slf, name, v, ic)
}

/// `@x += v` / `@x -= v` outside node_ivar_arith's inline path: read, operate, write.
#[inline(never)]
#[cold]
pub fn srb_ivar_arith_out(c: &mut Ctx, slf: Value, name: Sym, sub: bool, v: Value, line: Pos, ic: &IvarCache, cc: &OpCc) -> RV {
    let cur = srb_ivar_get_out(slf, name, ic, c);
    let r = crate::opt::srb_arith_out(c, cur, v, if sub { s::minus } else { s::plus }, line, cc)?;
    // self (node_ivar_arith's slf), which the operator (Ruby code) may have moved: read back from the frame
    let slf = c.self_val();
    srb_ivar_set_out(c, slf, name, r, ic)
}

pub fn srb_ivar_set(c: &mut Ctx, slf: Value, name: Sym, v: Value, ic: &IvarCache) -> RV {
    if crate::builtins::ractor::multi() { return ivar_set_ractor(c, slf, name, v, ic); }
    ivar_set_cached(c, slf, name, v, ic)
}

// the Ractor check may collect: slf and v parked
#[cold]
#[inline(never)]
fn ivar_set_ractor(c: &mut Ctx, slf: Value, name: Sym, v: Value, ic: &IvarCache) -> RV {
    c.park(2, |c, p| {
        p.set(0, slf); p.set(1, v);
        crate::builtins::ractor::class_ivar_set_check(c, slf, name)?;
        ivar_set_cached(c, p.get(0), name, p.get(1), ic)
    })
}

#[inline(always)]
fn ivar_set_cached(c: &mut Ctx, slf: Value, name: Sym, v: Value, ic: &IvarCache) -> RV {
    // the class, which never moves, is read before the store (ivar_set may collect); the answer is what ivar_set returns
    let k = if is_object(slf) { let k = crate::args::Fixed::class(real_class_of(c, slf)).get(); if obj_klass(slf) == k { Some(k) } else { None } } else { None };
    let v = ivar_set(c, slf, name, v)?;
    if let Some(k) = k { ic.klass.set(k.raw()); ic.idx.set(ivar_index_for(c, k, name)); }
    Ok(v)
}

pub fn srb_gvar_get(c: &mut Ctx, name: Sym) -> RV {
    if crate::builtins::ractor::multi() { crate::builtins::ractor::gvar_check(c, name)?; }
    crate::builtins::kernel::gvar_get(c, name)
}
pub fn srb_gvar_set(c: &mut Ctx, name: Sym, v: Value) -> RV {
    if crate::builtins::ractor::multi() { crate::builtins::ractor::gvar_check(c, name)?; }
    crate::builtins::kernel::gvar_set(c, name, v)
}

/// The class whose class variables the current code sees (lexical cref, skipping singletons and instance_eval's).
fn cvar_base(c: &Ctx) -> Value {
    let mut cr = unsafe { (*c.frame).cref() };
    unsafe {
        while !cr.is_null() {
            let k = (*cr).klass.get();
            if (!c.class(k).is_singleton && !lazy_target((*cr).def_target.get())) || (*cr).prev.is_null() {
                if c.class(k).is_singleton { let a = c.class(k).attached; if is_class_or_module(a) { return a; } }
                return k;
            }
            cr = (*cr).prev;
        }
    }
    vm().c_object.get()
}

pub fn cvar_lookup(c: &Ctx, k: Value, name: Sym) -> Option<(Value, Value)> {
    for &a in ancestors(c, k).iter() {
        if let Some(&v) = c.class(a).cvars.get(&name) { return Some((a, v)); }
    }
    None
}

/// cvar_lookup as CVAR_LOOKUP + cvar_overtaken: the topmost holder wins; one also held lower down is an error.
pub fn cvar_lookup_checked(c: &mut Ctx, k: Value, name: Sym) -> Result<Option<(Value, Value)>, Esc> {
    let anc = ancestors(c, k);
    let mut found: Vec<Value> = vec![];
    for &a in anc.iter() { if c.class(a).cvars.contains_key(&name) { found.push(a); } }
    let (Some(&front), Some(&target)) = (found.first(), found.last()) else { return Ok(None) };
    if front != target {
        let msg = format!("class variable {} of {} is overtaken by {}", sym_str(name), class_path(c, front), class_path(c, target));
        return err(c, vm().c_runtime_error.get(), msg).map(|_: Value| None);
    }
    Ok(c.class(target).cvars.get(&name).map(|&v| (target, v)))
}

/// @@x where the lexical scope is the top level (whatever self is) is an error.
fn cvar_toplevel_check(c: &mut Ctx) -> Result<(), Esc> {
    // `class << obj` crefs are skipped, as cvar_base does
    let top = unsafe {
        let mut cr = (*c.frame).cref();
        while !cr.is_null() && !(*cr).prev.is_null() && c.class((*cr).klass.get()).is_singleton { cr = (*cr).prev; }
        cr.is_null() || (*cr).prev.is_null()
    };
    if top { let r: RV = err(c, vm().c_runtime_error.get(), "class variable access from toplevel"); return r.map(drop); }
    Ok(())
}

pub fn srb_cvar_get(c: &mut Ctx, name: Sym) -> RV {
    cvar_toplevel_check(c)?;
    let k = cvar_base(c);
    if crate::builtins::ractor::multi() { crate::builtins::ractor::cvar_check(c, k, name)?; }
    match cvar_lookup_checked(c, k, name)? {
        Some((_, v)) => Ok(v),
        None => {
            let msg = format!("uninitialized class variable {} in {}", sym_str(name), class_path(c, k));
            let e = make_name_error(c, vm().c_name_error.get(), &msg, Value::sym(name), k)?;
            Err(raise_exc(c, e))
        }
    }
}

pub fn srb_cvar_set(c: &mut Ctx, name: Sym, v: Value) -> RV {
    cvar_toplevel_check(c)?;
    let k = cvar_base(c);
    if crate::builtins::ractor::multi() { crate::builtins::ractor::cvar_check(c, k, name)?; }
    match cvar_lookup_checked(c, k, name)? {
        Some((owner, _)) => { c.class_mut(owner).cvars.insert(name, v); }
        None => { c.class_mut(k).cvars.insert(name, v); }
    }
    Ok(v)
}

#[cold]
pub fn srb_const_get(c: &mut Ctx, cref: *const Cref, name: Sym, cc: &ConstCache) -> RV {
    let v = const_lookup(c, cref, name)?;
    // while other Ractors live only shareable values are cached: every Ractor may read those
    if crate::builtins::ractor::multi() && !crate::builtins::ractor::shareable(c, v) {
        if crate::builtins::ractor::isolated(c) {
            let (k, lexical) = crate::builtins::ractor::const_found_in(c, cref, name);
            crate::builtins::ractor::const_check(c, k, lexical, name, v)?;
        }
        return Ok(v);
    }
    // gc-copy: a visited slot (vm.const_caches), registered once per fill epoch (serial 0 = not in the list)
    #[cfg(feature = "gc-copy")]
    if cc.serial.get() == 0 { vm().const_caches.borrow_mut().push(cc as *const ConstCache); }
    cc.serial.set(vm().const_serial.get());
    cc.cref.set(cref as usize);
    cc.val.set(v.raw());
    Ok(v)
}

pub fn srb_const_path(c: &mut Ctx, parent: Value, name: Sym) -> RV {
    let parent = if parent == UNDEF { vm().c_object.get() } else { parent };
    if !is_class_or_module(parent) {
        let s = crate::builtins::kernel::inspect_str(c, parent)?;
        return type_err(c, format!("{} is not a class/module", s));
    }
    if let Some(v) = const_get_scoped(c, parent, name)? {
        // a private / deprecated constant: the check runs Ruby code (const_missing, Warning.warn), so v and parent are parked
        if crate::vm::CONST_VIS.load(std::sync::atomic::Ordering::Relaxed) {
            return c.park(2, |c, p| {
                p.set(0, v); p.set(1, parent);
                if let Some(m) = const_access_check(c, parent, name, true)? { return Ok(m); }
                if crate::builtins::ractor::multi() { crate::builtins::ractor::const_check(c, p.get(1), false, name, p.get(0))?; }
                Ok(p.get(0))
            });
        }
        if let Some(m) = const_access_check(c, parent, name, true)? { return Ok(m); }
        if crate::builtins::ractor::multi() { crate::builtins::ractor::const_check(c, parent, false, name, v)?; }
        return Ok(v);
    }
    const_missing(c, parent, name)
}

/// `parent::Name = v` (parent UNDEF: `::Name = v`)
pub fn srb_cdecl_path(c: &mut Ctx, parent: Value, name: Sym, v: Value) -> RV {
    let k = if parent == UNDEF { vm().c_object.get() } else { parent };
    if !is_class_or_module(k) {
        let s = crate::builtins::kernel::inspect_str(c, k)?;
        return type_err(c, format!("{} is not a class/module", s));
    }
    srb_cdecl(c, k, name, v)
}

/// vm_get_cbase: where `X = ...` / `class X` define; instance_eval(String)'s lazy cref makes the singleton class now.
fn cbase(c: &mut Ctx) -> Value {
    let Some((k, t)) = c.cref_ref(c.frame().cref()).map(|r| (r.klass.get(), r.def_target.get())) else { return vm().c_object.get() };
    if lazy_target(t) { return singleton_class(c, t); }
    k
}
/// cbase(c), with `keep` read back after it (the lazy cref's singleton_class may collect).
fn cbase_keep(c: &mut Ctx, keep: Value) -> Result<(Value, Value), Esc> {
    let Some((k, t)) = c.cref_ref(c.frame().cref()).map(|r| (r.klass.get(), r.def_target.get())) else { return Ok((vm().c_object.get(), keep)) };
    if lazy_target(t) { return c.park(1, |c, p| { p.set(0, keep); let k = singleton_class(c, t); Ok((k, p.get(0))) }); }
    Ok((k, keep))
}
pub fn srb_cdecl(c: &mut Ctx, parent: Value, name: Sym, v: Value) -> RV {
    let (k, v) = if parent == NIL { cbase_keep(c, v)? } else { (if parent == UNDEF { vm().c_object.get() } else { parent }, v) };
    if !is_class_or_module(k) {
        let s = crate::builtins::kernel::inspect_str(c, k)?;
        return type_err(c, format!("{} is not a class/module", s));
    }
    // the value rooted: the check, the redefinition warning and const_added run Ruby code (k is a class)
    let k = crate::args::Fixed::class(k).get();
    crate::args::rooted(c, v, |c, v| {
        if crate::builtins::ractor::multi() { crate::builtins::ractor::cdecl_check(c, v.get())?; }
        const_set_here(c, k, name, v.get())?;
        Ok(v.get())
    })
}

pub fn srb_back_ref(c: &mut Ctx, kind: u32) -> RV {
    let m = crate::builtins::svar::last_match(c);
    if m == NIL { return Ok(NIL); }
    Ok(match kind {
        0 => crate::regexp::nth_match(c, m, 0),
        1 => crate::regexp::match_pre(c, m),
        2 => crate::regexp::match_post(c, m),
        _ => crate::regexp::match_last_group(c, m),
    })
}

// ---- control ------------------------------------------------------------------------------

pub fn srb_has_custom_not(c: &Ctx, v: Value) -> bool {
    // a refined ! is not in the class's table: the call finds it
    if crate::vm::refinements_on() { return true; }
    let me = lookup_method(c, class_of(v), s::not);
    !me.is_null() && unsafe { (*me).owner.get() } != vm().c_basic_object.get()
}

#[cold]
/// vm_opt_newarray_max / _min: OPTIMIZED_CMP(v, best) for each later element v.
#[inline(never)]
pub fn srb_newarray_minmax(c: &mut Ctx, a: Value, mx: bool, cc: &OpCc) -> RV {
    if redef(if mx { R_ARY_MAX } else { R_ARY_MIN }) { return srb_call0(c, a, if mx { s::max } else { s::min }, cc); }
    // a and best are held in park slots: rb_cmp is a GC point
    let Some(&b0) = c.ary(a).first() else { return Ok(NIL) };
    c.park(2, |c, p| {
        p.set(0, a); p.set(1, b0);
        for i in 1..c.ary_len(p.get(0)) {
            let v = c.ary_get(p.get(0), i);
            let o = crate::builtins::array_methods::rb_cmp(c, v, p.get(1))?;
            if if mx { o.is_gt() } else { o.is_lt() } { let v = c.ary_get(p.get(0), i); p.set(1, v); }
        }
        Ok(p.get(1))
    })
}

pub fn srb_call0(c: &mut Ctx, v: Value, mid: Sym, cc: &OpCc) -> RV {
    let base = stage(c, 2)?;
    base[0].set(v);
    call_cached(c, cc.get(), mid, base, 0, std::ptr::null(), 0)
}

/// A loop's back edge or a call-free block's step (node_poll) saw the interrupt bit (vm::ints_pending).
#[cold]
#[inline(never)]
pub fn srb_poll(c: &mut Ctx) -> Result<(), Esc> { crate::builtins::thread::poll(c) }

/// `redo` in a block entered through its entry node: run the body again until it ends otherwise.
#[cold]
#[inline(never)]
pub fn srb_block_redo(c: &mut Ctx, body: NodePtr, fp: Fp) -> RV {
    loop {
        c.esc = EscKind::None;
        let r = unsafe { ((*body).head.dispatcher)(c, body, fp) };
        if !(r.is_err() && c.esc == EscKind::Redo) { return r; }
    }
}

pub fn srb_break(c: &mut Ctx, v: Value) -> RV {
    let f = c.frame();
    if f.self_blk().is_null() {
        return err(c, vm().c_local_jump_error.get(), "break from proc-closure");
    }
    let tag = unsafe { (*f.self_blk()).tag };
    // a proc's break needs the call that took the literal block to be still running
    if f.kind == FK_BLOCK && !break_target_alive(c, tag) {
        return Err(raise_local_jump(c, "break from proc-closure", "break", v));
    }
    c.esc = EscKind::Break;
    c.esc_val = v;
    c.esc_tag = tag;
    Err(Esc)
}

#[cold]
fn break_target_alive(c: &Ctx, tag: u64) -> bool {
    let mut g = c.frame;
    while !g.is_null() {
        let b = unsafe { (*g).blk };
        if !b.is_null() {
            let bb = unsafe { &*b };
            if bb.tag == tag && (bb.proc_val.get() == UNDEF || !is_proc(bb.proc_val.get()) || b != proc_block(c, bb.proc_val.get())) { return true; }
        }
        g = unsafe { (*g).prev };
    }
    false
}

/// `return` inside a proc: its home method must still be running.
#[cold]
pub fn srb_block_return(c: &mut Ctx, v: Value) -> RV {
    let id = unsafe { (*c.frame).id };
    let mut g = c.frame;
    let mut alive = false;
    while !g.is_null() {
        let k = unsafe { (*g).kind };
        if unsafe { (*g).id } == id && k != FK_BLOCK && k != FK_CFUNC { alive = true; break; }
        g = unsafe { (*g).prev };
    }
    if !alive || home_is_class_body(c, id) { return Err(raise_local_jump(c, "unexpected return", "return", v)); }
    c.esc = EscKind::Return;
    c.esc_val = v;
    c.esc_tag = id;
    Err(Esc)
}

/// `return` in eval'd code: as node_return, except that the top level reached through a block is
/// "unexpected return" (vm_throw_start: no method or lambda frame to return from).
#[cold]
pub fn srb_eval_return(c: &mut Ctx, v: Value) -> RV {
    let id = c.frame().id;
    let mut g = c.cur_frame();
    let mut via_block = false;
    while let Some(f) = g {
        if f.id == id {
            match f.kind {
                FK_BLOCK => via_block = true,
                FK_EVAL | FK_CFUNC => {}
                k => {
                    if k == FK_TOP && via_block { return Err(raise_local_jump(c, "unexpected return", "return", v)); }
                    break;
                }
            }
        }
        g = c.prev_frame(f);
    }
    if c.frame().kind == FK_BLOCK { return srb_block_return(c, v); }
    c.esc = EscKind::Return;
    c.esc_val = v;
    c.esc_tag = id;
    Err(Esc)
}

/// A block's `return` cannot leave a class/module body (it can leave `class << x`, see srb_sclass).
fn home_is_class_body(c: &Ctx, id: u64) -> bool {
    let mut g = c.cur_frame();
    while let Some(f) = g {
        if f.id == id && f.kind != FK_BLOCK && f.kind != FK_CFUNC {
            return f.kind == FK_CLASS && c.iseq_ref(f.iseq()).is_some_and(|is| is.info.label != "singleton class");
        }
        g = c.prev_frame(f);
    }
    false
}

#[cold]
pub fn raise_local_jump(c: &mut Ctx, msg: &str, reason: &str, v: Value) -> Esc {
    // v and the exception parked: make_exception_rb, intern and sym_value are GC points
    c.park_low(2, |c, p| {
        p.set(0, v);
        p.set(1, make_exception_rb(c, vm().c_local_jump_error.get(), msg));
        ivar_set_raw(c, p.get(1), crate::symbol::intern(b"__reason"), sym_value(reason));
        ivar_set_raw(c, p.get(1), crate::symbol::intern(b"__exit_value"), p.get(0));
        raise_exc(c, p.get(1))
    })
}

/// Thread#kill's unwinding is not rescued.
pub fn srb_rescuable(c: &Ctx, exc: Value) -> bool { is_exception(c, exc) && !srb_is_kill(c, exc) }
#[inline]
pub fn srb_is_kill(c: &Ctx, exc: Value) -> bool { crate::builtins::thread::is_kill(c, exc) }

pub fn srb_is_standard_error(c: &Ctx, exc: Value) -> bool { is_kind_of(c, exc, vm().c_standard_error.get()) }

/// `rescue *list`: the exception and the Array parked, each #=== is a GC point.
#[cold]
#[inline(never)]
fn rescue_match_splat(c: &mut Ctx, k: Value, exc: Value) -> Result<bool, Esc> {
    c.park(2, |c, p| {
        p.set(0, exc);
        let a = splat_to_array(c, k)?;
        p.set(1, a);
        let mut i = 0;
        while let Some(&x) = c.ary(p.get(1)).get(i) { if srb_rescue_match(c, x, p.get(0), false)? { return Ok(true); } i += 1; }
        Ok(false)
    })
}

pub fn srb_rescue_match(c: &mut Ctx, k: Value, exc: Value, splat: bool) -> Result<bool, Esc> {
    if splat { return rescue_match_splat(c, k, exc); }
    if is_class_or_module(k) {
        let me = lookup_method(c, class_of(k), s::eqq);
        if me == c.vm().ids.m_eqq.get() { return Ok(is_kind_of(c, exc, k)); }
        let r = funcall(c, k, s::eqq, &[exc], std::ptr::null())?;
        return Ok(r.truthy());
    }
    if !respond_to(c, k, s::eqq, true) || !k.is_heap() {
        return type_err(c, "class or module required for rescue clause");
    }
    let r = funcall(c, k, s::eqq, &[exc], std::ptr::null())?;
    Ok(r.truthy())
}

pub fn srb_when_splat(c: &mut Ctx, p: Value, subj: Value) -> Result<bool, Esc> {
    // the subject and the patterns' Array parked: #to_a and each #=== may collect
    c.park(2, |c, q| {
        q.set(0, subj);
        let a = splat_to_array(c, p)?;
        q.set(1, a);
        let cc = CallCache::default();
        let mut i = 0;
        while let Some(&x) = c.ary(q.get(1)).get(i) { if srb_eqq(c, x, q.get(0), &cc)? { return Ok(true); } i += 1; }
        Ok(false)
    })
}

#[cold]
pub fn srb_eqq(c: &mut Ctx, p: Value, subj: Value, cc: &CallCache) -> Result<bool, Esc> {
    if !redef(R_EQQ_IMM) {
        if p.is_fixnum() && subj.is_fixnum() { return Ok(p == subj); }
        if p.is_sym() { return Ok(p == subj); }
        if p == NIL || p == TRUE || p == FALSE { return Ok(p == subj); }
    }
    if is_string(p) && is_string(subj) && obj_klass(p) == vm().c_string.get() && !redef(R_STR_EQQ) { return Ok(c.str_eq(p, subj)); }
    let base = stage(c, 3)?;
    base[0].set(p); base[2].set(subj);
    // checkmatch: === is called even when private
    let r = call_cached(c, cc, s::eqq, base, 1, std::ptr::null(), CF_FCALL)?;
    Ok(r.truthy())
}

/// srb_eqq for a `when` site; an answer of the builtin Module#=== is kept in the site's memo.
#[inline(never)]
#[cold]
pub fn srb_eqq_class(c: &mut Ctx, p: Value, subj: Value, cc: &CallCache, km: &KindMemo) -> Result<bool, Esc> {
    // the pattern and the subject parked across #===
    c.park(2, |c, q| {
        q.set(0, p); q.set(1, subj);
        let r = srb_eqq(c, p, subj, cc)?;
        let (p, subj) = (q.get(0), q.get(1));
        // cc.me is what the call just ran when the cache is p's (a polymorphic site keeps others elsewhere)
        if p.is_heap() && cc.klass.get() == obj_klass(p).raw() && cc.me.get() == vm().ids.m_eqq.get() as usize {
            let (k, ser) = (class_of(subj).raw(), kind_serial());
            if km.pat.get() != p.raw() || km.ser.get() != ser { km.pat.set(p.raw()); km.ser.set(ser); for m in &km.memo { m.set(0); } }
            km.memo[kind_way(k)].set(k | r as u64);
        }
        Ok(r)
    })
}

/// defined? answers are pooled frozen US-ASCII strings.
fn defined_str(c: &mut Ctx, s: &[u8]) -> Value {
    let mut key = vec![0xff, b'd'];
    key.extend_from_slice(s);
    if let Some(&v) = vm().frozen_lits.borrow().get(&key) { return v; }
    let v = c.str_new_enc(s, ENC_ASCII);
    obj_set_flags(v, FL_FROZEN);
    let v = crate::gc::fixed(c, v);
    vm().frozen_lits.borrow_mut().insert(key, v);
    v
}

pub fn srb_defined<D: Disp>(c: &mut Ctx, _n: NodePtr, fp: Fp, kind: u32, name: Sym, recv: Lazy<D>) -> RV {
    let yes = |c: &mut Ctx, s: &[u8]| -> RV { Ok(defined_str(c, s)) };
    match kind {
        DEF_LOCALVAR => yes(c, b"local-variable"),
        DEF_SELF => yes(c, b"self"),
        DEF_NIL => yes(c, b"nil"),
        DEF_TRUE => yes(c, b"true"),
        DEF_FALSE => yes(c, b"false"),
        DEF_ASGN => yes(c, b"assignment"),
        DEF_BACKREF => yes(c, b"global-variable"),
        DEF_IVAR => if ivar_defined(c, fp[0].get(), name) { yes(c, b"instance-variable") } else { Ok(NIL) },
        DEF_GVAR => if crate::builtins::kernel::gvar_defined(c, name) { yes(c, b"global-variable") } else { Ok(NIL) },
        DEF_CVAR => {
            let k = cvar_base(c);
            if cvar_lookup(c, k, name).is_some() { yes(c, b"class variable") } else { Ok(NIL) }
        }
        DEF_CONST => {
            let cref = unsafe { (*c.frame).cref() };
            match crate::vm::with_esc_saved(c, |c, sv| { let d = const_defined_lex(c, cref, name); if !d { sv.restore(c); } d }) { true => yes(c, b"constant"), false => Ok(NIL) }
        }
        DEF_CPATH => {
            let p = match recv.call(c) { Ok(v) => v, Err(e) => { if c.esc != EscKind::Raise { return Err(e); } c.esc = EscKind::None; return Ok(NIL); } };
            // UNDEF: the scope itself is undefined
            if p == UNDEF || !is_class_or_module(p) { return Ok(NIL); }
            match const_owner_scoped(c, p, name) {
                Some(o) if !c.class(o).private_consts.contains(&name) => yes(c, b"constant"),
                _ => Ok(NIL),
            }
        }
        DEF_FCALL => {
            let slf = fp[0].get();
            if respond_to(c, slf, name, true) { return yes(c, b"method"); }
            let rm = lookup_method(c, class_of(slf), s::respond_to_missing_p);
            if !rm.is_null() && unsafe { (*rm).owner.get() } != vm().c_object.get() && unsafe { (*rm).owner.get() } != vm().m_kernel.get() {
                let t = funcall(c, slf, s::respond_to_missing_p, &[Value::sym(name), TRUE], std::ptr::null())?;
                if t.truthy() { return yes(c, b"method"); }
            }
            Ok(NIL)
        }
        DEF_METHOD => {
            let r = match recv.call(c) { Ok(v) => v, Err(e) => { if c.esc != EscKind::Raise { return Err(e); } c.esc = EscKind::None; return Ok(NIL); } };
            if r == UNDEF { return Ok(NIL); }
            let me = lookup_method(c, class_of(r), name);
            if me.is_null() {
                // respond_to_missing?
                let rm = lookup_method(c, class_of(r), s::respond_to_missing_p);
                // defined? answers nil for an exception raised while asking respond_to?
                // r parked: asking respond_to? runs Ruby code
                return crate::args::rooted(c, r, |c, r| {
                    let asked = if rm.is_null() { Ok(false) } else if !crate::string::mm_redef() { Ok(true) } else { check_respond_basic(c, r.get(), s::respond_to_missing_p) };
                    let asked = match asked { Ok(b) => b, Err(e) => { if c.esc != EscKind::Raise { return Err(e); } c.esc = EscKind::None; return Ok(NIL); } };
                    if asked
                        && unsafe { (*rm).owner.get() } != vm().c_object.get() && unsafe { (*rm).owner.get() } != vm().m_kernel.get() {
                        let t = funcall(c, r.get(), s::respond_to_missing_p, &[Value::sym(name), FALSE], std::ptr::null())?;
                        if t.truthy() { return yes(c, b"method"); }
                    }
                    Ok(NIL)
                });
            }
            let visi = unsafe { (*me).visi.get() };
            if visi == VISI_PUBLIC { return yes(c, b"method"); }
            if visi == VISI_PROTECTED && is_kind_of(c, fp[0].get(), unsafe { (*me).owner.get() }) { return yes(c, b"method"); }
            Ok(NIL)
        }
        DEF_YIELD => if unsafe { !(*c.frame).blk.is_null() } { yes(c, b"yield") } else { Ok(NIL) },
        DEF_SUPER => {
            let f = c.frame();
            if f.me.is_null() { return Ok(NIL); }
            let me = unsafe { &*f.me };
            let sm = super_method(c, class_of(fp[0].get()), me.orig_owner.get(), me.name);
            if sm.is_null() { Ok(NIL) } else { yes(c, b"super") }
        }
        _ => yes(c, b"expression"),
    }
}

fn const_defined_lex(c: &mut Ctx, cref: *const Cref, name: Sym) -> bool {
    let mut cr = cref;
    unsafe {
        while !cr.is_null() && !(*cr).prev.is_null() {
            let k = cref_klass(c, &*cr);
            if has_const(c, k, name) { return true; }
            cr = (*cr).prev;
        }
    }
    let start = if cref.is_null() { vm().c_object.get() } else { cref_klass(c, unsafe { &*cref }) };
    let _ = c;
    ancestors(c, start).iter().any(|&k| has_const(c, k, name)) || (c.class(start).is_module && has_const(c, vm().c_object.get(), name))
}

// ---- calls ---------------------------------------------------------------------------------

#[inline(always)]
pub fn make_block(c: &mut Ctx, is: &'static Iseq, fp: Fp) -> Block {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("make_block");
    let f = unsafe { &*c.frame };
    let tag = c.next_serial();
    Block {
        kind: BlockKind::Iseq(is), data: crate::heap::Member::new(NIL), self_: crate::heap::Member::new(fp[0].get()), env: crate::heap::Member::new(fp[1].get()), me: f.me, outer_blk: f.blk,
        cref: f.cref(), home_id: f.id, tag, proc_val: crate::heap::Member::new(UNDEF), defined_class: crate::heap::Member::new(f.defined_class()),
    }
}

/// One argument of a general call into the Array in slot `tmp` (read at each use: every step may collect).  `kw` is a staged slot of the caller: the
/// keywords Hash lives there while later arguments run.  A keyword argument stays on tmp's end while it is merged.
pub fn srb_callx_arg(c: &mut Ctx, ci: CiRef, i: usize, v: Value, tmp: &crate::slots::Slot, kw: &crate::slots::Slot, blkv: &mut Value) -> Result<(), Esc> {
    match ci.kinds[i] {
        AK_ARG => { c.ary_push(tmp.get(), v); }
        AK_SPLAT => {
            let a = splat_to_array(c, v)?;
            let n = c.ary(a).len();
            for j in 0..n { let x = c.ary(a)[j]; c.ary_push(tmp.get(), x); }
            // a ruby2_keywords hash at the end of a splat is passed as keywords (still on tmp while copied)
            if n > 0 {
                let last = c.ary(a)[n - 1];
                if is_hash(last) && obj_flags(last) & FL_KWHASH != 0 && kw.get() == NIL {
                    kw.set(c.hash_new());
                    let last = *c.ary(tmp.get()).last().unwrap_or(&NIL);
                    crate::hash::hash_copy_entries(c, kw.get(), last)?;
                    c.ary_mut(tmp.get()).pop();
                }
            }
        }
        AK_KW | AK_KWSPLAT => {
            if ci.kinds[i] == AK_KWSPLAT && v == NIL { if kw.get() == NIL { kw.set(c.hash_new()); } return Ok(()); }
            c.ary_push(tmp.get(), v);
            if kw.get() == NIL { kw.set(c.hash_new()); }
            let v = *c.ary(tmp.get()).last().unwrap_or(&NIL);
            let r = srb_hash_merge_kw(c, kw.get(), v);
            c.ary_mut(tmp.get()).pop();
            r?;
        }
        _ => { *blkv = v; }
    }
    Ok(())
}

fn block_from_value(c: &mut Ctx, blkv: Value, holder: &mut Block) -> Result<*const Block, Esc> {
    if blkv == NIL { return Ok(std::ptr::null()); }
    if is_proc(blkv) { return Ok(proc_block(c, blkv)); }
    if blkv.is_sym() && !redef(R_SYM_TO_PROC) {
        // &:sym under refinements remembers the scope it was written in
        let cref = unsafe { (*c.frame).cref() };
        if crate::vm::refinements_on() && cref_refinements(cref) != NIL {
            *holder = Block::cfunc(c, |_c, _a, _b, _o| Ok(NIL), NIL);
            holder.kind = BlockKind::Sym(blkv.as_sym());
            holder.cref = cref;
            return Ok(holder as *const Block);
        }
        let p = crate::builtins::proc::sym_to_proc(c, blkv)?;
        return Ok(proc_block(c, p));
    }
    if is_method_obj(blkv) {
        *holder = Block::cfunc(c, |_c, _a, _b, _o| Ok(NIL), NIL);
        holder.kind = BlockKind::Method;
        holder.data.set(blkv);
        return Ok(holder as *const Block);
    }
    block_by_to_proc(c, blkv, holder)
}
// &obj by #to_proc: obj parked while #respond_to? / #to_proc run (the block argument is in no slot)
#[cold]
#[inline(never)]
fn block_by_to_proc(c: &mut Ctx, blkv: Value, holder: &mut Block) -> Result<*const Block, Esc> {
    c.park(1, |c, q| {
        q.set(0, blkv);
        // a refined #to_proc in scope
        let refined = if crate::vm::refinements_on() { funcall_refined(c, c.cur_frame().map_or(std::ptr::null(), |f| f.cref()), blkv, s::to_proc, &[], std::ptr::null(), CF_FCALL) } else { None };
        if refined.is_some() || respond_to(c, q.get(0), s::to_proc, true) {
            let p = match refined { Some(r) => r?, None => funcall(c, q.get(0), s::to_proc, &[], std::ptr::null())? };
            // the block points into p, referenced by nothing else: the caller keeps `holder` across the call
            if is_proc(p) { holder.proc_val.set(p); return Ok(proc_block(c, p)); }
            let cls = class_path(c, real_class_of(c, q.get(0)));
            return type_err(c, format!("can't convert {} into Proc ({}#to_proc gives {})", cls, cls, class_path(c, real_class_of(c, p))));
        }
        type_err(c, format!("no implicit conversion of {} into Proc", crate::builtins::kernel::class_name_for_err(c, q.get(0))))
    })
}

/// Stage tmp (+ kw) as arguments at base and call.
pub fn srb_call_x(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, hold: &crate::slots::Slot, tmp: Value, kw: Value, blkv: Value, ci: CiRef, flags: u32, fp: Fp) -> RV {
    let keep = (tmp, kw, blkv);   // the entry copies, kept on the stack for a conservative scan (no stack scan: never read)
    let n = c.ary(tmp).len();
    let has_kw = kw != NIL && (c.hash(kw).live > 0 || ci.kinds.contains(&AK_KW));
    let total = n + if has_kw { 1 } else { 0 };
    stack_check(c, total + 4)?;
    base[1].set(tmp);
    for i in 0..n { base[2 + i].set(c.ary(tmp)[i]); }
    if has_kw { base[2 + n].set(kw); }
    c.set_sp(base, 2 + total);
    let mut holder = Block::cfunc(c, |_c, _a, _b, _o| Ok(NIL), NIL);
    let mut lit;
    let blk: *const Block = if let Some(is) = ci.blk {
        lit = make_block(c, is, fp);
        &lit
    } else { block_from_value(c, blkv, &mut holder)? };
    let fl = flags & !CF_ATTR | if has_kw { CF_KW | if !ci.kinds.contains(&AK_KW) { CF_KW_SPLAT } else { 0 } } else { 0 };
    // `hold` (node_call_x stages it under base for an attribute assignment): the assigned value waits there, a moving GC updates the slot, not a local
    let attr = flags & CF_ATTR != 0 && total > 0;
    if attr { hold.set(base[1 + total].get()); }
    let r = call_cached(c, cc, mid, base, total as u32, blk, fl);
    std::hint::black_box(&keep);
    let r = match r {
        Err(e) if ci.blk.is_some() && c.esc == EscKind::Break && c.esc_tag == unsafe { (*blk).tag } => { let _ = e; c.esc = EscKind::None; Ok(c.esc_val) }
        r => r,
    };
    lit = holder; let _ = lit;
    if attr { r.map(|_| hold.get()) } else { r }
}

/// A call whose only argument is a splat (no block, keywords or attribute assignment).
#[inline(always)]
pub fn srb_splat1(ci: CiRef, flags: u32) -> bool {
    ci.kinds.len() == 1 && ci.kinds[0] == AK_SPLAT && ci.blk.is_none() && flags & CF_ATTR == 0
}

/// `f(*a)` (srb_splat1): an Array's elements staged directly; anything else as srb_call_x.
#[inline(never)]
pub fn srb_call_splat1(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, v: Value, ci: CiRef, flags: u32, fp: Fp) -> RV {
    let n = if is_array(v) { c.ary_len(v) } else { usize::MAX };
    // a ruby2_keywords hash at the end is passed as keywords: the general path
    let kwh = n != usize::MAX && n > 0 && { let l = c.ary(v)[n - 1]; is_hash(l) && crate::heap::obj_flags(l) & FL_KWHASH != 0 };
    if n == usize::MAX || kwh {
        // v in base[2] while tmp is made; base[2] is then the keywords slot (node_call_x staged 3)
        base[2].set(v);
        let tmp = c.ary_new();
        base[1].set(tmp);
        let v = base[2].get();
        base[2].set(NIL);
        let mut blkv = NIL;
        srb_callx_arg(c, ci, 0, v, &base[1], &base[2], &mut blkv)?;
        return srb_call_x(c, cc, mid, base, &base[0], base[1].get(), base[2].get(), blkv, ci, flags, fp);   // no attribute assignment here: hold unused
    }
    stack_check(c, n + 4)?;
    base[1].set(v);
    for i in 0..n { base[2 + i].set(c.ary(v)[i]); }
    c.set_sp(base, 2 + n);
    call_cached(c, cc, mid, base, n as u32, std::ptr::null(), flags)
}

pub fn srb_super(c: &mut Ctx, base: Stk, tmp: Value, kw: Value, blkv: Value, ci: CiRef, fp: Fp, _zsuper: bool) -> RV {
    let keep = (tmp, kw, blkv);   // as srb_call_x
    let f = c.frame();
    if f.me.is_null() { return err(c, vm().c_runtime_error.get(), "super called outside of method"); }
    let me = unsafe { &*f.me };
    let slf = fp[0].get();
    let klass = class_of(slf);
    // the defining method's owner, whatever self / cref the block runs under (instance_eval sets defined_class to the singleton class)
    let owner = me.orig_owner.get();
    let sm = super_method(c, klass, owner, me.name);
    let fblk = f.blk;
    let n = c.ary(tmp).len();
    let has_kw = kw != NIL && (c.hash(kw).live > 0 || ci.kinds.contains(&AK_KW));
    let total = n + if has_kw { 1 } else { 0 };
    stack_check(c, total + 4)?;
    base[0].set(slf);
    base[1].set(tmp);
    for i in 0..n { base[2 + i].set(c.ary(tmp)[i]); }
    if has_kw { base[2 + n].set(kw); }
    c.set_sp(base, 2 + total);
    let mut holder = Block::cfunc(c, |_c, _a, _b, _o| Ok(NIL), NIL);
    let lit;
    let blk: *const Block = if let Some(is) = ci.blk {
        lit = make_block(c, is, fp);
        &lit
    } else if ci.kinds.contains(&AK_BLOCK) {
        block_from_value(c, blkv, &mut holder)?
    } else { fblk };
    // make_block / block_from_value may collect: the receiver is read back from the staged slot (stale-Value writer: this `slf`, then invoke wrote it into the callee's frame)
    let slf = crate::gc::kept(&base[0], slf);
    let fl = CF_FCALL | CF_SUPER | if has_kw { CF_KW | if !ci.kinds.contains(&AK_KW) { CF_KW_SPLAT } else { 0 } } else { 0 };
    let r = if sm.is_null() {
        if !c.class(owner).is_module && !is_kind_of(c, slf, owner) { return srb_super_wrong_type(c, slf, owner); }
        let mm = lookup_method(c, klass, s::method_missing);
        if !mm.is_null() && unsafe { (*mm).owner.get() } != vm().c_basic_object.get() {
            method_missing(c, slf, me.name, base, total as u32, blk, fl)
        } else {
            no_method_error(c, slf, me.name, CF_SUPER)
        }
    } else {
        invoke(c, sm, slf, base, total as u32, blk, fl)
    };
    c.set_sp(base, 0);
    std::hint::black_box((&keep, &holder));
    match r {
        Err(e) if ci.blk.is_some() && c.esc == EscKind::Break && c.esc_tag == unsafe { (*blk).tag } => { let _ = e; c.esc = EscKind::None; Ok(c.esc_val) }
        r => r,
    }
}

#[cold]
#[inline(never)]
fn srb_super_wrong_type(c: &mut Ctx, slf: Value, owner: Value) -> RV {
    let have = crate::builtins::kernel::class_name_for_err(c, slf);
    let want = class_path(c, owner);
    type_err(c, format!("self has wrong type to call super in this context: {have} (expected {want})"))
}

pub fn srb_no_block(c: &mut Ctx) -> RV { err(c, vm().c_local_jump_error.get(), "no block given (yield)") }

/// A yield site's feedback: which block iseq it ran.
#[inline(always)]
pub fn srb_yield_note(yc: &YieldCache, blk: *const Block) {
    if let BlockKind::Iseq(is) = unsafe { (*blk).kind } { yc.note(is as usize); } else { yc.seen.set(1); }
}

/// A baked yield site whose compiled-in block (entry hash h) did not match: arm the site's
/// guard if this block is that one, then yield out of line.
#[inline(never)]
pub fn srb_yield_miss(c: &mut Ctx, yc: &YieldCache, h: u64, blk: *const Block, base: Stk, k: u32) -> RV {
    srb_yield_note(yc, blk);
    if let BlockKind::Iseq(is) = unsafe { (*blk).kind } {
        let bentry = unsafe { (*is).bentry };
        if !bentry.is_null() && crate::node::hash_node(bentry) == h { yc.fast.set(is as usize); }
    }
    srb_yield_staged(c, blk, base, k)
}

#[inline(always)]
pub fn srb_yield_staged(c: &mut Ctx, blk: *const Block, base: Stk, k: u32) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("yield: node_yield");
    let b = unsafe { &*blk };
    if let Some(is) = block_fast(c, b, k as usize) {
        stack_check(c, is.nlocals as usize + 16)?;
        c.set_sp(base, 0);
        let r = run_block_fast(c, b, is, base, k);
        c.set_sp(base, 0);
        return r;
    }
    if let BlockKind::Iseq(is) = b.kind {
        let is = unsafe { &*is };
        base[0].set(b.self_.get());
        let lam = is_lambda_block(c, blk);
        let r = run_block_iseq(c, b, is, base, k, std::ptr::null(), lam, std::ptr::null(), false);
        c.set_sp(base, 0);
        return r;
    }
    let args = to_vec(&base[2..2 + k as usize]);
    let r = invoke_block_full(c, b, &args, std::ptr::null(), b.self_.get(), false, std::ptr::null(), false);
    c.set_sp(base, 0);
    r
}

pub fn srb_yield_x(c: &mut Ctx, tmp: Value, kw: Value) -> RV {
    let blk = unsafe { (*c.frame).blk };
    if blk.is_null() { return srb_no_block(c); }
    let mut args = c.ary(tmp).to_vec();
    // an empty **h still counts as "keywords given" for an iseq block (no auto-splat for non-simple blocks)
    let has_kw = kw != NIL && (c.hash(kw).live > 0 || matches!(unsafe { (*blk).kind }, BlockKind::Iseq(_)) && !is_lambda_block(c, blk));
    if has_kw { args.push(kw); }
    let b = unsafe { &*blk };
    invoke_block_full(c, b, &args, std::ptr::null(), b.self_.get(), false, std::ptr::null(), has_kw)
}

/// `lambda` was defined somewhere after boot: a literal `lambda { }` asks which method it calls.
pub static LAMBDA_REDEF: AtomicBool = AtomicBool::new(false);
/// :"#{...}": a String with invalid bytes is no Symbol (rb_str_intern's EncodingError).
pub fn srb_dsym(c: &mut Ctx, s: Value) -> RV {
    let enc = c.str_enc(s);
    if !crate::builtins::encoding::is_valid(enc, c.str_bytes(s)) {
        let ins = crate::builtins::kernel::inspect_str(c, s)?;
        let msg = format!("invalid symbol in encoding {} :{}", crate::builtins::encoding::enc_name(enc), ins);
        return err(c, vm().c_encoding_error.get(), msg);
    }
    Ok(c.str_to_sym(s))
}

pub fn srb_lambda(c: &mut Ctx, is: &'static Iseq, fp: Fp) -> RV {
    let b = make_block(c, is, fp);
    if LAMBDA_REDEF.load(Relaxed) && !is.arrow.get() {
        let slf = fp[0].get();
        let me = lookup_method(c, class_of(slf), s::lambda);
        if c.me_ref(me).is_some_and(|m| m.owner.get() != vm().m_kernel.get()) { return with_block_held(c, &b, |c| funcall(c, slf, s::lambda, &[], &b)); }
    }
    let p = block_to_proc(c, &b)?;
    c.proc_data_mut(p).is_lambda = true;

    Ok(p)
}

#[cold]
pub fn srb_binop(c: &mut Ctx, a: Value, b: Value, mid: Sym, line: Pos, cc: &OpCc) -> RV {
    let base = stage(c, 3)?;
    base[0].set(a); base[2].set(b);
    c.frame_mut().pos = line;
    call_cached(c, cc.get(), mid, base, 1, std::ptr::null(), 0)
}

#[cold]
pub fn srb_eq(c: &mut Ctx, a: Value, b: Value, line: Pos, cc: &OpCc) -> RV {
    if is_string(a) && is_string(b) && obj_klass(a) == vm().c_string.get() && !redef(R_STR_EQ) { return Ok(Value::bool(c.str_eq(a, b))); }

    srb_binop(c, a, b, s::eq, line, cc)
}

pub fn srb_aset(c: &mut Ctx, a: Value, b: Value, v: Value, line: Pos, cc: &OpCc) -> RV {
    // the value answered parked: the callee may reassign its parameter slot
    c.park(1, |c, q| {
        q.set(0, v);
        let base = stage(c, 4)?;
        base[0].set(a); base[2].set(b); base[3].set(v);
        c.frame_mut().pos = line;
        call_cached(c, cc.get(), s::aset, base, 2, std::ptr::null(), 0)?;
        Ok(q.get(0))
    })
}

// ---- definitions --------------------------------------------------------------------------

fn cref_class(c: &Ctx) -> Value {
    let cr = unsafe { (*c.frame).cref() };
    if cr.is_null() { vm().c_object.get() } else { unsafe { (*cr).klass.get() } }
}

pub fn define_iseq_method(c: &mut Ctx, klass: Value, mid: Sym, is: &'static Iseq, visi: u8) -> Result<(), Esc> {
    let mut cref = c.frame().cref();
    // defined in instance_eval / class_exec: nested defs in its body go to the same target
    let dc = c.frame().defined_class();
    if dc.is_heap() && c.frame().kind != FK_CLASS && dc != cref_class(c) { cref = crate::vm::cref_with_def_target(c, cref, dc); }
    let me = new_me_cref(mid, klass, visi, MKind::Iseq(is), cref);
    note_redefinition(c, klass, mid);
    define_user_method(c, klass, mid, me)
}

/// rb_class_modify_check: a frozen class (a singleton one: named by its object) cannot get methods.
pub fn class_modify_check(c: &mut Ctx, klass: Value) -> Result<(), Esc> {
    if !is_frozen(klass) { return Ok(()); }
    let t = if c.class(klass).is_singleton { c.class(klass).attached } else { klass };
    Err(raise_frozen(c, t))
}

/// The visibility of the class body / top level a block frame comes from (public: a method's, or gone).
pub fn home_scope_visi(c: &Ctx, f: &crate::vm::Frame) -> u8 {
    let home = c.block_copy(f.self_blk()).map_or(f.id, |b| b.home_id);
    let mut p = c.prev_frame(f);
    while let Some(pf) = p {
        if pf.id == home && pf.kind != FK_BLOCK && pf.kind != FK_LAMBDA && pf.kind != FK_CFUNC {
            return if pf.kind == FK_CLASS || pf.kind == FK_TOP || pf.kind == FK_EVAL { pf.visi } else { VISI_PUBLIC };
        }
        p = c.prev_frame(pf);
    }
    VISI_PUBLIC
}

/// A frame's definee when instance_eval / instance_exec ran on an object without a singleton class (CRuby's nil cref class).
pub const NO_DEFINEE: Value = FALSE;
/// instance_eval / instance_exec's definee: the singleton class, nil / true / false's class, or NO_DEFINEE.
pub fn eval_definee(c: &mut Ctx, v: Value) -> Value {
    if v == NIL || v == TRUE || v == FALSE { return class_of(v); }
    if lacks_singleton(c, v) { return NO_DEFINEE; }
    singleton_class(c, v)
}
/// Integer / Float / Symbol: no singleton class (singleton_class_for_eval's nil).
pub fn lacks_singleton(_c: &Ctx, v: Value) -> bool {
    if v == NIL || v == TRUE || v == FALSE { return false; }
    if !v.is_heap() { return true; }
    let k = class_of(v);
    k == vm().c_float.get() || k == vm().c_integer.get() || k == vm().c_symbol.get() || is_fstring(_c, v)
}
/// A string of the -"str" pool (CRuby's fstring table): it cannot have a singleton class.
pub fn is_fstring(c: &Ctx, v: Value) -> bool {
    if !crate::object::is_string(v) || obj_flags(v) & FL_FROZEN == 0 { return false; }
    vm().frozen_lits.borrow().get(c.str_bytes(v)).is_some_and(|&p| p == v)
}
/// The class `def` / alias / undef work on in this frame.
fn def_class(c: &mut Ctx) -> Result<Value, Esc> {
    let f = c.frame();
    // a block run by instance_eval / class_exec: its definee
    if f.kind != FK_CLASS && f.defined_class() != NIL {
        if f.defined_class() == NO_DEFINEE { return type_err(c, "can't define singleton"); }
        return Ok(f.defined_class());
    }
    let t = c.cref_ref(f.cref()).map_or(NIL, |x| x.def_target.get());
    if t == NIL { return Ok(cref_class(c)); }
    // instance_eval with a String on an object without a singleton class yet (cref: its class)
    if lazy_target(t) { return Ok(singleton_class(c, t)); }
    Ok(t)
}

/// block_given? in frame `f`: a define_method body's frame holds the call's block (break / &b), but
/// block_given? asks about the defining scope's block, as yield does.
pub fn frame_block_given(c: &Ctx, f: &Frame) -> bool {
    // the body and the blocks in it run with the define_method entry as their me
    match c.me_ref(f.me).and_then(|m| m.bmethod()) {
        Some(p) => !c.proc_data(p).blk.outer_blk.is_null(),
        _ => !f.blk.is_null(),
    }
}
#[cold]
pub fn srb_block_given_slow(c: &Ctx) -> bool { frame_block_given(c, c.frame()) }

pub fn srb_def(c: &mut Ctx, mid: Sym, is: &'static Iseq, _fp: Fp) -> RV {
    let klass = crate::args::Fixed::class(def_class(c)?).get();   // classes never move
    let f = c.frame();
    let mut visi = if f.kind == FK_CLASS || f.kind == FK_TOP || f.kind == FK_EVAL || (f.kind == FK_BLOCK && f.defined_class() == klass) { f.visi } else { VISI_PUBLIC };
    // a block (or lambda) run where it was made: the scope visibility of its class body / top level
    if (f.kind == FK_BLOCK || f.kind == FK_LAMBDA) && f.defined_class() == NIL && f.visi == VISI_PUBLIC { visi = home_scope_visi(c, f); }
    // eval at top level defines private methods; a def in a method body is public
    if klass == vm().c_object.get() && f.kind == FK_EVAL && unsafe { (*f.cref()).prev.is_null() } { visi = VISI_PRIVATE; }
    class_modify_check(c, klass)?;
    if visi != VISI_MODFUNC && !c.class(klass).is_singleton && (mid == s::initialize || mid == s::initialize_copy || mid == s::respond_to_missing_p
        || mid == s::mid_initialize_dup || mid == s::mid_initialize_clone) { visi = VISI_PRIVATE; }
    if visi == VISI_MODFUNC {
        define_iseq_method(c, klass, mid, is, VISI_PRIVATE)?;
        let sk = singleton_class(c, klass);
        define_iseq_method(c, sk, mid, is, VISI_PUBLIC)?;
        crate::builtins::object::call_method_added(c, klass, mid)?;
        crate::builtins::object::call_method_added(c, sk, mid)?;
        return Ok(Value::sym(mid));
    }
    define_iseq_method(c, klass, mid, is, visi)?;
    crate::builtins::object::call_method_added(c, klass, mid)?;
    Ok(Value::sym(mid))
}

pub fn srb_sdef(c: &mut Ctx, recv: Value, mid: Sym, is: &'static Iseq) -> RV {
    // nil / true / false: their class, as CRuby's singleton_class
    if lacks_singleton(c, recv) { return type_err(c, "can't define singleton"); }
    // the chilled warning inside modify_check_slow collects: recv is parked and read back (stale-Value writer: this `recv`)
    let recv = if recv.is_heap() && obj_flags(recv) & (FL_FROZEN | FL_CHILLED_ANY) != 0 { c.park(1, |c, p| { p.set(0, recv); crate::vm::modify_check_slow(c, recv)?; Ok(p.get(0)) })? } else { recv };
    let k = singleton_class(c, recv);
    if k.is_heap() { class_modify_check(c, k)?; }
    define_iseq_method(c, k, mid, is, VISI_PUBLIC)?;
    crate::builtins::object::call_method_added(c, k, mid)?;
    Ok(Value::sym(mid))
}

/// Run a class/module body: self = klass, cref pushed.
pub fn run_class_body(c: &mut Ctx, klass: Value, is: &'static Iseq) -> RV {
    let base = c.top();
    stack_check(c, is.nlocals as usize + 8)?;
    let outer_cref = unsafe { (*c.frame).cref() };
    let cref = new_cref(klass, outer_cref);
    let mut fr = Frame::empty(base);
    fr.prev = c.frame; fr.iseq = is; fr.kind = FK_CLASS; fr.visi = VISI_PUBLIC;
    fr.id = c.next_serial(); fr.cref = cref; fr.pos = Pos::info(&is.info.line);
    base[0].set(klass); base[1].set(NIL);
    nil_fill(base, 2, is.nlocals as usize);
    c.set_sp(base, is.nlocals as usize);
    if is.env_size > 0 {
        let env = c.alloc(vm().c_env.get(), Body::Env(crate::envvals::EnvVals::new(is.env_size as usize), NIL));
        base[1].set(env);
    }
    c.frame = &mut fr.h;
    let r = run_iseq_body(c, is, base, EV_CLASS, EV_END);
    c.frame = fr.prev;
    c.set_sp(base, 0);
    r
}

/// "X is not a class", with where X was defined (vm_check_if_class).
fn not_a(c: &mut Ctx, outer: Value, name: Sym, what: &str) -> RV {
    let mut m = format!("{} is not a {}", sym_str(name), what);
    if let Some((f, l)) = c.class(outer).const_loc_of(name) { m.push_str(&format!("\n{}:{}: previous definition of {} was here", f, l, sym_str(name))); }
    type_err(c, m)
}

/// `class A::B` / `module A::B` reopening a private constant: rb_public_const_get_at's error.
fn scoped_private_reopen(c: &mut Ctx, outer: Value, name: Sym) -> RV {
    crate::builtins::object::PRIVATE_REF.set(Some((outer, name)));
    let r = const_missing(c, outer, name);
    crate::builtins::object::PRIVATE_REF.set(None);
    r
}

pub fn srb_class(c: &mut Ctx, outer: Value, name: Sym, sup: Value, is: &'static Iseq, _fp: Fp) -> RV {
    let scoped = outer != UNDEF;
    // sup (an arbitrary object until checked) rides along cbase, whose lazy singleton_class may collect
    let (outer, sup) = if outer == UNDEF { cbase_keep(c, sup)? } else { (outer, sup) };
    let outer = if outer == NIL && !scoped { vm().c_object.get() } else { outer };
    if !is_class_or_module(outer) {
        let s = crate::builtins::kernel::inspect_str(c, outer)?;
        return type_err(c, format!("{} is not a class/module", s));
    }
    if sup != UNDEF && !(is_class_or_module(sup) && !c.class(sup).is_module) {
        return type_err(c, format!("superclass must be an instance of Class (given an instance of {})", class_path(c, real_class_of(c, sup))));
    }
    let sup = crate::args::Fixed::class(sup).get();   // UNDEF or a class
    let existing = const_get_at(c, outer, name).or_else(|| if outer == vm().c_object.get() { None } else { None });
    let existing = match existing {
        Some(v) => Some(v),
        None => {
            if c.class(outer).autoload.contains_key(&name) { do_autoload(c, outer, name)? } else { None }
        }
    };
    let klass = match existing {
        Some(k) => {
            if scoped && c.class(outer).private_consts.contains(&name) { return scoped_private_reopen(c, outer, name); }
            if !is_class_or_module(k) || c.class(k).is_module { return not_a(c, outer, name, "class"); }
            if sup != UNDEF && c.class(k).superclass != sup {
                let mut real_sup = c.class(k).superclass;
                while real_sup != NIL && c.class(real_sup).is_singleton { real_sup = c.class(real_sup).superclass; }
                if real_sup != sup { return type_err(c, format!("superclass mismatch for class {}", sym_str(name))); }
            }
            k
        }
        None => {
            let s = if sup == UNDEF { vm().c_object.get() } else { sup };
            if s == vm().c_class.get() { return type_err(c, "can't make subclass of Class"); }
            if c.class(s).is_singleton { return type_err(c, "can't make subclass of singleton class"); }
            let k = new_class(c, s);
            name_class(c, k, outer, name);
            const_set_here(c, outer, name, k)?;
            crate::builtins::object::call_inherited(c, s, k)?;
            k
        }
    };
    run_class_body(c, klass, is)
}

pub fn srb_module(c: &mut Ctx, outer: Value, name: Sym, is: &'static Iseq, _fp: Fp) -> RV {
    let scoped = outer != UNDEF;
    let outer = if outer == UNDEF {
        cbase(c)
    } else { outer };
    if !is_class_or_module(outer) {
        let s = crate::builtins::kernel::inspect_str(c, outer)?;
        return type_err(c, format!("{} is not a class/module", s));
    }
    // reopening an autoload constant loads it first (as srb_class does)
    let existing = match const_get_at(c, outer, name) {
        None if c.class(outer).autoload.contains_key(&name) => do_autoload(c, outer, name)?,
        x => x,
    };
    let m = match existing {
        Some(m) => {
            if scoped && c.class(outer).private_consts.contains(&name) { return scoped_private_reopen(c, outer, name); }
            if !is_class_or_module(m) || !c.class(m).is_module { return not_a(c, outer, name, "module"); }
            m
        }
        None => {
            let m = new_module(c);
            name_class(c, m, outer, name);
            const_set_here(c, outer, name, m)?;
            m
        }
    };
    run_class_body(c, m, is)
}

pub fn srb_sclass(c: &mut Ctx, recv: Value, is: &'static Iseq, _fp: Fp) -> RV {
    if recv.is_fixnum() || recv.is_sym() || recv.is_flonum() || is_bignum(recv) || is_heap_float(recv) {
        return type_err(c, "can't define singleton");
    }
    let k = singleton_class(c, recv);
    let body_id = c.serial + 1;   // the id run_class_body gives its frame
    let r = run_class_body(c, k, is);
    // `return` in `class << x` returns from the enclosing method
    if r.is_err() && c.esc == EscKind::Return && c.esc_tag == body_id {
        let v = c.esc_val;
        if c.frame().kind == FK_BLOCK { return srb_block_return(c, v); }
        c.esc_tag = c.frame().id;
    }
    r
}

pub fn srb_alias(c: &mut Ctx, newname: Value, oldname: Value) -> RV {
    let (newname, oldname) = (newname.as_sym(), oldname.as_sym());   // Symbols, read before def_class collects
    let klass = crate::args::Fixed::class(def_class(c)?).get();
    crate::builtins::object::alias_method(c, klass, newname, oldname)?;
    Ok(NIL)
}

pub fn srb_undef(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    if v.is_sym() {
        let mid = v.as_sym();
        let klass = crate::args::Fixed::class(def_class(c)?).get();
        return crate::builtins::object::undef_method(c, klass, mid);
    }
    // a dynamic name (a String): parked across def_class
    c.park(1, |c, p| {
        p.set(0, v);
        let klass = crate::args::Fixed::class(def_class(c)?).get();
        let mid = c.str_to_sym(p.get(0)).as_sym();
        crate::builtins::object::undef_method(c, klass, mid)
    })
}

// ---- multiple assignment ------------------------------------------------------------------

/// rb_check_funcall's test: a redefined respond_to? is asked (mid, true); else the method table.
pub fn check_respond(c: &mut Ctx, v: Value, mid: Sym) -> Result<bool, Esc> {
    let rt = lookup_method(c, class_of(v), s::respond_to_p);
    if !rt.is_null() && rt != search_method(c, vm().m_kernel.get(), s::respond_to_p) { return crate::string::ask_respond_to(c, v, rt, mid); }
    if respond_to(c, v, mid, true) { return Ok(true); }
    // check_funcall_missing: a redefined respond_to_missing? may answer for method_missing
    let rm = lookup_method(c, class_of(v), s::respond_to_missing_p);
    if c.me_ref(rm).is_some_and(|m| m.owner.get() != vm().c_object.get() && m.owner.get() != vm().m_kernel.get()) {
        return Ok(funcall(c, v, s::respond_to_missing_p, &[Value::sym(mid), TRUE], std::ptr::null())?.truthy());
    }
    Ok(false)
}

/// The respond_to? half of rb_check_funcall: a redefined respond_to? must say yes to `mid`.
fn check_respond_basic(c: &mut Ctx, v: Value, mid: Sym) -> Result<bool, Esc> {
    let rt = lookup_method(c, class_of(v), s::respond_to_p);
    if !rt.is_null() && rt != search_method(c, vm().m_kernel.get(), s::respond_to_p) { return crate::string::ask_respond_to(c, v, rt, mid); }
    Ok(true)
}

pub fn srb_masgn_array(c: &mut Ctx, rhs: Value, _splat: bool) -> RV {
    if is_array(rhs) { return Ok(rhs); }
    if conv_target(rhs) && !is_hash(rhs) && !is_string(rhs) { return masgn_conv(c, rhs); }
    Ok(c.ary_new_from(&[rhs]))
}
/// rhs parked: #respond_to? / #to_ary run Ruby code, and rhs is read again after them.
#[inline(never)]
fn masgn_conv(c: &mut Ctx, rhs: Value) -> RV {
    c.park(1, |c, p| {
        p.set(0, rhs);
        if check_respond(c, rhs, s::to_ary)? {
            let r = funcall(c, p.get(0), s::to_ary, &[], std::ptr::null())?;
            if is_array(r) { return Ok(r); }
            if r != NIL { return type_err(c, format!("can't convert {} to Array", class_path(c, real_class_of(c, p.get(0))))); }
        }
        Ok(c.ary_new_from(&[p.get(0)]))
    })
}

pub fn srb_masgn_elem(c: &mut Ctx, a: Value, idx: u32, kind: u32, post: u32) -> Value {
    let n = c.ary_len(a);
    match kind {
        0 => c.ary_get(a, idx as usize),
        1 => {
            let s = idx as usize;
            let e = n.saturating_sub(post as usize);
            if s < e { c.ary_from_vec(c.ary(a)[s..e].to_vec()) } else { c.ary_new() }
        }
        _ => {
            // post element idx after kind - 2 front elements; too few: posts take the rest from its start
            let front = kind as usize - 2;
            if n >= front + post as usize { c.ary_get(a, n - post as usize + idx as usize) } else { c.ary_get(a, front + idx as usize) }
        }
    }
}

pub fn srb_unsupported(c: &mut Ctx, what: Str) -> RV {
    err(c, vm().c_not_impl_error.get(), String::from_utf8_lossy(what))
}

/// Pattern matching asks `respond_to?` (so respond_to_missing? counts).
fn pm_responds(c: &mut Ctx, v: Value, name: &[u8]) -> Result<bool, Esc> {
    if respond_to(c, v, intern(name), false) { return Ok(true); }
    Ok(funcall(c, v, intern(b"respond_to?"), &[Value::sym(intern(name))], std::ptr::null())?.truthy())
}

// The pattern-matching specials that run Ruby code: out of line, their parks stay out of srb_special.
#[cold]
#[inline(never)]
fn special_nomatch_msg(c: &mut Ctx, v: Value) -> RV {
    c.park(2, |c, p| {
        // v parked (slot 0): its elements are read again after the inspect; the exception in slot 1
        p.set(0, v);
        let subj = c.ary_get(p.get(0), 0);
        let s = crate::builtins::kernel::inspect_str(c, subj)?;
        let why = c.ary_get(p.get(0), 1);
        if is_array(why) {
            // [message, matchee, key]: a missing Hash key
            let msg = format!("{}: {}", s, String::from_utf8_lossy(c.str_bytes(c.ary(why)[0])));
            let e = make_exception(c, vm().c_no_matching_pattern_key_error.get(), &msg);
            p.set(1, e);
            let recv = c.ary(c.ary_get(p.get(0), 1))[1];
            ivar_set_raw(c, p.get(1), s::receiver, recv);
            let key = c.ary(c.ary_get(p.get(0), 1))[2];
            ivar_set_raw(c, p.get(1), s::key, key);
            return Err(raise_exc(c, p.get(1)));
        }
        let msg = if why == NIL { s } else { format!("{}: {}", s, String::from_utf8_lossy(c.str_bytes(why))) };
        err(c, vm().c_no_matching_pattern_error.get(), msg)
    })
}
#[cold]
#[inline(never)]
fn special_hash_except(c: &mut Ctx, v: Value) -> RV {
    c.park(2, |c, p| {
        // v (slot 0) and the result (slot 1) parked: hash_new and each hash_aset are GC points
        p.set(0, v);
        let out = c.hash_new();
        p.set(1, out);
        if is_hash(c.ary_get(p.get(0), 0)) {
            let mut i = 0;
            while let Some((k, x)) = c.hash_entry_at(c.ary_get(p.get(0), 0), i) {
                i += 1;
                if k == UNDEF || c.ary(c.ary_get(p.get(0), 1)).contains(&k) { continue; }
                hash_aset(c, p.get(1), k, x)?;
            }
        }
        Ok(p.get(1))
    })
}
#[cold]
#[inline(never)]
fn special_deconstruct(c: &mut Ctx, v: Value) -> RV {
    c.park(1, |c, p| {
        // v parked: it is used again after #respond_to? ran
        p.set(0, v);
        let mid = intern(b"deconstruct");
        // a refinement's #deconstruct is used; an Array whose #deconstruct is Array's own is itself
        if let Some(r) = funcall_refined(c, std::ptr::null(), v, mid, &[], std::ptr::null(), 0) {
            let r = r?;
            if !is_array(r) { return type_err(c, "deconstruct must return Array"); }
            return Ok(r);
        }
        if is_array(v) && c.me_ref(lookup_method(c, class_of(v), mid)).is_some_and(|m| m.owner.get() == vm().c_array.get() && matches!(m.kind, MKind::Cfunc(..))) { return Ok(v); }
        if pm_responds(c, v, b"deconstruct")? {
            let r = funcall(c, p.get(0), intern(b"deconstruct"), &[], std::ptr::null())?;
            if !is_array(r) { return type_err(c, "deconstruct must return Array"); }
            return Ok(r);
        }
        Ok(NIL)
    })
}
#[cold]
#[inline(never)]
fn special_deconstruct_keys(c: &mut Ctx, v: Value) -> RV {
    c.park(1, |c, p| {
        // v parked: subj and keys are read from it again after #respond_to? ran
        p.set(0, v);
        let subj = c.ary(v)[0]; let keys = c.ary(v)[1];
        let mid = intern(b"deconstruct_keys");
        if let Some(r) = funcall_refined(c, std::ptr::null(), subj, mid, &[keys], std::ptr::null(), 0) {
            let r = r?;
            if !is_hash(r) { return type_err(c, "deconstruct_keys must return Hash"); }
            return Ok(r);
        }
        if is_hash(subj) && c.me_ref(lookup_method(c, class_of(subj), mid)).is_some_and(|m| m.owner.get() == vm().c_hash.get() && matches!(m.kind, MKind::Cfunc(..))) { return Ok(subj); }
        if pm_responds(c, subj, b"deconstruct_keys")? {
            let (subj, keys) = (c.ary_get(p.get(0), 0), c.ary_get(p.get(0), 1));
            let r = funcall(c, subj, intern(b"deconstruct_keys"), &[keys], std::ptr::null())?;
            if !is_hash(r) { return type_err(c, "deconstruct_keys must return Hash"); }
            return Ok(r);
        }
        Ok(NIL)
    })
}

pub fn srb_special<D: Disp>(c: &mut Ctx, _n: NodePtr, _fp: Fp, kind: u32, arg: Lazy<D>) -> RV {
    let v = arg.call(c)?;
    match kind {
        SP_IS_NIL => Ok(Value::bool(v == NIL)),
        SP_NOMATCH => {
            let s = crate::builtins::kernel::inspect_str(c, v)?;
            err(c, vm().c_no_matching_pattern_error.get(), s)
        }
        SP_NOMATCH_MSG => special_nomatch_msg(c, v),
        SP_TOPLEVEL_BINDING => { crate::builtins::binding::set_main_toplevel(c, v)?; Ok(NIL) }
        SP_EVAL_RETURN => srb_eval_return(c, v),
        SP_SPLAT_ANY => {
            let a = splat_to_array(c, v)?;
            Ok(Value::bool(c.ary(a).iter().any(|x| x.truthy())))
        }
        SP_ZSUPER_NO_METHOD => {
            if c.me_ref(c.frame().me).is_some_and(|m| matches!(m.kind, MKind::Bmethod)) {
                return err(c, vm().c_runtime_error.get(), "implicit argument passing of super from method defined by define_method() is not supported. Specify all arguments explicitly.");
            }
            err(c, vm().c_no_method_error.get(), "super called outside of method")
        }
        SP_PM_MSG => c.park(1, |c, p| {
            // v parked: its elements are read again after each inspect (a GC point)
            p.set(0, v);
            let a = |c: &Ctx, i: usize| c.ary_get(p.get(0), i);
            let insp = |c: &mut Ctx, i: usize| { let x = a(c, i); crate::gc::eval(c, |c| crate::builtins::kernel::inspect_str(c, x)) };
            let msg = match a(c, 0).as_fix() {
                PM_EQQ => { let l = insp(c, 1)?; format!("{} === {} does not return true", l, insp(c, 2)?) }
                PM_GUARD => "guard clause does not return true".to_string(),
                PM_ARY if a(c, 2) == NIL => format!("{} does not respond to #deconstruct", insp(c, 1)?),
                PM_ARY => { let s = insp(c, 2)?; format!("{} length mismatch (given {}, expected {}{})", s, c.ary(a(c, 2)).len(), a(c, 3).as_fix(), if a(c, 4) == TRUE { "" } else { "+" }) }
                PM_DECON => format!("{} does not respond to #deconstruct", insp(c, 1)?),
                PM_FIND => format!("{} does not match to find pattern", insp(c, 1)?),
                PM_DECONK => format!("{} does not respond to #deconstruct_keys", insp(c, 1)?),
                PM_KEY => {
                    let t = format!("key not found: {}", insp(c, 2)?);
                    let m = c.str_new(t.as_bytes());
                    return Ok(c.ary_new_from(&[m, a(c, 1), a(c, 2)]));
                }
                PM_REST => format!("rest of {} is not empty", insp(c, 1)?),
                _ => format!("{} is not empty", insp(c, 1)?),
            };
            Ok(c.str_new(msg.as_bytes()))
        }),
        SP_NAMED_CAPTURE => {
            let m = crate::builtins::svar::last_match(c);
            if m == NIL { return Ok(NIL); }
            Ok(crate::regexp::named_match(c, m, v.as_sym()))
        }
        SP_DECONSTRUCT => special_deconstruct(c, v),
        SP_LEN_EQ | SP_LEN_GE => {
            let a = c.ary(v)[0]; let k = c.ary(v)[1].as_fix() as usize;
            if !is_array(a) { return Ok(FALSE); }
            let n = c.ary(a).len();
            Ok(Value::bool(if kind == SP_LEN_EQ { n == k } else { n >= k }))
        }
        SP_DECONSTRUCT_KEYS => special_deconstruct_keys(c, v),
        SP_HASH_HAS => {
            let h = c.ary(v)[0]; let k = c.ary(v)[1];
            if !is_hash(h) { return Ok(FALSE); }
            // a #key? of its own (a Hash subclass from deconstruct_keys) is called, as CRuby's send
            let kq = intern(b"key?");
            if !c.me_ref(lookup_method(c, class_of(h), kq)).is_some_and(|m| m.owner.get() == vm().c_hash.get() && matches!(m.kind, MKind::Cfunc(..))) {
                return Ok(Value::bool(funcall(c, h, kq, &[k], std::ptr::null())?.truthy()));
            }
            Ok(Value::bool(hash_get_opt(c, h, k)?.is_some()))
        }
        SP_HASH_EXCEPT => special_hash_except(c, v),
        SP_EMPTY_P => Ok(Value::bool(is_hash(v) && c.hash(v).live == 0)),

        SP_FOR_UNPACK => {
            if is_array(v) && c.ary(v).len() == 1 { Ok(c.ary(v)[0]) } else { Ok(v) }
        }
        SP_FIND_ELEM => {
            let a = c.ary(v)[0]; let i = c.ary(v)[1].as_fix() as usize; let j = c.ary(v)[2].as_fix() as usize;
            Ok(c.ary(a).get(i + j).copied().unwrap_or(NIL))
        }
        SP_LEN => Ok(Value::fix(if is_array(v) { c.ary(v).len() as i64 } else { -1 })),
        SP_FIND_PRE => { let a = c.ary(v)[0]; let i = c.ary(v)[1].as_fix() as usize; Ok(c.ary_from_vec(c.ary(a)[..i].to_vec())) }
        SP_FIND_POST => {
            let a = c.ary(v)[0]; let i = c.ary(v)[1].as_fix() as usize; let k = c.ary(v)[2].as_fix() as usize;
            let s = (i + k).min(c.ary(a).len());
            Ok(c.ary_from_vec(c.ary(a)[s..].to_vec()))
        }
        _ => Ok(NIL),
    }
}

/// Call with literal keywords staged as values: an Iseq callee taking only required +
/// keyword params gets them directly in its slots; otherwise a keyword Hash is built.
pub fn srb_call_kw(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, k: usize, ci: CiRef, flags: u32, fp: Fp) -> RV {
    let nkw = ci.kw_names.len();
    let npos = k - nkw;
    let recv = base[0].get();
    let lit;
    let blk: *const Block = match ci.blk { Some(is) => { lit = make_block(c, is, fp); &lit } None => std::ptr::null() };
    let me = lookup_cc(c, cc, recv, mid, flags);
    // every keyword in declared order to a dense method: its kentry with the staged values as params
    if cc.fast_argc.get() != KW_DENSE | k as u32 && !me.is_null() { kw_dense_fill(cc, me, npos, &ci.kw_names, flags); }
    let r = if cc.fast_argc.get() == KW_DENSE | k as u32 {
        c.call_me = me; c.call_blk = blk;
        native_check(c)?;
        let r = run_body(c, cc.fast.get() as NodePtr, base);
        c.set_sp(base, 0);
        r
    } else if !me.is_null() && kw_direct_ok(me, npos, &ci.kw_names, flags) {
        let is = match unsafe { (*me).kind } { MKind::Iseq(is) => unsafe { &*is }, _ => unreachable!() };
        let r = invoke_iseq_kw(c, me, is, recv, base, npos, &ci.kw_names, blk);
        c.set_sp(base, 0);
        r
    } else {
        let h = c.hash_new_capa(nkw);
        base[1].set(h);
        for (j, &nm) in ci.kw_names.iter().enumerate() {
            let v = base[2 + npos + j].get();
            hash_set(c, base[1].get(), Value::sym(nm), v)?;
        }
        base[2 + npos].set(base[1].get()); c.set_sp(base, 3 + npos);
        // the literal block was made before the Hash and no frame shows it to the collector yet: its self / env /
        // class from the frame again
        if let Some(b) = c.block_ref(blk) {
            use crate::heap::MemberOps;
            let w = crate::heap::Wb::no_holder();   // wb-audit: `lit`, a Block on this function's stack
            b.self_.set_wb(w, fp[0].get()); b.env.set_wb(w, fp[1].get());
            b.defined_class.set_wb(w, c.frame().defined_class());
        }
        call_cached(c, cc, mid, base, npos as u32 + 1, blk, flags | CF_KW)
    };
    match r {
        Err(_) if ci.blk.is_some() && c.esc == EscKind::Break && c.esc_tag == unsafe { (*blk).tag } => { c.esc = EscKind::None; Ok(c.esc_val) }
        r => r,
    }
}

/// A keyword site whose compiled-in callee (entry hash h) was not hit: srb_call_kw, then spec_klass.
#[inline(never)]
pub fn srb_call_kw_spec(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, k: usize, ci: CiRef, flags: u32, fp: Fp, h: u64) -> RV {
    let r = srb_call_kw(c, cc, mid, base, k, ci, flags, fp);
    cc.spec_klass.set(if cc.fast_hash.get() == h && cc.fast_argc.get() == KW_DENSE | k as u32 { cc.klass.get() } else { 0 });
    r
}
