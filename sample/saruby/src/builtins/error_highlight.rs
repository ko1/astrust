// The native part of error_highlight (prelude/lib/error_highlight/): a backtrace location's prism node id and
// the node of that id in a re-parse of the file, in place of RubyVM::AbstractSyntaxTree and the prism gem.
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::args::{Args, Rooted};
use crate::{cfa, cfa_pairs};
use crate::prism_generic::{Field, GNode};
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

/// [type, node_id, start_offset, length, {field => node | [node] | [start, length] | Symbol | String | Integer | nil}]
// the fields' Hash and a field's Array parked while the children are made
fn node_value(c: &mut Ctx, n: &GNode, consts: &[Vec<u8>]) -> RV {
    c.park(2, |c, q| {
    q.set(0, c.hash_new());
    for (name, f) in &n.fields {
        let v = match f {
            Field::Node(Some(x)) => node_value(c, x, consts)?,
            Field::Nodes(xs) => { q.set(1, c.ary_new_capa(xs.len())); for x in xs { let v = node_value(c, x, consts)?; c.ary_push(q.get(1), v); } q.get(1) }
            Field::Str(s) => c.str_new(s),
            Field::Cst(Some(k)) => Value::sym(intern(&consts[*k as usize])),
            Field::Csts(ks) => { let a = c.ary_new_capa(ks.len()); for k in ks { c.ary_push(a, Value::sym(intern(&consts[*k as usize]))); } a }
            Field::Loc(Some(l)) => c.ary_new_from(&[Value::fix(l.start as i64), Value::fix(l.len as i64)]),
            Field::Int(i) => Value::fix(*i as i64),
            Field::Node(None) | Field::Cst(None) | Field::Loc(None) | Field::Other => NIL,
        };
        crate::hash::hash_set(c, q.get(0), Value::sym(intern(name.as_bytes())), v)?;
    }
    Ok(c.ary_new_from(&[Value::sym(intern(n.ty.as_bytes())), Value::fix(n.id as i64), Value::fix(n.loc.start as i64), Value::fix(n.loc.len as i64), q.get(0)]))
    })
}

// __saruby__.eh_find(path, node_id): [source, line offsets, node] or nil (no such file or node)
cfa!(eh_find, |c, a, _b| {
    let p = crate::string::expect_str(c, a.arg(0).v(c))?;
    let path = c.str_bytes(p).to_vec();
    // read after expect_str: to_str runs Ruby code
    if !a.arg(1).v(c).is_fixnum() { return Ok(NIL); }
    let id = a.arg(1).v(c).as_fix() as u32;
    let Ok(src) = std::fs::read(String::from_utf8_lossy(&path).as_ref()) else { return Ok(NIL) };
    let (root, offsets, consts) = crate::prism_generic::parse(&src, &path);
    let Some(n) = root.find(id) else { return Ok(NIL) };
    // the node and the source parked while the next one is made
    c.park(2, |c, p| {
        p.set(0, node_value(c, n, &consts)?);
        p.set(1, c.str_new(&src));
        let offs: Vec<Value> = offsets.iter().map(|&o| Value::fix(o as i64)).collect();
        let o = c.ary_from_vec(offs);
        Ok(c.ary_new_from(&[p.get(1), o, p.get(0)]))
    })
});

// __saruby__.eh_node_id(location): its prism node id (RubyVM::AbstractSyntaxTree.node_id_for_backtrace_location), or nil
cfa!(eh_node_id, |c, a, _b| {
    if !a.arg(0).v(c).is_heap() { return Ok(NIL); }
    let n = ivar_get(c, a.arg(0).v(c), intern(b"__nid"));
    Ok(if n.is_fixnum() && n.as_fix() > 0 { n } else { NIL })
});

// 0: not loaded, 1: loaded, 2: disabled (--disable-error_highlight: options are read on another thread)
static STATE: AtomicU8 = AtomicU8::new(0);
pub fn disable() { STATE.store(2, Relaxed); }

/// Boot: what gem_prelude's `require "error_highlight"` makes visible, without compiling the library: CoreExt
/// prepended to NameError / TypeError / ArgumentError (so a detailed_message defined on them is behind it, as in
/// CRuby) and ErrorHighlight's entry points, each a stub that loads the library (which redefines them) and calls
/// the real one.
pub fn boot(c: &mut Ctx) {
    if STATE.load(Relaxed) == 2 { return; }
    let m = define_module(c, "ErrorHighlight");
    let ce = define_module_under(c, m, "CoreExt");
    define_cfunc(c, ce, "detailed_message", stub_detailed_message, -1);
    let v = c.vm();
    for k in [v.c_name_error.get(), v.c_type_error.get(), v.c_argument_error.get()] { prepend_module(c, k, ce); }
    cfa_pairs!(stub_detailed_message, stub_spot, stub_formatter, stub_formatter_set);
    define_singleton_cfunc(c, m, "spot", stub_spot, -1);
    define_singleton_cfunc(c, m, "formatter", stub_formatter, -1);
    define_singleton_cfunc(c, m, "formatter=", stub_formatter_set, -1);
    crate::builtins::lazy_consts(c, m, &["DefaultFormatter", "VERSION"], "error_highlight");
}

/// Load the library; false: it did not define the real methods (then the stubs answer as Exception would).
fn load(c: &mut Ctx) -> Result<bool, Esc> {
    if STATE.load(Relaxed) == 0 {
        let f = c.str_new(b"error_highlight");
        crate::builtins::kernel::require_feature(c, f, false)?;
    }
    Ok(STATE.load(Relaxed) == 1)
}

// CoreExt#detailed_message before the library is loaded: its CoreExt#detailed_message, bound to this exception
// (its super is then what is behind CoreExt, as for this call).
// parked: q0 the exception, q1 its arguments, q2 the keywords (loading the library allocates)
cfa!(stub_detailed_message, |c, a, b| {
    let has_kw = kw_arg(c, &a.vals(c)).is_some();
    c.park(3, |c, q| {
        q.set(0, a.recv().v(c));
        q.set(1, c.ary_new_from(&a.vals(c)));
        if !load(c)? { let av = c.ary(q.get(1)).to_vec(); return crate::builtins::exception::exc_detailed_message(c, q.get(0), &av, b); }
        let m = c.vm().m_internal.get();
        q.set(2, if has_kw { let n = c.ary_len(q.get(1)); c.ary_get(q.get(1), n - 1) } else { c.hash_new() });
        funcall(c, m, intern(b"eh_detailed_message"), &[q.get(0), q.get(2)], std::ptr::null())
    })
});

/// ErrorHighlight.spot / .formatter / .formatter= before the library is loaded: the library's, which replaced this.
/// The arguments parked while it loads (slf is the module).
fn stub_call(c: &mut Ctx, a: Args, b: Blk, name: &[u8]) -> RV {
    let has_kw = kw_arg(c, &a.vals(c)).is_some();
    c.park(1, |c, q| {
        q.set(0, c.ary_new_from(&a.vals(c)));
        if !load(c)? { return Ok(NIL); }
        let av = c.ary(q.get(0)).to_vec();
        if has_kw { funcall_kw(c, a.recv().v(c), intern(name), &av, b, true) } else { funcall(c, a.recv().v(c), intern(name), &av, b) }
    })
}
cfa!(stub_spot, |c, a, b| stub_call(c, a, b, b"spot"));
cfa!(stub_formatter, |c, a, b| stub_call(c, a, b, b"formatter"));
cfa!(stub_formatter_set, |c, a, b| stub_call(c, a, b, b"formatter="));

/// The library's native part (required by error_highlight/saruby.rb).
pub fn init(c: &mut Ctx) {
    cfa_pairs!(eh_find, eh_node_id);
    STATE.store(1, Relaxed);
    let m = c.vm().m_internal.get();
    define_singleton_cfunc(c, m, "eh_find", eh_find, 2);
    define_singleton_cfunc(c, m, "eh_node_id", eh_node_id, 1);
}
