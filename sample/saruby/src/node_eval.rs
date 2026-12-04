// This file is auto-generated from node.def by astrustgen. Do not edit.
// saruby — node.def (ASTrust).  Bodies are Rust.
//
// Every dispatcher is   fn(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV
// fp is the current frame on the VM value stack, a slice of slots (src/stack.rs): fp[0] = self,
// fp[1] = env (heap Env for variables captured by blocks, or the outer env), then
// parameters and locals.  Calls stage [recv, -, args...] at sp (`stage`); the callee's
// frame starts there, so arguments land directly in the callee's parameter slots.
//
// Fast paths live here (they get inlined into specialized code); slow paths are
// out-of-line functions in rt.rs.

use crate::vm::*;
use crate::value::*;
use crate::object::*;
use crate::heap::{obj_flags, obj_klass};
use crate::rt::*;
use crate::opt::*;
use crate::inline_builtin::*;
use crate::inline_iter::*;
use crate::node::*;
use crate::compile::{IseqRef, CiRef, Str, LitCache, CallInfo};
use crate::symbol::s;

// ---- literals ---------------------------------------------------------------



// nil / true / false and every other literal held as one Value (koruby has only this node)



// a string literal without a frozen_string_literal comment: chilled (4.0)


// the receiver of "lit".freeze (um 0) / -"lit" (um 1): a fresh String once that method is redefined, as opt_str_freeze





// /#{x}/o: src is lazy, evaluated only the first time


// `2r` / `1.5r`: a fresh Rational per evaluation; never calls a redefined Kernel#Rational (as CRuby)

// `3i` / `1.5ri`: Complex(0, im) without calling a redefined Kernel#Complex

// END { }: the block becomes an at_exit proc the first time only; never calls a redefined at_exit


// items with kinds: 0 = element, 1 = *splat

// pairs: k0 v0 k1 v1 ...; kinds per pair: 0 = pair, 1 = **splat (single node)



// ---- variables ----------------------------------------------------------------





// slot (baked): 1 + the index the site's cache held, 0 none.  Baked code tests it against the cache,
// so which slot is known there; a stale one only sends the site out of line.  The slot is part of
// the SD's name (profile_node): a program with another ivar order gets its own SD.


// `@x += v` / `@x -= v` with a v that cannot change @x (compile.rs): one self / class / slot test for the
// read and the write, fixnums inline.













// ---- control flow -----------------------------------------------------------



// Only in code compiled for tracing (vm::TRACE_COMPILE): a statement's line (ev = EV_LINE) or a
// rescue clause (EV_RESCUE), reported when a hook has that event.

// The check point of a block body without a call site (compile.rs finish_iseq): a builtin iterator's step,
// CRuby's RUBY_VM_CHECK_INTS at the block's leave, here before the body.  Loops test in their own node.

// Only in code compiled while Coverage is set up: counts a line or a method call (counter `id`).


// `recv&.m`: cond is the receiver (stored to a hidden slot, which body reads); nil skips body



// [a, b, ...].max / .min of a literal built at run time: CRuby's opt_newarray_send (each element
// receives <=> against the best so far, and no Array#max frame)













// begin/rescue: clauses are node_resbody, which answer UNDEF when they do not match

// matches: list of class expressions (empty = StandardError); splats flagged in kinds


// case/when: one `when` clause's test against the subject in a hidden local

// `when LIT` for one immediate literal (Integer / Symbol / nil / true / false)


// ---- calls ----------------------------------------------------------------------



// f(args..., k: v, ...) with literal symbol keywords: values staged after the positionals

// general call: splats, keywords, block-pass (described by ci)

// recv.send(:m, args...) (or __send__) from compile.rs: `call` is recv.m(args...) allowing private methods, `general`
// the call of send itself; recv and the arguments are evaluated before (CRuby's order), so both read them







// ---- specialized operators (fixnum / float fast paths) ---------------------------------

// ty (baked): 1 + what the site's operands were besides fixnums (TyFb, recorded by the interpreter), 0 in the
// interpreter.  Baked code keeps the Float paths inline only where Floats were seen; the rest is srb_arith_out.




// Float ** Float with a non-negative base (a negative one may give a Complex)













// An Array indexed by an Integer in range is inline (fast_ary_*: the class and the redefinition in one
// compare).  A Hash stays inline in the interpreter and at baked sites that saw one (TF_HASH).


// ---- definitions -------------------------------------------------------------------

// Entry of a required-params-only method: frame setup with its sizes baked in.  me / block come in ca:
// from a call that compiled the entry in, or from c.call_* (CallArgs).  flags: ME_* (vm.rs), decided by the compiler.

// Entry of a block with only required params run as a plain block (run_block_fast; a `->` lambda: call_proc_kw): frame setup with
// its sizes baked in.  The Block comes in ca.blk (CallArgs), the arguments are at fp[2..], sp is at the base.









// ---- multiple assignment -------------------------------------------------------------------

// rhs → Array stored in tmp slot; targets read it through node_masgn_elem

// kind: 0 = element idx (from front), 1 = splat [idx, len - post), 2 + k = post element idx after k front ones


// the value of a method-body-level `__method__`, etc. are cfuncs; this node evaluates an
// arbitrary closure-free runtime helper by id (rarely used constructs)

#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_internal(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {
    Ok(c.vm().m_internal.get())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_self(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {
    Ok(fp[0].get())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_lit(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value) -> RV {
    Ok(v)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_float(c: &mut Ctx, n: NodePtr, fp: Fp, v: f64) -> RV {
    Ok(c.float_new(v))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_str(c: &mut Ctx, n: NodePtr, fp: Fp, s: Str, enc: u32) -> RV {
    Ok(c.str_new_enc(s, enc as u8))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_str_chilled(c: &mut Ctx, n: NodePtr, fp: Fp, s: Str, enc: u32) -> RV {
    Ok(c.str_new_chilled(s, enc as u8, FL_CHILLED))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_str_frozen(c: &mut Ctx, n: NodePtr, fp: Fp, s: Str, enc: u32, lc: &LitCache) -> RV {
    if let Some(v) = lc.v.get() { return Ok(v); }
    Ok(srb_fstr(c, s, enc, lc))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_str_freeze_lit(c: &mut Ctx, n: NodePtr, fp: Fp, s: Str, enc: u32, um: u32, lc: &LitCache) -> RV {
    if let Some(v) = lc.v.get() { if !c.redef_any(R_STR_FREEZE | R_STR_UMINUS) { return Ok(v); } }
    Ok(srb_fstr_recv(c, s, enc, um, lc))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_dstr<D_parts: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, parts: NodeList, enc: u32, cap: u32) -> RV {
    let acc = c.str_with_capa(cap as usize, enc as u8);
    // held while the parts run (a slot under feature `precise`, docs/gc_moving.md 12.7)
    let hd = crate::gc::Held::new(c, acc)?;
    let mut i = 0;
    if enc & 0x100 != 0 {
        let v = <D_parts as DispList>::nth(c, parts, 0, fp)?;
        srb_dstr_lead(c, &hd, hd.get(acc), v)?;
        i = 1;
    }
    while i < <D_parts as DispList>::len(parts) {
        let v = <D_parts as DispList>::nth(c, parts, i, fp)?;
        srb_dstr_append(c, &hd, hd.get(acc), v)?;
        i += 1;
    }
    let acc = hd.get(acc);
    hd.release(c);
    Ok(acc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_dsym(c: &mut Ctx, n: NodePtr, fp: Fp, s: Value) -> RV {
    srb_dsym(c, s)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_regexp(c: &mut Ctx, n: NodePtr, fp: Fp, src: Str, opts: u32, lc: &LitCache) -> RV {
    if let Some(v) = lc.v.get() { return Ok(v); }
    srb_regex_lit(c, src, opts, lc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_regexp_dyn(c: &mut Ctx, n: NodePtr, fp: Fp, src: Value, opts: u32) -> RV {
    crate::regexp::regexp_new_dyn(c, src, opts)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_regexp_once<D_src: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, src: NodePtr, opts: u32, lc: &LitCache) -> RV {
    if let Some(v) = lc.v.get() { return Ok(v); }
    let s = <D_src as Disp>::call(c, src, fp)?;
    srb_dregex_once(c, s, opts, lc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_bignum(c: &mut Ctx, n: NodePtr, fp: Fp, digits: Str, lc: &LitCache) -> RV {
    if let Some(v) = lc.v.get() { return Ok(v); }
    Ok(srb_biglit(c, digits, lc))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_rational(c: &mut Ctx, n: NodePtr, fp: Fp, num: Value, den: Value) -> RV {
    Ok(crate::builtins::rational::rat_new(c, num, den))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_imaginary(c: &mut Ctx, n: NodePtr, fp: Fp, im: Value) -> RV {
    Ok(crate::builtins::complex::cpx_raw(c, Value::fix(0), im))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_end_block(c: &mut Ctx, n: NodePtr, fp: Fp, blk: IseqRef) -> RV {
    if blk.end_once.get() == 2 { return Ok(NIL); }
    blk.end_once.set(2);
    let b = make_block(c, blk, fp);
    let p = block_to_proc(c, &b)?;
    c.ary_push(c.vm().at_exit.get(), p);
    Ok(p)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_ary_lit<D_elems: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, elems: NodeList) -> RV {
    let k = <D_elems as DispList>::len(elems);
    // in locals, stored from registers: staged slots are read back with a wide load that stalls on their stores.
    // Feature `precise`: staged (a later element may collect)
    if k <= crate::avec::INLINE && !crate::gc::PRECISE {
        let mut x = [NIL; crate::avec::INLINE];
        <D_elems as DispList>::each(c, elems, fp,  |c, i, v| { x[i] = v; Ok(()) })?;
        return Ok(c.ary_new_small(k, x));
    }
    let base = stage(c, k)?;
    <D_elems as DispList>::each(c, elems, fp,  |c, i, v| { base[i].set(v); Ok(()) })?;
    let a = c.ary_from_slots(&base[0..k]);
    c.set_sp(base, 0);
    Ok(a)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_ary_build<D_elems: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, elems: NodeList, kinds: Str) -> RV {
    let a = c.ary_new();
    let base = stage(c, 1)?;
    base[0].set(a);
    for i in 0..<D_elems as DispList>::len(elems) {
        let v = <D_elems as DispList>::nth(c, elems, i, fp)?;
        // the Array from its slot: the element's evaluation may have moved it
        if kinds[i] == 1 { srb_splat_into(c, &base[0], v)?; } else { c.ary_push(base[0].get(), v); }
    }
    let a = base[0].get();
    c.set_sp(base, 0);
    Ok(a)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_hash<D_items: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, items: NodeList, kinds: Str) -> RV {
    let h = c.hash_new_capa(kinds.len());
    // the Hash and a key staged; under feature `precise` also the value, and h / key read back (hash_aset may
    // dup the key, and a key's #hash runs code)
    let base = stage(c, 2 + crate::gc::PRECISE as usize)?;
    base[0].set(h);
    let mut i = 0;
    let mut k = 0;
    while i < <D_items as DispList>::len(items) {
        if kinds[k] == 1 {
            let v = <D_items as DispList>::nth(c, items, i, fp)?;
            srb_hash_merge_kw(c, crate::gc::kept(&base[0], h), v)?;
            i += 1;
        } else {
            let key = <D_items as DispList>::nth(c, items, i, fp)?;
            base[1].set(key);
            let val = <D_items as DispList>::nth(c, items, i + 1, fp)?;
            if crate::gc::PRECISE { base[2].set(val); }
            crate::hash::hash_aset(c, crate::gc::kept(&base[0], h), crate::gc::kept(&base[1], key), val)?;
            i += 2;
        }
        k += 1;
    }
    let h = crate::gc::kept(&base[0], h);
    c.set_sp(base, 0);
    Ok(h)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_range_new(c: &mut Ctx, n: NodePtr, fp: Fp, rbegin: Value, rend: Value, exclude_end: bool) -> RV {
    srb_range_new(c, rbegin, rend, exclude_end)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_range_lit(c: &mut Ctx, n: NodePtr, fp: Fp, rbegin: Value, rend: Value, exclude_end: bool, lc: &LitCache) -> RV {
    if let Some(v) = lc.v.get() { return Ok(v); }
    Ok(srb_range_lit(c, rbegin, rend, exclude_end, lc))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_lvar_get(c: &mut Ctx, n: NodePtr, fp: Fp, idx: u32) -> RV {
    Ok(slot(fp, idx).get())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_lvar_set(c: &mut Ctx, n: NodePtr, fp: Fp, idx: u32, val: Value) -> RV {
    slot(fp, idx).set(val);
    Ok(val)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_dvar_get(c: &mut Ctx, n: NodePtr, fp: Fp, hops: u32, idx: u32) -> RV {
    // SAFETY: H6 (heap.rs)
    let env = unsafe { c.env_up_unchecked(fp[1].get(), hops) };
    Ok(unsafe { c.env_get_unchecked(env, idx) })
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_dvar_set(c: &mut Ctx, n: NodePtr, fp: Fp, hops: u32, idx: u32, val: Value) -> RV {
    // SAFETY: H6 (heap.rs)
    let env = unsafe { c.env_up_unchecked(fp[1].get(), hops) };
    unsafe { c.env_set_unchecked(env, idx, val) };
    Ok(val)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_ivar_get(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, ic: &IvarCache, slot: u32) -> RV {
    let slf = fp[0].get();
    if slf.is_heap() && obj_klass(slf).raw() == ic.klass.get() {
        if let Some(ivs) = c.obj_ivars(slf) {
            if slot == 0 {
                if let Some(v) = ivs.get(ic.idx.get() as usize) { return Ok(if v == UNDEF { NIL } else { v }); }
                return Ok(NIL);
            } else if ic.idx.get() == slot - 1 {
                // an unset slot leaves through the miss path (a branch to code the site already has, not a select)
                if let Some(v) = ivs.get((slot - 1) as usize) { if v != UNDEF { return Ok(v); } }
            }
        }
    }
    Ok(srb_ivar_get_out(slf, name, ic, c))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_ivar_set(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, val: Value, ic: &IvarCache, slot: u32) -> RV {
    let slf = fp[0].get();
    if slf.is_heap() && obj_klass(slf).raw() == ic.klass.get() && obj_flags(slf) & FL_FROZEN == 0 {
        if let Some(ivs) = c.obj_ivars_mut(slf) {
            if slot == 0 { if ivs.set(ic.idx.get() as usize, val) { return Ok(val); } }
            else if ic.idx.get() == slot - 1 && ivs.set((slot - 1) as usize, val) { return Ok(val); }
        }
    }
    srb_ivar_set_out(c, slf, name, val, ic)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_ivar_arith<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, sub: bool, rhs: Value, line: H_line, ic: &IvarCache, cc: &OpCc, slot: u32) -> RV {
    let slf = fp[0].get();
    if slf.is_heap() && rhs.is_fixnum() && !c.int_redef() {
        if obj_klass(slf).raw() == ic.klass.get() && obj_flags(slf) & FL_FROZEN == 0 && (slot == 0 || ic.idx.get() == slot - 1) {
            if let Some(ivs) = c.obj_ivars_mut(slf) {

                let i = (if slot == 0 { ic.idx.get() } else { slot - 1 }) as usize;
                if let Some(cur) = ivs.get(i) {
                    if cur.is_fixnum() {
                        if let Some(r) = if sub { cur.fix_sub(rhs) } else { cur.fix_add(rhs) } { ivs.set(i, r); return Ok(r); }
                    }
                }
            }
        }
    }
    srb_ivar_arith_out(c, slf, name, sub, rhs, line.pos(), ic, cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_gvar_get(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym) -> RV {
    srb_gvar_get(c, name)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_gvar_set(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, val: Value) -> RV {
    srb_gvar_set(c, name, val)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_cvar_get(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym) -> RV {
    srb_cvar_get(c, name)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_cvar_set(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, val: Value) -> RV {
    srb_cvar_set(c, name, val)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_const<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, line: H_line, cc: &ConstCache) -> RV {
    let cref = unsafe { (*c.frame).cref() };
    if cc.serial.get() == vm().const_serial.get() && cc.cref.get() == cref as usize { return Ok(unsafe { Value::from_raw(cc.val.get()) }); }
    line.store(c.frame_mut());
    srb_const_get(c, cref, name, cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_const_path<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, parent: Value, name: Sym, line: H_line) -> RV {
    line.store(c.frame_mut());
    srb_const_path(c, parent, name)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_top_const<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, line: H_line) -> RV {
    line.store(c.frame_mut());
    srb_const_path(c, vm().c_object.get(), name)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_const_set<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, name: Sym, val: Value, line: H_line) -> RV {
    line.store(c.frame_mut());
    srb_cdecl(c, NIL, name, val)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_const_set_on<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, parent: Value, name: Sym, val: Value, line: H_line) -> RV {
    line.store(c.frame_mut());
    srb_cdecl_path(c, parent, name, val)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_errinfo(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {
    Ok(c.errinfo)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_nth_ref(c: &mut Ctx, n: NodePtr, fp: Fp, nth: u32) -> RV {
    Ok(crate::regexp::nth_match(c, crate::builtins::svar::last_match(c), nth as i64))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_backref(c: &mut Ctx, n: NodePtr, fp: Fp, kind: u32) -> RV {
    srb_back_ref(c, kind)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_block<D_stmts: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, stmts: NodeList) -> RV {
    let mut last = NIL;
    <D_stmts as DispList>::each(c, stmts, fp,  |c, i, v| { last = v; Ok(()) })?;
    Ok(last)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_line<H_line: crate::vm::LineHole, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, line: H_line, body: NodePtr) -> RV {
    line.store(c.frame_mut());
    <D_body as Disp>::call(c, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_trace<H_line: crate::vm::LineHole, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, ev: u32, line: H_line, body: NodePtr) -> RV {
    line.store(c.frame_mut());
    if trace_mask() & ev != 0 { crate::builtins::tracepoint::trace_point(c, ev)?; }
    <D_body as Disp>::call(c, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_poll<H_line: crate::vm::LineHole, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, line: H_line, body: NodePtr) -> RV {
    // an interrupt raised here is at the loop's line, as at CRuby's backward jump
    if ints_pending() { line.store(c.frame_mut()); srb_poll(c)?; }
    <D_body as Disp>::call(c, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_cov<D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, id: u32, body: NodePtr) -> RV {
    crate::builtins::coverage::hit(c, id);
    <D_body as Disp>::call(c, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_if<D_cond: Disp, D_then_b: Disp, D_else_b: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, cond: NodePtr, then_b: NodePtr, else_b: NodePtr) -> RV {
    if <D_cond as Disp>::test(c, cond, fp)? { <D_then_b as Disp>::call(c, then_b, fp) } else { <D_else_b as Disp>::call(c, else_b, fp) }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_nil_guard<D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, cond: Value, body: NodePtr) -> RV {
    if cond == NIL { return Ok(NIL); }
    <D_body as Disp>::call(c, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_and<D_lhs: Disp, D_rhs: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: NodePtr, rhs: NodePtr) -> RV {
    let v = <D_lhs as Disp>::call(c, lhs, fp)?;
    if v.falsy() { Ok(v) } else { <D_rhs as Disp>::call(c, rhs, fp) }
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_and<D_lhs: Disp, D_rhs: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: NodePtr, rhs: NodePtr) -> Result<bool, Esc> {
    if <D_lhs as Disp>::test(c, lhs, fp)? { <D_rhs as Disp>::test(c, rhs, fp) } else { Ok(false) }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_or<D_lhs: Disp, D_rhs: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: NodePtr, rhs: NodePtr) -> RV {
    let v = <D_lhs as Disp>::call(c, lhs, fp)?;
    if v.truthy() { Ok(v) } else { <D_rhs as Disp>::call(c, rhs, fp) }
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_or<D_lhs: Disp, D_rhs: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: NodePtr, rhs: NodePtr) -> Result<bool, Esc> {
    if <D_lhs as Disp>::test(c, lhs, fp)? { Ok(true) } else { <D_rhs as Disp>::test(c, rhs, fp) }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_newarray_minmax<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, a: Value, mx: u32, line: H_line, cc: &OpCc) -> RV {
    line.store(c.frame_mut());
    srb_newarray_minmax(c, a, mx != 0, cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_not(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value, cc: &OpCc) -> RV {
    if (v.is_heap() || c.redef_any(R_IMM_NOT)) && srb_has_custom_not(c, v) { return srb_call0(c, v, s::not, cc); }
    Ok(Value::bool(v.falsy()))
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_not(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value, cc: &OpCc) -> Result<bool, Esc> {
    if (v.is_heap() || c.redef_any(R_IMM_NOT)) && srb_has_custom_not(c, v) { return Ok(srb_call0(c, v, s::not, cc)?.truthy()); }
    Ok(v.falsy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_while<D_cond: Disp, D_body: Disp, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: H_line) -> RV {
    loop {
        let t = <D_cond as Disp>::test(c, cond, fp)?;
        if t == negate { break; }
        loop {
            // the check point (compile.rs loop_needs_no_poll): CRuby's RUBY_VM_CHECK_INTS at the back edge, at the loop's line
            if poll && ints_pending() { line.store(c.frame_mut()); srb_poll(c)?; }
            match <D_body as Disp>::call(c, body, fp) {
                Ok(_) => break,
                Err(e) => match c.esc {
                    EscKind::LoopNext => { c.esc = EscKind::None; break; }
                    EscKind::LoopBreak => { c.esc = EscKind::None; return Ok(c.esc_val); }
                    EscKind::Redo => { c.esc = EscKind::None; }
                    _ => return Err(e),
                }
            }
        }
    }
    Ok(NIL)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_post_while<D_cond: Disp, D_body: Disp, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: H_line) -> RV {
    loop {
        if poll && ints_pending() { line.store(c.frame_mut()); srb_poll(c)?; }
        match <D_body as Disp>::call(c, body, fp) {
            Ok(_) => {}
            Err(e) => match c.esc {
                EscKind::LoopNext => { c.esc = EscKind::None; }
                EscKind::LoopBreak => { c.esc = EscKind::None; return Ok(c.esc_val); }
                // redo re-runs the body without testing the condition
                EscKind::Redo => { c.esc = EscKind::None; continue; }
                _ => return Err(e),
            }
        }
        let t = <D_cond as Disp>::test(c, cond, fp)?;
        if t == negate { break; }
    }
    Ok(NIL)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_while_sp<D_cond: Disp, D_body: Disp, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: H_line) -> RV {
    // node_while for a body with next / break / redo of this loop (compile.rs): they leave the slots the body had
    // staged (a call's arguments, a Hash literal's items).  Its own node: the mark cost other loops' baked code
    let m = c.sp_mark();
    loop {
        let t = <D_cond as Disp>::test(c, cond, fp)?;
        if t == negate { break; }
        loop {
            if poll && ints_pending() { line.store(c.frame_mut()); srb_poll(c)?; }
            match <D_body as Disp>::call(c, body, fp) {
                Ok(_) => break,
                Err(e) => match c.esc {
                    EscKind::LoopNext => { c.esc = EscKind::None; c.sp_reset(m); break; }
                    EscKind::LoopBreak => { c.esc = EscKind::None; c.sp_reset(m); return Ok(c.esc_val); }
                    EscKind::Redo => { c.esc = EscKind::None; c.sp_reset(m); }
                    _ => return Err(e),
                }
            }
        }
    }
    Ok(NIL)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_post_while_sp<D_cond: Disp, D_body: Disp, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: H_line) -> RV {
    let m = c.sp_mark();
    loop {
        if poll && ints_pending() { line.store(c.frame_mut()); srb_poll(c)?; }
        match <D_body as Disp>::call(c, body, fp) {
            Ok(_) => {}
            Err(e) => match c.esc {
                EscKind::LoopNext => { c.esc = EscKind::None; c.sp_reset(m); }
                EscKind::LoopBreak => { c.esc = EscKind::None; c.sp_reset(m); return Ok(c.esc_val); }
                // redo re-runs the body without testing the condition
                EscKind::Redo => { c.esc = EscKind::None; c.sp_reset(m); continue; }
                _ => return Err(e),
            }
        }
        let t = <D_cond as Disp>::test(c, cond, fp)?;
        if t == negate { break; }
    }
    Ok(NIL)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_loop_break(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value) -> RV {
    c.esc = EscKind::LoopBreak;
    c.esc_val = v;
    Err(Esc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_loop_next(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value) -> RV {
    c.esc = EscKind::LoopNext;
    c.esc_val = v;
    Err(Esc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_block_break(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value) -> RV {
    srb_break(c, v)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_next(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value) -> RV {
    c.esc = EscKind::Next;
    c.esc_val = v;
    Err(Esc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_return(c: &mut Ctx, n: NodePtr, fp: Fp, v: Value) -> RV {
    if unsafe { (*c.frame).kind } == FK_BLOCK { return srb_block_return(c, v); }
    c.esc = EscKind::Return;
    c.esc_val = v;
    c.esc_tag = unsafe { (*c.frame).id };
    Err(Esc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_retry(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {
    c.esc = EscKind::Retry;
    c.esc_val = NIL;
    Err(Esc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_redo(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {
    c.esc = EscKind::Redo;
    c.esc_val = NIL;
    Err(Esc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_rescue<D_body: Disp, D_clauses: DispList, D_else_b: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, body: NodePtr, clauses: NodeList, else_b: NodePtr, has_else: bool) -> RV {
    // the enclosing $! parked while the body and the clauses run (both may collect); the caught exception is $!
    c.park(1, |c, p| {
    p.set(0, c.errinfo);
    let saved_sp = c.sp_mark();
    loop {
        match <D_body as Disp>::call(c, body, fp) {
            Ok(v) => { return if has_else { <D_else_b as Disp>::call(c, else_b, fp) } else { Ok(v) }; }
            Err(e) => {
                if c.esc != EscKind::Raise { return Err(e); }
                c.sp_reset(saved_sp);
                let exc = c.esc_val;
                if !srb_rescuable(c, exc) { return Err(e); }
                c.esc = EscKind::None;
                c.errinfo = exc;
                let mut matched = false;
                let mut result = Ok(NIL);
                for i in 0..<D_clauses as DispList>::len(clauses) {
                    let r = <D_clauses as DispList>::nth(c, clauses, i, fp);
                    match r {
                        Ok(v) if v == UNDEF => continue,
                        other => { matched = true; result = other; break; }
                    }
                }
                if !matched {
                    // exc, re-read: still $! (a clause that ran code restored it)
                    c.esc_val = c.errinfo;
                    c.errinfo = p.get(0);
                    c.esc = EscKind::Raise;
                    return Err(e);
                }
                if result.is_err() && c.esc == EscKind::Retry { c.esc = EscKind::None; c.errinfo = p.get(0); continue; }
                if result.is_ok() || c.esc != EscKind::Raise { c.errinfo = p.get(0); }
                return result;
            }
        }
    }
    })
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_resbody<D_classes: DispList, D_assign: Disp, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, classes: NodeList, kinds: Str, assign: NodePtr, body: NodePtr) -> RV {
    let exc = c.errinfo;
    let mut ok = <D_classes as DispList>::len(classes) == 0 && srb_is_standard_error(c, exc);
    let mut i = 0;
    while !ok && i < <D_classes as DispList>::len(classes) {
        let k = <D_classes as DispList>::nth(c, classes, i, fp)?;
        // exc is $! (restored by any clause that ran code): read again, a class expression may collect
        ok = srb_rescue_match(c, k, if crate::gc::PRECISE { c.errinfo } else { exc }, kinds[i] == 1)?;
        i += 1;
    }
    if !ok { return Ok(UNDEF); }
    <D_assign as Disp>::call(c, assign, fp)?;
    <D_body as Disp>::call(c, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_ensure<D_body: Disp, D_ens: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, body: NodePtr, ens: NodePtr) -> RV {
    let r = <D_body as Disp>::call(c, body, fp);
    // the body's value, the escape's values and $! parked while the ensure clause runs
    c.park(4, |c, p| {
        let (k, t) = (c.esc, c.esc_tag);
        p.set(0, match r { Ok(x) => x, Err(_) => NIL });
        p.set(1, c.esc_val); p.set(2, c.esc_tag_v); p.set(3, c.errinfo);
        // Thread#kill unwinds without setting $!
        if r.is_err() && k == EscKind::Raise && !srb_is_kill(c, p.get(1)) { c.errinfo = p.get(1); }
        c.esc = EscKind::None;
        <D_ens as Disp>::call(c, ens, fp)?;
        c.errinfo = p.get(3);
        c.esc = k; c.esc_val = p.get(1); c.esc_tag = t; c.esc_tag_v = p.get(2);
        match r { Ok(_) => Ok(p.get(0)), Err(e) => Err(e) }
    })
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_when<D_pats: DispList, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, subj_slot: u32, pats: NodeList, kinds: Str, line: H_line, cc: &CallCache, km: &KindMemo) -> RV {
    for i in 0..<D_pats as DispList>::len(pats) {
        let p = <D_pats as DispList>::nth(c, pats, i, fp)?;
        // the subject from its slot after the pattern ran
        let subj = slot(fp, subj_slot).get();
        if kinds[i] == 1 {
            line.store(c.frame_mut());
            if srb_when_splat(c, p, subj)? { return Ok(TRUE); }
        } else {
            let hit = match if c.redef_any(R_EQQ_IMM) { None } else { eqq_imm(p, subj) } {
                Some(b) => b,
                None => {
                    // Module#=== asked of the same subject class again: d is 0 (no) or 1 (yes)
                    let k = class_of(subj).raw();
                    let d = km.memo[kind_way(k)].get() ^ k;
                    // is_class: the slot of a dead pattern class may be another object by now (a new class would move the serial)
                    if p.raw() == km.pat.get() && d <= 1 && km.ser.get() == kind_serial() && is_class_or_module(p) { d == 1 } else {
                        // === raises from the pattern's line
                        line.store(c.frame_mut());
                        srb_eqq_class(c, p, subj, cc, km)?
                    }
                }
            };
            if hit { return Ok(TRUE); }
        }
    }
    Ok(FALSE)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_when_lit<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, subj_slot: u32, v: Value, line: H_line, cc: &CallCache) -> RV {
    let subj = slot(fp, subj_slot).get();
    if !c.redef_any(R_EQQ_IMM) {
        if subj == v { return Ok(TRUE); }
        if !v.is_fixnum() || subj.is_fixnum() { return Ok(FALSE); }
    }
    line.store(c.frame_mut());
    Ok(Value::bool(srb_eqq(c, v, subj, cc)?))
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_when_lit<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, subj_slot: u32, v: Value, line: H_line, cc: &CallCache) -> Result<bool, Esc> {
    let subj = slot(fp, subj_slot).get();
    if !c.redef_any(R_EQQ_IMM) {
        if subj == v { return Ok(true); }
        if !v.is_fixnum() || subj.is_fixnum() { return Ok(false); }
    }
    line.store(c.frame_mut());
    srb_eqq(c, v, subj, cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_defined<D_recv: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, kind: u32, name: Sym, recv: NodePtr) -> RV {
    srb_defined::<D_recv>(c, n, fp, kind, name, recv)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_call<D_recv: Disp, D_args: DispList, H_line: crate::vm::LineHole, D_callee: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: H_line, cc: &CallCache, callee_hash: u64, kind: u32, shared: u32, bi: u32) -> RV {
    // baked self call of a callee without parameters, locals, env or block literal: it runs in this frame
    if shared != 0 && callee_hash != 0 {
        let r0 = fp[0].get();
        if spec_hit(cc, r0, kind) {
            if shared == 1 { line.store(c.frame_mut()); }
            return <D_callee as Disp>::spec(c, cc.fast.get() as NodePtr, fp, CallArgs { me: cc.me.get() as *const MethodEntry, blk: std::ptr::null(), shared: true, inl: true });
        }
    }
    let k = <D_args as DispList>::len(args);
    let (base, r0) = if bi != 0 {
        // baked C-method site named as builtins of inline_builtin.rs (bi: their bodies): the one the cache
        // holds, staging only for the call
        let mut r0 = <D_recv as Disp>::call(c, recv, fp)?;
        // the receiver held while the argument runs (a slot under feature `precise`; nothing in the default build)
        let a0 = if k == 1 { let hd = crate::gc::Held::new(c, r0)?; let a = <D_args as DispList>::nth(c, args, 0, fp); let r = hd.get(r0); hd.release(c); r0 = r; a? } else { NIL };
        if bi.is_power_of_two() {
            let b = bi.trailing_zeros();
            if bi_hit(cc, r0, b) { if let Some(v) = bi_body(c, b, r0, a0) { return Ok(v); } }
        } else if let Some(v) = bi_run(c, cc, bi, r0, a0) { return Ok(v); }
        std::hint::cold_path();
        let base = stage(c, 2 + k)?;
        base[0].set(r0);
        if k == 1 { base[2].set(a0); }
        (base, r0)
    } else {
        let base = stage(c, 2 + k)?;
        let r0 = <D_recv as Disp>::call(c, recv, fp)?;
        base[0].set(r0);
        <D_args as DispList>::each(c, args, fp,  |c, i, v| { base[2 + i].set(v); Ok(()) })?;
        (base, r0)
    };
    line.store(c.frame_mut());
    if bi != 0 { return call_cached_out(c, cc, mid, base, k as u32, std::ptr::null(), flags); }
    // with arguments in between, reading the slot back is cheaper than keeping the receiver live
    let r0 = if k == 0 { r0 } else { base[0].get() };
    if kind == SITE_INTERP { return call_cached(c, cc, mid, base, k as u32, std::ptr::null(), flags); }
    // baked code: one cache test, then the callee compiled into this site or the site's one fast path
    if callee_hash != 0 {
        // spec_klass is set only while the cache holds the compiled-in callee (a shared site tested it above)
        if shared == 0 && spec_hit(cc, r0, kind) {
            // sp is where stage() left it: what the entry expects
            let callee_fp = frame(c, base)?;
            let r = <D_callee as Disp>::spec(c, cc.fast.get() as NodePtr, callee_fp, CallArgs::inline(cc.me.get() as *const MethodEntry, std::ptr::null()));
            c.set_sp(base, 0);
            return r;
        }
        std::hint::cold_path();
        return call_spec_out(c, cc, mid, base, k as u32, std::ptr::null(), flags, callee_hash);
    }
    if site_hit(cc, r0, kind) {
        if let Some(r) = site_fast(c, cc, r0, base, k as u32, std::ptr::null(), kind) { return r; }
    }
    call_cached_out(c, cc, mid, base, k as u32, std::ptr::null(), flags)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_call_blk<D_recv: Disp, D_args: DispList, H_line: crate::vm::LineHole, D_callee: Disp, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: H_line, blk: IseqRef, cc: &CallCache, callee_hash: u64, kind: u32, body_hash: u64, it: u32) -> RV {
    let k = <D_args as DispList>::len(args);
    let base = stage(c, 2 + k)?;
    let r0 = <D_recv as Disp>::call(c, recv, fp)?;
    base[0].set(r0);
    <D_args as DispList>::each(c, args, fp,  |c, i, v| { base[2 + i].set(v); Ok(()) })?;
    line.store(c.frame_mut());
    // with arguments in between, reading the slot back is cheaper than keeping the receiver live
    let r0 = if k == 0 { r0 } else { base[0].get() };
    let b = make_block(c, blk, fp);
    let r = if it != 0 && body_hash != 0 {
        // baked builtin iterator (inline_iter.rs): the builtin's own loop under its cfunc frame, the block's entry compiled in
        let bp: *const Block = &b;
        // fast_hash: iter_refill checked this entry; the tree hash implies it now (iseq_hash), kept as one cheap compare
        let hit = (bi_hit(cc, r0, it & 0xff) && cc.fast_hash.get() == body_hash) || iter_refill(c, cc, r0, mid, flags, it, blk, body_hash);
        let bb = c.top();
        match if hit { frame(c, bb).ok() } else { None } {
            Some(bfp) => {
                let pf = c.frame;
                let mut fr = Frame::cfunc(pf, cc.me.get() as *const MethodEntry, bp);
                let frp: *mut Frame = &mut fr;
                // IT_SHARE: the block's frame made once, every step runs in it (the loops of iter_loop
                // neither raise nor stage between steps, so they may run in that frame too)
                let share = it & IT_SHARE != 0;
                let np = (it >> 8 & 0xff) as usize;
                let mut bfr = block_frame(&b, bfp, frp, blk);
                // self / env live below sp: a collection clears above it, and the loop allocates before its first step
                c.set_sp(bb, 2);
                c.frame = if share { &mut bfr.h } else { frp };
                let a = [if k > 0 { base[2].get() } else { NIL }, if k > 1 { base[3].get() } else { NIL }];
                let r = iter_loop(c, it, &base[0], &a[..k.min(2)], &base[1], &mut |c: &mut Ctx, v: &[Value]| {
                    put_args(c, bb, bfp, np, v);
                    // a step starts at the block's line
                    if share { c.frame_mut().pos = Pos::info(&blk.info.line); }
                    <D_body as Disp>::spec(c, blk.bentry, bfp, CallArgs { me: std::ptr::null(), blk: bp, shared: share, inl: true })
                });
                c.frame = pf;
                match r {
                    Some(r) => { c.set_sp(base, 0); r }
                    None => { std::hint::cold_path(); c.set_sp(base, 2 + k); call_cached_out(c, cc, mid, base, k as u32, &b, flags) }
                }
            }
            None => { std::hint::cold_path(); call_cached_out(c, cc, mid, base, k as u32, &b, flags) }
        }
    }
    else if kind == SITE_INTERP { call_cached(c, cc, mid, base, k as u32, &b, flags) }
    else if callee_hash != 0 {
        if spec_hit(cc, r0, kind) {
            let callee_fp = frame(c, base)?;
            let r = <D_callee as Disp>::spec(c, cc.fast.get() as NodePtr, callee_fp, CallArgs::new(cc.me.get() as *const MethodEntry, &b));
            c.set_sp(base, 0);
            r
        } else { call_spec_out(c, cc, mid, base, k as u32, &b, flags, callee_hash) }
    } else if site_hit(cc, r0, kind) && callee_hash == 0 {
        match site_fast(c, cc, r0, base, k as u32, &b, kind) { Some(r) => r, None => call_cached_out(c, cc, mid, base, k as u32, &b, flags) }
    } else { call_cached_out(c, cc, mid, base, k as u32, &b, flags) };
    match r {
        Err(e) if c.esc == EscKind::Break && c.esc_tag == b.tag => { c.esc = EscKind::None; Ok(c.esc_val) }
        r => r,
    }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_call_kw<D_recv: Disp, D_args: DispList, H_line: crate::vm::LineHole, D_callee: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: H_line, ci: CiRef, cc: &CallCache, callee_hash: u64, kind: u32) -> RV {
    let k = <D_args as DispList>::len(args);
    let base = stage(c, 2 + k)?;
    base[0].set(<D_recv as Disp>::call(c, recv, fp)?);
    <D_args as DispList>::each(c, args, fp,  |c, i, v| { base[2 + i].set(v); Ok(()) })?;
    line.store(c.frame_mut());
    // baked: the callee's kentry compiled in (every keyword passed in declared order, no block literal)
    if callee_hash != 0 {
        let r0 = base[0].get();
        if spec_hit(cc, r0, kind) {
            let callee_fp = frame(c, base)?;
            let r = <D_callee as Disp>::spec(c, cc.fast.get() as NodePtr, callee_fp, CallArgs::inline(cc.me.get() as *const MethodEntry, std::ptr::null()));
            c.set_sp(base, 0);
            return r;
        }
        return srb_call_kw_spec(c, cc, mid, base, k, ci, flags, fp, callee_hash);
    }
    srb_call_kw(c, cc, mid, base, k, ci, flags, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_call_x<D_recv: Disp, D_args: DispList, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: H_line, ci: CiRef, cc: &CallCache) -> RV {
    // base[2]: the keywords Hash while the arguments run (srb_callx_arg); the arguments' slots later
    // an attribute assignment keeps its value in the slot under base (srb_call_x)
    let (b0, base) = if flags & crate::compile::CF_ATTR != 0 { let b0 = stage(c, 4)?; (b0, skip(b0, 1)) } else { let b = stage(c, 3)?; (b, b) };
    base[2].set(NIL);
    let r0 = <D_recv as Disp>::call(c, recv, fp)?;
    base[0].set(r0);
    // f(*a) alone: a's elements are staged as the arguments, no argument Array (tmp is a itself)
    let splat1 = srb_splat1(ci, flags);
    let mut blkv = NIL;
    let tmp = if splat1 { <D_args as DispList>::nth(c, args, 0, fp)? } else {
        let tmp = c.ary_new();
        base[1].set(tmp);
        for i in 0..<D_args as DispList>::len(args) {
            let v = <D_args as DispList>::nth(c, args, i, fp)?;
            srb_callx_arg(c, ci, i, v, &base[1], &base[2], &mut blkv)?;
        }
        base[1].get()
    };
    line.store(c.frame_mut());
    if splat1 { return srb_call_splat1(c, cc, mid, base, tmp, ci, flags, fp); }
    srb_call_x(c, cc, mid, base, &b0[0], tmp, base[2].get(), blkv, ci, flags, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_send_sym<D_call: Disp, D_general: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: Value, smid: Sym, call: NodePtr, general: NodePtr, g: &SendGuard) -> RV {
    if send_guard(c, g, recv, smid) { <D_call as Disp>::call(c, call, fp) } else { <D_general as Disp>::call(c, general, fp) }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_attrasgn<D_recv: Disp, D_args: DispList, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: H_line, cc: &CallCache, kind: u32) -> RV {
    let k = <D_args as DispList>::len(args);
    // precise: the value of `x.y = v` waits in the slot under the call's frame (the callee's parameter slot may be reassigned)
    let (b0, base) = if crate::gc::PRECISE { let b0 = stage(c, 3 + k)?; (b0, skip(b0, 1)) } else { let b = stage(c, 2 + k)?; (b, b) };
    base[0].set(<D_recv as Disp>::call(c, recv, fp)?);
    <D_args as DispList>::each(c, args, fp,  |c, i, v| { base[2 + i].set(v); Ok(()) })?;
    line.store(c.frame_mut());
    let val = base[1 + k].get();
    if crate::gc::PRECISE { b0[0].set(val); }
    macro_rules! done { () => { if crate::gc::PRECISE { c.set_sp(b0, 0); return Ok(b0[0].get()); } else { return Ok(val); } } }
    if kind == SITE_INTERP { call_cached(c, cc, mid, base, k as u32, std::ptr::null(), flags)?; done!() }
    // baked code: only the site's one fast path inline, as node_call
    let r0 = base[0].get();
    if site_hit(cc, r0, kind) {
        if let Some(r) = site_fast(c, cc, r0, base, k as u32, std::ptr::null(), kind) { r?; done!() }
    }
    call_cached_out(c, cc, mid, base, k as u32, std::ptr::null(), flags)?;
    done!()
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_super<D_args: DispList, H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, args: NodeList, line: H_line, ci: CiRef, zsuper: bool) -> RV {
    // base[2]: the keywords Hash while the arguments run
    let base = stage(c, 3)?;
    base[2].set(NIL);
    let tmp = c.ary_new();
    base[0].set(fp[0].get()); base[1].set(tmp);
    let mut blkv = NIL;
    for i in 0..<D_args as DispList>::len(args) {
        let v = <D_args as DispList>::nth(c, args, i, fp)?;
        srb_callx_arg(c, ci, i, v, &base[1], &base[2], &mut blkv)?;
    }
    line.store(c.frame_mut());
    srb_super(c, base, base[1].get(), base[2].get(), blkv, ci, fp, zsuper)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_yield<D_args: DispList, D_callee: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, args: NodeList, yc: &YieldCache, callee_hash: u64, np: u32) -> RV {
    let k = <D_args as DispList>::len(args);
    let blk = unsafe { (*c.frame).blk };
    if blk.is_null() { return srb_no_block(c); }
    let base = stage(c, 2 + k)?;
    <D_args as DispList>::each(c, args, fp,  |c, i, v| { base[2 + i].set(v); Ok(()) })?;
    if callee_hash == 0 { srb_yield_note(yc, blk); return srb_yield_staged(c, blk, base, k as u32); }
    // baked, one block seen: its entry compiled in, guarded by the iseq (yc.fast is set once its hash matched)
    let b = unsafe { &*blk };
    if let BlockKind::Iseq(is) = b.kind {
        if is as usize == yc.fast.get() && (b.proc_val.get() == UNDEF || !c.proc_data(b.proc_val.get()).is_lambda) {

            // np = 1 + the block's lead parameter count: missing arguments are nil
            if (k as u32) + 1 < np { nil_fill(base, 2 + k, 1 + np as usize); }
            c.set_sp(base, 0);
            let bfp = frame(c, base)?;
            let r = <D_callee as Disp>::spec(c, unsafe { (*is).bentry }, bfp, CallArgs::new(std::ptr::null(), blk));
            c.set_sp(base, 0);
            return r;
        }
    }
    srb_yield_miss(c, yc, callee_hash, blk, base, k as u32)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_yield_x<D_args: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, args: NodeList, ci: CiRef) -> RV {
    let tmp = c.ary_new();
    // base[1]: the keywords Hash
    let base = stage(c, 2)?;
    base[0].set(tmp);
    base[1].set(NIL);
    let mut blkv = NIL;
    for i in 0..<D_args as DispList>::len(args) {
        let v = <D_args as DispList>::nth(c, args, i, fp)?;
        srb_callx_arg(c, ci, i, v, &base[0], &base[1], &mut blkv)?;
    }
    let r = srb_yield_x(c, base[0].get(), base[1].get());
    c.set_sp(base, 0);
    r
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_block_given(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {
    // a block or lambda frame may run a define_method body (rt::frame_block_given)
    let (has, kind) = unsafe { (!(*c.frame).blk.is_null(), (*c.frame).kind) };
    Ok(Value::bool(if kind != FK_LAMBDA && kind != FK_BLOCK { has } else { srb_block_given_slow(c) }))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_lambda(c: &mut Ctx, n: NodePtr, fp: Fp, blk: IseqRef) -> RV {
    srb_lambda(c, blk, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_plus<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() { if let Some(r) = lhs.fix_add(rhs) { return Ok(r); } }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2(lhs, rhs, R_FLO_PLUS, R_INT_PLUS) { if ty == 0 { tf.add(TF_FLO); } return Ok(c.float_new(x + y)); }
        return srb_binop(c, lhs, rhs, s::plus, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::plus, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_minus<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() { if let Some(r) = lhs.fix_sub(rhs) { return Ok(r); } }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2(lhs, rhs, R_FLO_MINUS, R_INT_MINUS) { if ty == 0 { tf.add(TF_FLO); } return Ok(c.float_new(x - y)); }
        return srb_binop(c, lhs, rhs, s::minus, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::minus, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_mul<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { if let Some(r) = lhs.fix_mul(rhs) { return Ok(r); } }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2(lhs, rhs, R_FLO_MUL, R_INT_MUL) { if ty == 0 { tf.add(TF_FLO); } return Ok(c.float_new(x * y)); }
        return srb_binop(c, lhs, rhs, s::mul, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::mul, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_div<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && rhs.as_fix() != 0 && !c.int_redef() {
        let (x, y) = (lhs.as_fix(), rhs.as_fix());
        let q = if (x % y != 0) && ((x < 0) != (y < 0)) { x / y - 1 } else { x / y };
        if Value::fixable(q) { return Ok(Value::fix(q)); }
    }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2(lhs, rhs, R_FLO_DIV, R_INT_DIV) { if ty == 0 { tf.add(TF_FLO); } return Ok(c.float_new(x / y)); }
        return srb_binop(c, lhs, rhs, s::div, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::div, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_pow<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_POW) {
        let (x, y) = (lhs.flonum_val(), rhs.flonum_val());
        if x >= 0.0 { return Ok(c.float_new(crate::numeric::libm_pow(x, y))); }
    }
    srb_binop(c, lhs, rhs, s::pow, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_mod<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && rhs.as_fix() != 0 && !c.int_redef() {
        let (x, y) = (lhs.as_fix(), rhs.as_fix());
        let m = x % y;
        let m = if m != 0 && ((m < 0) != (y < 0)) { m + y } else { m };
        return Ok(Value::fix(m));
    }
    srb_binop(c, lhs, rhs, s::modulo, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_lt<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(Value::bool(lhs.fix_ord() < rhs.fix_ord())); }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2_cmp(lhs, rhs, R_FLO_LT, R_INT_LT) { if ty == 0 { tf.add(TF_FLO); } return Ok(Value::bool(x < y)); }
        return srb_binop(c, lhs, rhs, s::lt, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::lt, line.pos(), cc)
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_lt<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> Result<bool, Esc> {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(lhs.fix_ord() < rhs.fix_ord()); }
    if tf_flo(ty) {
        if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_LT) { if ty == 0 { tf.add(TF_FLO); } return Ok(lhs.flonum_val() < rhs.flonum_val()); }
        if ty == 0 { return Ok(srb_binop(c, lhs, rhs, s::lt, line.pos(), cc)?.truthy()); }
    }
    Ok(srb_arith_out(c, lhs, rhs, s::lt, line.pos(), cc)?.truthy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_le<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(Value::bool(lhs.fix_ord() <= rhs.fix_ord())); }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2_cmp(lhs, rhs, R_FLO_LE, R_INT_LE) { if ty == 0 { tf.add(TF_FLO); } return Ok(Value::bool(x <= y)); }
        return srb_binop(c, lhs, rhs, s::le, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::le, line.pos(), cc)
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_le<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> Result<bool, Esc> {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(lhs.fix_ord() <= rhs.fix_ord()); }
    if tf_flo(ty) {
        if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_LE) { if ty == 0 { tf.add(TF_FLO); } return Ok(lhs.flonum_val() <= rhs.flonum_val()); }
        if ty == 0 { return Ok(srb_binop(c, lhs, rhs, s::le, line.pos(), cc)?.truthy()); }
    }
    Ok(srb_arith_out(c, lhs, rhs, s::le, line.pos(), cc)?.truthy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_gt<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(Value::bool(lhs.fix_ord() > rhs.fix_ord())); }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2_cmp(lhs, rhs, R_FLO_GT, R_INT_GT) { if ty == 0 { tf.add(TF_FLO); } return Ok(Value::bool(x > y)); }
        return srb_binop(c, lhs, rhs, s::gt, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::gt, line.pos(), cc)
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_gt<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> Result<bool, Esc> {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(lhs.fix_ord() > rhs.fix_ord()); }
    if tf_flo(ty) {
        if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_GT) { if ty == 0 { tf.add(TF_FLO); } return Ok(lhs.flonum_val() > rhs.flonum_val()); }
        if ty == 0 { return Ok(srb_binop(c, lhs, rhs, s::gt, line.pos(), cc)?.truthy()); }
    }
    Ok(srb_arith_out(c, lhs, rhs, s::gt, line.pos(), cc)?.truthy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_ge<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(Value::bool(lhs.fix_ord() >= rhs.fix_ord())); }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2_cmp(lhs, rhs, R_FLO_GE, R_INT_GE) { if ty == 0 { tf.add(TF_FLO); } return Ok(Value::bool(x >= y)); }
        return srb_binop(c, lhs, rhs, s::ge, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::ge, line.pos(), cc)
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_ge<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> Result<bool, Esc> {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(lhs.fix_ord() >= rhs.fix_ord()); }
    if tf_flo(ty) {
        if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_GE) { if ty == 0 { tf.add(TF_FLO); } return Ok(lhs.flonum_val() >= rhs.flonum_val()); }
        if ty == 0 { return Ok(srb_binop(c, lhs, rhs, s::ge, line.pos(), cc)?.truthy()); }
    }
    Ok(srb_arith_out(c, lhs, rhs, s::ge, line.pos(), cc)?.truthy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_eq<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(Value::bool(lhs == rhs)); }
    if tf_flo(ty) { if let Some((x, y)) = flo2_cmp(lhs, rhs, R_FLO_EQ, R_INT_EQ) { if ty == 0 { tf.add(TF_FLO); } return Ok(Value::bool(x == y)); } }
    // nil / true / false / Symbol receivers: == is identity
    if lhs.is_special() && !redef(R_IMM_EQ) { return Ok(Value::bool(lhs == rhs)); }
    if ty == 0 { return srb_eq(c, lhs, rhs, line.pos(), cc); }
    srb_arith_out(c, lhs, rhs, s::eq, line.pos(), cc)
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_eq<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> Result<bool, Esc> {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(lhs == rhs); }
    if tf_flo(ty) { if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_EQ) { if ty == 0 { tf.add(TF_FLO); } return Ok(lhs.flonum_val() == rhs.flonum_val()); } }
    if lhs.is_sym() && rhs.is_sym() && !redef(R_IMM_EQ) { return Ok(lhs == rhs); }
    if ty == 0 { return Ok(srb_eq(c, lhs, rhs, line.pos(), cc)?.truthy()); }
    Ok(srb_arith_out(c, lhs, rhs, s::eq, line.pos(), cc)?.truthy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_neq<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(Value::bool(lhs != rhs)); }
    if tf_flo(ty) {
        if let Some((x, y)) = flo2_cmp(lhs, rhs, R_FLO_EQ, R_INT_EQ) { if ty == 0 { tf.add(TF_FLO); } return Ok(Value::bool(x != y)); }
        return srb_binop(c, lhs, rhs, s::neq, line.pos(), cc);
    }
    srb_arith_out(c, lhs, rhs, s::neq, line.pos(), cc)
}
#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_TEST_node_opt_neq<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> Result<bool, Esc> {
    if lhs.both_fix(rhs) && !c.int_redef() { return Ok(lhs != rhs); }
    if tf_flo(ty) {
        if lhs.is_flonum() && rhs.is_flonum() && !redef(R_FLO_EQ) { if ty == 0 { tf.add(TF_FLO); } return Ok(lhs.flonum_val() != rhs.flonum_val()); }
        if ty == 0 { return Ok(srb_binop(c, lhs, rhs, s::neq, line.pos(), cc)?.truthy()); }
    }
    Ok(srb_arith_out(c, lhs, rhs, s::neq, line.pos(), cc)?.truthy())
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_ltlt<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() {
        if let Some(r) = lhs.fix_shl(rhs.as_fix()) { return Ok(r); }
    }
    // Array#<< / String#<< themselves.  They raise with this node's line and no frame of their own, as CRuby.
    // Each is one compare of the class and the redefinition (fast_*_ltlt): no type switch.
    if lhs.is_heap() {
        let k = obj_klass(lhs).raw();
        // a frozen Array (the only raise of Array#<<) goes out of line, keeping the line's store off this path
        if k == fast_ary_ltlt() && obj_flags(lhs) & FL_FROZEN == 0 {
            return crate::builtins::array_methods::a_ltlt::call(c, lhs, &[rhs], Blk::NONE);
        }
        if k == fast_str_ltlt() {
            // the common case of String#<< (a String of the same encoding onto a modifiable one: neither frozen nor
            // locked, one test as str_modify); the rest, which may raise, is String#<<
            if is_string(rhs) && obj_flags(lhs) & FL_MODIFY_CHECK == 0 && c.str_enc(lhs) == c.str_enc(rhs) { c.str_append_same_enc(lhs, rhs); return Ok(lhs); }
            line.store(c.frame_mut());
            return crate::builtins::string_methods::s_ltlt::call(c, lhs, &[rhs], Blk::NONE);
        }
    }
    srb_ltlt_out(c, lhs, rhs, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_gtgt<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() {
        let k = rhs.as_fix();
        if k >= 0 { return Ok(Value::fix(if k >= 63 { if lhs.as_fix() < 0 { -1 } else { 0 } } else { lhs.as_fix() >> k })); }
    }
    srb_binop(c, lhs, rhs, s::gtgt, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_xor<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() { if let Some(r) = Value::odd(lhs.raw() ^ rhs.raw()) { return Ok(r); } }
    srb_binop(c, lhs, rhs, s::xor, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_and<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() { if let Some(r) = Value::odd(lhs.raw() & rhs.raw()) { return Ok(r); } }
    srb_binop(c, lhs, rhs, s::and, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_or<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, lhs: Value, rhs: Value, line: H_line, cc: &OpCc) -> RV {
    if lhs.is_fixnum() && rhs.is_fixnum() && !c.int_redef() { if let Some(r) = Value::odd(lhs.raw() | rhs.raw()) { return Ok(r); } }
    srb_binop(c, lhs, rhs, s::or, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_aref<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: Value, idx: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    // the class load sits between the two tag tests, or they are merged into setcc / or
    // Array#[] / Hash#[] themselves
    if recv.is_heap() && obj_klass(recv).raw() == fast_ary_aref() && idx.is_fixnum() {
        return Ok(crate::builtins::array_methods::ary_entry(c, recv, idx.as_fix()));
    } else if tf_hash(ty) && is_hash(recv) && obj_klass(recv) == vm().c_hash.get() && !redef(R_HASH_AREF) {
        if ty == 0 { tf.add(TF_HASH); }
        return crate::builtins::hash_methods::h_aref_at(c, recv, idx, line);
    }
    srb_aref_out(c, recv, idx, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_opt_aset<H_line: crate::vm::LineHole>(c: &mut Ctx, n: NodePtr, fp: Fp, recv: Value, idx: Value, val: Value, line: H_line, cc: &OpCc, tf: &TyFb, ty: u32) -> RV {
    // Array#[]= (its in-place case here, the rest in srb_aset_out) / Hash#[]= themselves
    if recv.is_heap() && obj_klass(recv).raw() == fast_ary_aset() && idx.is_fixnum() {
        if crate::builtins::array_methods::ary_set_in(c, recv, idx.as_fix(), val) { return Ok(val); }
    } else if tf_hash(ty) && is_hash(recv) && obj_klass(recv) == vm().c_hash.get() && !redef(R_HASH_ASET) {
        if ty == 0 { tf.add(TF_HASH); }
        return crate::builtins::hash_methods::h_aset_at(c, recv, idx, val, line);
    }
    srb_aset_out(c, recv, idx, val, line.pos(), cc)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_method_entry<H_line: crate::vm::LineHole, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, nlocals: u32, nfill: u32, nparams: u32, flags: u32, line: H_line, body: NodePtr, ca: CallArgs) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit_body("entry", n, flags & ME_ENV != 0, nparams as usize, !ca.blk.is_null());
    // nothing in a leaf body can call, raise or look at a frame
    if flags & ME_LEAF != 0 { return <D_body as Disp>::call(c, body, fp); }
    let me = ca.me;
    let blk = ca.blk;
    // id 0: no block can return to this frame, and its own `return` is caught by the innermost entry
    let id = if flags & ME_ID != 0 { c.next_serial() } else { 0 };
    let prev = c.frame;
    let mut fs = FrameA16 { f: Frame { prev, fp: head(fp), me, blk, id, pos: line.pos(), kind: FK_METHOD, visi: VISI_PUBLIC, lite: true, pad: std::cell::Cell::new(0) } };
    let fr = &mut fs.f;
    // no native stack check here: whoever calls an entry out of line makes it (run_entry, site_fast)
    // a shared frame (the caller's, CallArgs) has no slots of its own and keeps the caller's env
    if !(shareable(nlocals, nparams, flags) && ca.shared) {
        enter(c, fp, nlocals, nparams)?;
        fp[1].set(NIL);
    }
    let mut i = 2 + nparams;
    while i < nfill { slot(fp, i).set(NIL); i += 1; }
    if flags & ME_ENV != 0 { { let is = unsafe { &*fr.iseq() }; crate::vm::with_block_held(c, blk, |c| make_env(c, is, fp, NIL)); } }
    c.frame = &mut *fr;
    let r = <D_body as Disp>::call(c, body, fp);
    // compiled in and no call in the body: `prev` stays in a register and the reload of fr.prev (a store-load
    // round trip) goes; out of line it would cost a saved register
    c.frame = if flags & ME_NOCALL != 0 && ca.inl { prev } else { fr.prev };
    match r {
        Ok(v) => Ok(v),
        Err(e) => if c.esc == EscKind::Return && c.esc_tag == id { c.esc = EscKind::None; Ok(c.esc_val) } else { Err(e) },
    }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_block_entry<H_line: crate::vm::LineHole, D_body: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, nlocals: u32, nfill: u32, nparams: u32, flags: u32, line: H_line, body: NodePtr, ca: CallArgs) -> RV {
    let b = unsafe { &*ca.blk };
    // a lambda (ME_LAMBDA, called with its exact arity) is its own return target
    let lambda = flags & ME_LAMBDA != 0;
    // shared: an inline iterator (node_call_blk, IT_SHARE) made this frame, self and env once for its loop
    let shared = ca.shared && flags & (ME_LAMBDA | ME_ENV) == 0;
    let id = if lambda { c.next_serial() } else { b.home_id };
    // iseq null: Frame::iseq() takes it from self_blk when asked
    let mut fr = FrameFull {
        h: Frame { prev: c.frame, fp: head(fp), me: b.me, blk: b.outer_blk, id, pos: line.pos(), kind: if lambda { FK_LAMBDA } else { FK_BLOCK }, visi: VISI_PUBLIC, lite: false, pad: std::cell::Cell::new(0) },
        cref: b.cref, iseq: std::ptr::null(), self_blk: b, defined_class: b.defined_class.get(),
    };
    if !shared {
        fp[0].set(b.self_.get());
        fp[1].set(b.env.get());
    }
    let mut i = 2 + nparams;
    while i < nfill { slot(fp, i).set(NIL); i += 1; }
    enter_base(c, fp, nlocals)?;
    if flags & ME_ENV != 0 { { let is = unsafe { &*fr.h.iseq() }; let env = b.env.get(); crate::vm::with_block_held(c, b, |c| make_env(c, is, fp, env)); } }
    if !shared { c.frame = &mut fr.h; }
    let mut r = <D_body as Disp>::call(c, body, fp);
    // redo runs the body again out of line (a second inline copy would double the block's code)
    if r.is_err() && c.esc == EscKind::Redo { r = srb_block_redo(c, body, fp); }
    if !shared { c.frame = fr.prev; }
    match r {
        Ok(v) => Ok(v),
        Err(e) => if c.esc == EscKind::Next || (lambda && ((c.esc == EscKind::Return && c.esc_tag == id) || (c.esc == EscKind::Break && c.esc_tag == b.tag))) {
            c.esc = EscKind::None; Ok(c.esc_val)
        } else { Err(e) },
    }
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_def(c: &mut Ctx, n: NodePtr, fp: Fp, mid: Sym, body: IseqRef) -> RV {
    srb_def(c, mid, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_singleton_def(c: &mut Ctx, n: NodePtr, fp: Fp, recv: Value, mid: Sym, body: IseqRef) -> RV {
    srb_sdef(c, recv, mid, body)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_class<D_cpath: Disp, D_superclass: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, cpath: NodePtr, name: Sym, superclass: NodePtr, body: IseqRef, has_cpath: bool, has_super: bool) -> RV {
    let outer = if has_cpath { <D_cpath as Disp>::call(c, cpath, fp)? } else { UNDEF };
    let sup = if has_super { <D_superclass as Disp>::call(c, superclass, fp)? } else { UNDEF };
    srb_class(c, outer, name, sup, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_module<D_cpath: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, cpath: NodePtr, name: Sym, body: IseqRef, has_cpath: bool) -> RV {
    let outer = if has_cpath { <D_cpath as Disp>::call(c, cpath, fp)? } else { UNDEF };
    srb_module(c, outer, name, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_sclass(c: &mut Ctx, n: NodePtr, fp: Fp, recv: Value, body: IseqRef) -> RV {
    srb_sclass(c, recv, body, fp)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_alias(c: &mut Ctx, n: NodePtr, fp: Fp, newname: Value, oldname: Value) -> RV {
    srb_alias(c, newname, oldname)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_gvar_alias(c: &mut Ctx, n: NodePtr, fp: Fp, newname: Sym, oldname: Sym) -> RV {
    crate::builtins::kernel::gvar_alias(c, newname, oldname);
    Ok(NIL)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_undef<D_names: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, names: NodeList) -> RV {
    for i in 0..<D_names as DispList>::len(names) {
        let v = <D_names as DispList>::nth(c, names, i, fp)?;
        srb_undef(c, v)?;
    }
    Ok(NIL)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_masgn<D_targets: DispList>(c: &mut Ctx, n: NodePtr, fp: Fp, rhs: Value, tmp: u32, keep: u32, targets: NodeList, splat_rhs: bool) -> RV {
    // precise: rhs (the value of the whole assignment) waits in its own slot across the targets
    if crate::gc::PRECISE { slot(fp, keep).set(rhs); }
    let a = srb_masgn_array(c, crate::gc::kept(slot(fp, keep), rhs), splat_rhs)?;
    slot(fp, tmp).set(a);
    for i in 0..<D_targets as DispList>::len(targets) { <D_targets as DispList>::nth(c, targets, i, fp)?; }
    Ok(crate::gc::kept(slot(fp, keep), rhs))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_masgn_elem(c: &mut Ctx, n: NodePtr, fp: Fp, tmp: u32, idx: u32, kind: u32, post: u32) -> RV {
    let a = slot(fp, tmp).get();
    Ok(srb_masgn_elem(c, a, idx, kind, post))
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_unsupported(c: &mut Ctx, n: NodePtr, fp: Fp, what: Str) -> RV {
    srb_unsupported(c, what)
}


#[inline(always)]
#[allow(unused_variables, unused_mut, non_snake_case, unused_unsafe)]
pub fn EVAL_node_special<D_arg: Disp>(c: &mut Ctx, n: NodePtr, fp: Fp, kind: u32, arg: NodePtr) -> RV {
    srb_special::<D_arg>(c, n, fp, kind, arg)
}

