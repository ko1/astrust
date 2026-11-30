// did_you_mean (prelude/lib/did_you_mean{.rb,/}, CRuby 4.0.2's): what gem_prelude's `require "did_you_mean"` makes
// visible, set up at boot without compiling the library; the library is compiled on first use.
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;
use crate::args::{Args, Rooted};
use crate::{cfa, cfa_pairs};
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

// 0: not loaded, 1: loaded, 2: disabled (options are read on another thread), 3: loading
static STATE: AtomicU8 = AtomicU8::new(0);
pub fn disable() { STATE.store(2, Relaxed); }

const CONSTS: &[&str] = &["ClassNameChecker", "Formatter", "Jaro", "JaroWinkler", "KeyErrorChecker", "Levenshtein", "MethodNameChecker",
    "NameErrorCheckers", "NullChecker", "PatternKeyNameChecker", "PlainFormatter", "RequirePathChecker", "SpellChecker", "TreeSpellChecker",
    "VERSION", "VariableNameChecker"];

/// Boot: DidYouMean::Correctable prepended where the library's correct_error puts it (so a detailed_message defined
/// on those classes is behind it, as in CRuby), each public method a stub that loads the library and calls the real one.
pub fn boot(c: &mut Ctx) {
    if STATE.load(Relaxed) == 2 { return; }
    let m = define_module(c, "DidYouMean");
    let co = define_module_under(c, m, "Correctable");
    cfa_pairs!(dym_detailed_message, dym_original_message, dym_corrections, dym_spell_checker, dym_spell_checkers, dym_correct_error, dym_formatter, dym_set_formatter);
    define_cfunc(c, co, "detailed_message", dym_detailed_message, -1);
    define_cfunc(c, co, "original_message", dym_original_message, 0);
    define_cfunc(c, co, "corrections", dym_corrections, 0);
    define_cfunc(c, co, "spell_checker", dym_spell_checker, 0);
    let v = c.vm();
    for k in [v.c_name_error.get(), v.c_key_error.get(), v.c_load_error.get(), v.c_no_matching_pattern_key_error.get()] { prepend_module(c, k, co); }
    define_singleton_cfunc(c, m, "spell_checkers", dym_spell_checkers, 0);
    define_singleton_cfunc(c, m, "correct_error", dym_correct_error, 2);
    define_singleton_cfunc(c, m, "formatter", dym_formatter, 0);
    define_singleton_cfunc(c, m, "formatter=", dym_set_formatter, 1);
    crate::builtins::lazy_consts(c, m, CONSTS, "did_you_mean");
}

fn module(c: &Ctx) -> Option<Value> { const_get_at(c, c.vm().c_object.get(), intern(b"DidYouMean")).filter(|&m| crate::array::is_class_or_module(m)) }

/// $LOAD_PATH once -I and RUBYLIB are in, when they put something there (RequirePathChecker's INITIAL_LOAD_PATH).
pub fn snapshot_load_path(c: &mut Ctx) {
    if STATE.load(Relaxed) == 2 { return; }
    let lp = c.vm().load_path.get();
    if c.ary_len(lp) == 0 { return; }
    let Some(m) = module(c) else { return };
    let v = c.ary(lp).to_vec();
    let d = c.ary_from_vec(v);
    ivar_set_raw(c, m, intern(b"__initial_load_path"), d);
}

// DidYouMean.__initial_load_path: $LOAD_PATH at boot.
cfa!(initial_load_path, |c, a, _b| {
    let s = ivar_get(c, a.recv().v(c), intern(b"__initial_load_path"));
    let v = if s == NIL { vec![] } else { c.ary(s).to_vec() };
    Ok(c.ary_from_vec(v))
});

/// Load the library once; false: it is not (yet) there, so a stub answers by itself.
fn load(c: &mut Ctx) -> Result<bool, Esc> {
    if STATE.load(Relaxed) == 0 {
        STATE.store(3, Relaxed);
        if let Some(m) = module(c) {
            let sk = singleton_class(c, m); cfa_pairs!(initial_load_path); define_private_cfunc(c, sk, "__initial_load_path", initial_load_path, 0);
            // the library defines these itself; a pending autoload would find its own feature "not defining" them
            for n in CONSTS {
                let nm = intern(n.as_bytes());
                if c.class_mut(m).autoload.remove(&nm).is_some() { if let Some(x) = c.class_mut(m).cx.as_mut() { x.const_loc.remove(&nm); } }
            }
        }
        if let Err(e) = crate::builtins::prelude::load_feature(c, "did_you_mean") { STATE.store(0, Relaxed); return Err(e); }
        STATE.store(1, Relaxed);
    }
    Ok(STATE.load(Relaxed) == 1)
}

/// `require "did_you_mean"` of a program: loaded at boot as in CRuby (false), compiled now if it was not.
pub fn require(c: &mut Ctx) -> Option<RV> {
    if STATE.load(Relaxed) == 2 { return None; }
    Some(load(c).map(|_| FALSE))
}

// kw: the stub's own call was given keywords (decided at its entry: loading the library makes other calls)
fn call(c: &mut Ctx, recv: Value, mid: &[u8], args: &[Value], b: Blk, kw: bool) -> RV {
    if kw { funcall_kw(c, recv, intern(mid), args, b, true) } else { funcall(c, recv, intern(mid), args, b) }
}

// A Correctable method before the library is loaded: the library's, bound to this exception (its super is then
// what is behind Correctable, as for this call).
// parked: q0 the exception, q1 its arguments (loading the library allocates; the module does not move)
fn stub_method(c: &mut Ctx, a: Args, b: Blk, name: &[u8]) -> RV {
    let kw = a.kw(c).is_some();
    c.park(2, |c, q| {
        q.set(0, a.recv().v(c));
        q.set(1, c.ary_new_from(&a.vals(c)));
        let co = match load(c)? { true => module(c).and_then(|m| const_get_at(c, m, intern(b"Correctable"))), false => None };
        let Some(co) = co else {
            // while the library loads: as without it
            return match name {
                b"detailed_message" => { let av = c.ary(q.get(1)).to_vec(); crate::builtins::exception::exc_detailed_message(c, q.get(0), &av, b) }
                b"original_message" => funcall(c, q.get(0), intern(b"to_s"), &[], std::ptr::null()),
                _ => Ok(c.ary_new()),
            };
        };
        let um = funcall(c, co, intern(b"instance_method"), &[Value::sym(intern(name))], std::ptr::null())?;
        let mut args = Vec::with_capacity(c.ary_len(q.get(1)) + 1);
        args.push(q.get(0)); args.extend_from_slice(c.ary(q.get(1)));
        call(c, um, b"bind_call", &args, b, kw)
    })
}
cfa!(dym_detailed_message, |c, a, b| stub_method(c, a, b, b"detailed_message"));
cfa!(dym_original_message, |c, a, b| stub_method(c, a, b, b"original_message"));
cfa!(dym_corrections, |c, a, b| stub_method(c, a, b, b"corrections"));
cfa!(dym_spell_checker, |c, a, b| stub_method(c, a, b, b"spell_checker"));

/// DidYouMean.spell_checkers / .correct_error / .formatter / .formatter= before the library is loaded: the library's.
// the arguments parked while the library loads (slf is the module)
fn stub_call(c: &mut Ctx, a: Args, b: Blk, name: &[u8]) -> RV {
    let kw = a.kw(c).is_some();
    c.park(1, |c, q| {
        q.set(0, c.ary_new_from(&a.vals(c)));
        if !load(c)? { return Ok(NIL); }
        let av = c.ary(q.get(0)).to_vec();
        call(c, a.recv().v(c), name, &av, b, kw)
    })
}
cfa!(dym_spell_checkers, |c, a, b| stub_call(c, a, b, b"spell_checkers"));
cfa!(dym_correct_error, |c, a, b| stub_call(c, a, b, b"correct_error"));
cfa!(dym_formatter, |c, a, b| stub_call(c, a, b, b"formatter"));
cfa!(dym_set_formatter, |c, a, b| stub_call(c, a, b, b"formatter="));
