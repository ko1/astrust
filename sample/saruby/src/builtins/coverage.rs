// coverage.so (ext/coverage/coverage.c): lines, oneshot_lines, methods and eval coverage.
// Files compiled while coverage is set up get node_cov counters (compile.rs); nothing else pays.
#![forbid(unsafe_code)]
use crate::array::*;
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::args::Rooted;
use crate::{cfa, cfa_pairs};
use crate::symbol::intern;
use crate::value::*;
use crate::vm::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

const T_LINES: u32 = 1;
const T_BRANCHES: u32 = 2;
const T_METHODS: u32 = 4;
const T_ONESHOT: u32 = 8;
const T_EVAL: u32 = 16;

static SETUP: AtomicBool = AtomicBool::new(false);
static RUNNING: AtomicBool = AtomicBool::new(false);

struct FileCov { nlines: usize, oneshot: Vec<u32>, of: usize }   // of: the measured file whose methods these are
#[derive(Clone, Copy)]
enum Slot { Line(usize, u32), Method(usize, [u32; 4]), Branch }
#[derive(Default)]
struct Cov {
    mode: u32,          // current_mode (0: Coverage.start without arguments)
    state: u8,          // 0 idle, 1 suspended, 2 running
    files: Vec<FileCov>,  // never shrinks: compiled code keeps its file ids
    order: Vec<String>, // paths in first-registration order
    by_name: HashMap<String, usize>,
    slots: Vec<Slot>,
    counts: Vec<i64>,
    iseq_slot: HashMap<usize, u32>,
    defs: Vec<(u32, Value, Sym, Sym)>,   // (method slot, owner, entry name, original name)
    mcounts: HashMap<(u32, Value), i64>, // calls per (method slot, owner of the entry called)
    bases: Vec<(usize, &'static str, [u32; 4], Vec<(&'static str, [u32; 4], u32)>)>,   // branch bases in declaration order
}
thread_local! {
    static COV: RefCell<Cov> = RefCell::new(Cov::default());
    static STUB: Cell<bool> = const { Cell::new(false) };   // Coverage.line_stub is compiling
}

/// node_cov: one more execution of counter `id`.
pub fn hit(c: &Ctx, id: u32) {
    if !RUNNING.load(Relaxed) { return; }
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        let i = id as usize;
        if i >= g.counts.len() { return; }
        // a method counts per entry called (a module_function's copy, define_method's)
        if let Slot::Method(..) = g.slots[i] {
            let o = c.cur_frame().and_then(|f| c.me_ref(f.me)).map_or(NIL, |m| m.owner);
            *g.mcounts.entry((id, o)).or_insert(0) += 1;
            return;
        }
        g.counts[i] += 1;
        if g.mode & T_ONESHOT != 0 && g.counts[i] == 1 {
            if let Slot::Line(f, l) = g.slots[i] { g.files[f].oneshot.push(l); }
        }
    })
}

/// Compiling `file` (from `line`): Some(file id) when its lines are to be counted.
pub fn compile_wants(file: &str, eval: bool, src: &[u8], line: i32) -> Option<usize> {
    if STUB.get() { return COV.with(|cv| { let mut g = cv.borrow_mut(); let id = g.files.len(); g.files.push(FileCov { nlines: 0, oneshot: vec![], of: id }); Some(id) }); }
    if !SETUP.load(Relaxed) || file.starts_with("<internal:") { return None; }
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        if eval {
            let known = g.by_name.get(file).copied();
            if g.mode & T_EVAL == 0 {
                // methods of an eval under a measured file's name count there (its lines do not)
                let of = known.filter(|_| g.mode & T_METHODS != 0)?;
                let id = g.files.len();
                g.files.push(FileCov { nlines: 0, oneshot: vec![], of });
                return Some(id);
            }
            if let Some(f) = known { return Some(f); }
        }
        // the parser's line count: a last line without a newline is not counted
        let nlines = src.iter().filter(|&&b| b == b'\n').count() + if eval { (line.max(1) - 1) as usize } else { 0 };
        let id = g.files.len();
        g.files.push(FileCov { nlines, oneshot: vec![], of: id });
        if g.by_name.insert(file.to_string(), id).is_none() { g.order.push(file.to_string()); }
        Some(id)
    })
}
fn new_slot(g: &mut Cov, s: Slot) -> u32 { g.slots.push(s); g.counts.push(0); (g.slots.len() - 1) as u32 }
/// The counter of one line event (oneshot_lines reports each event's first run).
pub fn line_slot(file: usize, line: u32) -> u32 {
    COV.with(|cv| new_slot(&mut cv.borrow_mut(), Slot::Line(file, line)))
}
/// A method's call counter, when methods are measured.
pub fn method_slot(file: usize, pos: [u32; 4]) -> Option<u32> {
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        if g.mode & T_METHODS == 0 || STUB.get() { return None; }
        Some(new_slot(&mut g, Slot::Method(file, pos)))
    })
}
/// decl_branch_base: Some(base) when branches are measured.
pub fn branch_base(file: usize, ty: &'static str, pos: [u32; 4]) -> Option<usize> {
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        if g.mode & T_BRANCHES == 0 || STUB.get() { return None; }
        g.bases.push((file, ty, pos, vec![]));
        Some(g.bases.len() - 1)
    })
}
/// add_trace_branch_coverage: the counter of one target of `base`.
pub fn branch_target(base: usize, label: &'static str, pos: [u32; 4]) -> u32 {
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        let s = new_slot(&mut g, Slot::Branch);
        g.bases[base].3.push((label, pos, s));
        s
    })
}
pub fn bind_iseq(is: usize, slot: u32) { COV.with(|cv| { cv.borrow_mut().iseq_slot.insert(is, slot); }) }
/// A method entry was added (def, module_function's copy, define_method of a Method): it is reported
/// under its owner and the body's original name, as CRuby's method_coverage_i walks the entries.
#[inline(always)]
pub fn setup() -> bool { SETUP.load(Relaxed) }
#[inline(never)]
pub fn on_me(c: &mut Ctx, me: *const MethodEntry) {
    let Some((is, klass, name, orig)) = c.me_ref(me).and_then(|m| match m.kind { MKind::Iseq(is) => c.iseq_ref(is).map(|i| (is as usize, m.owner, m.name, i.name)), _ => None }) else { return };
    let found = COV.with(|cv| {
        let mut g = cv.borrow_mut();
        let Some(&s) = g.iseq_slot.get(&is) else { return false };
        g.defs.retain(|d| !(d.1 == klass && d.2 == name));
        g.defs.push((s, klass, name, orig));
        true
    });
    if found { root(c, klass); }
}
/// Keep the classes named by method results alive (hidden array on Coverage).
fn root(c: &mut Ctx, v: Value) {
    let m = const_get_at(c, c.vm().c_object.get(), intern(b"Coverage")).unwrap_or(NIL);
    if m == NIL { return; }
    let _: Result<(), Esc> = c.park(3, |c, p| {
        p.set(0, v); p.set(1, m);
        p.set(2, ivar_get(c, p.get(1), intern(b"__classes")));
        if p.get(2) == NIL { p.set(2, c.ary_new()); ivar_set_raw(c, p.get(1), intern(b"__classes"), p.get(2)); }
        c.ary_push(p.get(2), p.get(0));
        Ok(())
    });
}

/// rb_convert_type(v, T_HASH, "Hash", "to_hash")
fn to_hash(c: &mut Ctx, v: Value) -> RV {
    match crate::hash::check_hash(c, v)? {
        Some(h) => Ok(h),
        None => type_err(c, format!("no implicit conversion of {} into Hash", crate::builtins::kernel::class_name_for_err(c, v))),
    }
}
fn rt_err<T>(c: &mut Ctx, m: &str) -> Result<T, Esc> { err(c, c.vm().c_runtime_error.get(), m) }
fn state(_: &mut Ctx) -> u8 { COV.with(|cv| cv.borrow().state) }
fn set_state(s: u8) {
    COV.with(|cv| cv.borrow_mut().state = s);
    SETUP.store(s != 0, Relaxed);
    RUNNING.store(s == 2, Relaxed);
}
cfa!(cv_supported, |c, a, _b| {
    if !a.arg(0).v(c).is_sym() { return type_err(c, format!("wrong argument type {} (expected Symbol)", crate::builtins::kernel::class_name_for_err(c, a.arg(0).v(c)))); }
    Ok(Value::bool(matches!(crate::symbol::sym_bytes(a.arg(0).v(c).as_sym()), b"lines" | b"oneshot_lines" | b"branches" | b"methods" | b"eval")))
});
cfa!(cv_setup, |c, a, _b| {
    if state(c) != 0 { return rt_err(c, "coverage measurement is already setup"); }
    a.check_argc(c, 0, 1)?;
    let mode = if a.is_empty() { 0 } else if a.arg(0).v(c) == Value::sym(intern(b"all")) { T_LINES | T_BRANCHES | T_METHODS | T_EVAL } else {
        let h = to_hash(c, a.arg(0).v(c))?;
        // the Hash (a to_hash result may be new) parked across the lookups
        c.park(1, |c, p| {
        p.set(0, h);
        let on = |c: &mut Ctx, k: &str| -> Result<bool, Esc> { Ok(crate::hash::hash_get_opt(c, p.get(0), sym_value(k))?.is_some_and(|v| v.truthy())) };
        let mut m = 0;
        if on(c, "lines")? { m |= T_LINES; }
        if on(c, "branches")? { m |= T_BRANCHES; }
        if on(c, "methods")? { m |= T_METHODS; }
        if on(c, "oneshot_lines")? {
            if m & T_LINES != 0 { return rt_err(c, "cannot enable lines and oneshot_lines simultaneously"); }
            m |= T_LINES | T_ONESHOT;
        }
        if on(c, "eval")? { m |= T_EVAL; }
        Ok(m)
        })?
    };
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        g.mode = mode;
        g.order.clear(); g.by_name.clear(); g.defs.clear(); g.iseq_slot.clear(); g.bases.retain(|_| false);
    });
    set_state(1);
    Ok(NIL)
});
cfa!(cv_resume, |c, _a, _b| {
    match state(c) { 0 => return rt_err(c, "coverage measurement is not set up yet"), 2 => return rt_err(c, "coverage measurement is already running"), _ => {} }
    set_state(2);
    Ok(NIL)
});
cfa!(cv_start, |c, a, b| { cv_setup::slots(c, a.recv_slot(), a.slots(), b)?; cv_resume(c, NIL, &[], b) });
cfa!(cv_suspend, |c, _a, _b| {
    if state(c) != 2 { return rt_err(c, "coverage measurement is not running"); }
    set_state(1);
    Ok(NIL)
});
/// rb_coverage_peek_result
fn peek(c: &mut Ctx) -> RV {
    if state(c) == 0 { return rt_err(c, "coverage measurement is not enabled"); }
    type Branches = Vec<(&'static str, [u32; 4], Vec<(&'static str, [u32; 4], i64)>)>;
    struct Row { path: String, lines: Vec<Option<i64>>, oneshot: Vec<u32>, methods: Vec<(Value, Sym, [u32; 4], i64)>, branches: Branches }
    let (mode, rows) = COV.with(|cv| {
        let g = cv.borrow();
        let mut rows = vec![];
        for p in &g.order {
            let Some(&f) = g.by_name.get(p) else { continue };
            let mut lines = vec![None; g.files[f].nlines];
            let mut methods: Vec<(Value, Sym, [u32; 4], i64)> = vec![];
            for (i, s) in g.slots.iter().enumerate() {
                if let Slot::Line(ff, l) = *s { if ff == f && (l as usize) >= 1 && (l as usize) <= lines.len() { let e = &mut lines[l as usize - 1]; *e = Some(e.unwrap_or(0) + g.counts[i]); } }
            }
            for &(s, k, _, n) in &g.defs {
                if let Slot::Method(ff, pos) = g.slots[s as usize] {
                    if g.files[ff].of == f {
                        let cnt = g.mcounts.get(&(s, k)).copied().unwrap_or(0);
                        // entries with one key (an alias) add up
                        match methods.iter_mut().find(|m| m.0 == k && m.1 == n && m.2 == pos) { Some(m) => m.3 += cnt, None => methods.push((k, n, pos, cnt)) }
                    }
                }
            }
            let branches: Branches = g.bases.iter().filter(|b| b.0 == f)
                .map(|b| (b.1, b.2, b.3.iter().map(|t| (t.0, t.1, g.counts[t.2 as usize])).collect())).collect();
            rows.push(Row { path: p.clone(), lines, oneshot: g.files[f].oneshot.clone(), methods, branches });
        }
        (g.mode, rows)
    });
    // cold: every object under construction parked (0 out, 1 lines / val, 2 h, 3 b / m, 4 k / key, 5 ch)
    c.park(6, |c, q| {
        q.set(0, c.hash_new());
        for r in rows {
            q.set(1, if mode & T_ONESHOT != 0 {
                let v: Vec<Value> = r.oneshot.iter().map(|&l| Value::fix(l as i64)).collect(); c.ary_from_vec(v)
            } else {
                let v: Vec<Value> = r.lines.iter().map(|x| x.map_or(NIL, Value::fix)).collect(); c.ary_from_vec(v)
            });
            obj_set_flags(q.get(1), FL_FROZEN);
            if mode != 0 {
                q.set(2, c.hash_new());
                if mode & T_LINES != 0 { let k = if mode & T_ONESHOT != 0 { "oneshot_lines" } else { "lines" }; crate::hash::hash_aset(c, q.get(2), sym_value(k), q.get(1))?; }
                if mode & T_BRANCHES != 0 {
                    // branch_coverage: ids numbered over bases and their targets in order
                    q.set(3, c.hash_new());
                    let mut id = 0;
                    let key = |c: &mut Ctx, ty: &str, id: i64, p: [u32; 4]| c.ary_from_vec(vec![sym_value(ty), Value::fix(id), Value::fix(p[0] as i64), Value::fix(p[1] as i64), Value::fix(p[2] as i64), Value::fix(p[3] as i64)]);
                    for (ty, p, ts) in r.branches {
                        q.set(4, key(c, ty, id, p)); id += 1;
                        q.set(5, c.hash_new());
                        for (l, tp, cnt) in ts { let tk = key(c, l, id, tp); id += 1; crate::hash::hash_aset(c, q.get(5), tk, Value::fix(cnt))?; }
                        crate::hash::hash_aset(c, q.get(3), q.get(4), q.get(5))?;
                    }
                    crate::hash::hash_aset(c, q.get(2), sym_value("branches"), q.get(3))?;
                }
                if mode & T_METHODS != 0 {
                    q.set(3, c.hash_new());
                    for (k, n, p, cnt) in r.methods {
                        let key = c.ary_from_vec(vec![k, Value::sym(n), Value::fix(p[0] as i64), Value::fix(p[1] as i64), Value::fix(p[2] as i64), Value::fix(p[3] as i64)]);
                        crate::hash::hash_aset(c, q.get(3), key, Value::fix(cnt))?;
                    }
                    crate::hash::hash_aset(c, q.get(2), sym_value("methods"), q.get(3))?;
                }
                q.set(1, q.get(2));
            }
            let ks = c.str_new(r.path.as_bytes());
            crate::hash::hash_aset(c, q.get(0), ks, q.get(1))?;
        }
        let out = q.get(0);
        obj_set_flags(out, FL_FROZEN);
        Ok(out)
    })
}
cfa!(cv_peek_result, |c, _a, _b| { peek(c) });
cfa!(cv_result, |c, a, _b| {
    if state(c) == 0 { return rt_err(c, "coverage measurement is not enabled"); }
    a.check_argc(c, 0, 1)?;
    let (mut stop, mut clear) = (true, true);
    if let Some(o) = a.get(0) {
        let h = to_hash(c, o.v(c))?;
        (stop, clear) = c.park(1, |c, p| {
            p.set(0, h);
            let st = crate::hash::hash_get_opt(c, p.get(0), sym_value("stop"))?.is_some_and(|v| v.truthy());
            let cl = crate::hash::hash_get_opt(c, p.get(0), sym_value("clear"))?.is_some_and(|v| v.truthy());
            Ok((st, cl))
        })?;
    }
    let r = peek(c)?;
    c.park(1, |c, p| { p.set(0, r);
    if stop && !clear {
        let loc = backtrace_lines(c, 0).first().map(|l| l.split(":in ").next().unwrap_or("").to_string()).unwrap_or_default();
        crate::builtins::kernel::warning_write(c, format!("{}: warning: stop implies clear\n", loc).as_bytes())?;
        clear = true;
    }
    if clear { COV.with(|cv| { let mut g = cv.borrow_mut(); for x in g.counts.iter_mut() { *x = 0; } g.mcounts.clear(); for f in g.files.iter_mut() { f.oneshot.clear(); } }); }
    if stop {
        COV.with(|cv| { let mut g = cv.borrow_mut(); g.order.clear(); g.by_name.clear(); g.defs.clear(); g.iseq_slot.clear(); g.bases.retain(|_| false); });
        set_state(0);
    }
    Ok(p.get(0))
    })
});
// Coverage.line_stub (coverage.rb): 0 for each line a line event counts in the compiled file, nil elsewhere.
cfa!(cv_line_stub, |c, a, _b| {
    let path = crate::builtins::io::path_arg(c, a.arg(0).v(c))?.0;
    let src = match std::fs::read(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&path)) {
        Ok(s) => s,
        Err(e) => return Err(crate::builtins::io::raise_errno_at(c, crate::builtins::exception::io_err_to_errno(&e), "rb_sysopen - ", &path)),
    };
    // File.foreach: a last line without a newline is a line
    let n = src.iter().filter(|&&b| b == b'\n').count() + (src.last().is_some_and(|&b| b != b'\n')) as usize;
    let file: &'static str = Box::leak(String::from_utf8_lossy(&path).into_owned().into_boxed_str());
    let (s0, f0) = COV.with(|cv| { let g = cv.borrow(); (g.slots.len(), g.files.len()) });
    STUB.set(true);
    let r = crate::compile::compile_source(&src, file, 1, IseqKind::Top, vec![]);
    STUB.set(false);
    let mut lines = vec![NIL; n];
    COV.with(|cv| {
        let mut g = cv.borrow_mut();
        for s in &g.slots[s0..] { if let Slot::Line(f, l) = *s { if f >= f0 && l >= 1 && (l as usize) <= n { lines[l as usize - 1] = Value::fix(0); } } }
        g.slots.truncate(s0); g.counts.truncate(s0); g.files.truncate(f0);
    });
    if let Err(m) = r { return syntax_err(c, m, file); }
    Ok(c.ary_from_vec(lines))
});
cfa!(cv_state, |c, _a, _b| {
    Ok(sym_value(match state(c) { 0 => "idle", 1 => "suspended", _ => "running" }))
});
cfa!(cv_running, |c, _a, _b| { Ok(Value::bool(state(c) == 2)) });

/// Init_coverage
pub fn init(c: &mut Ctx) {
    cfa_pairs!(cv_supported, cv_setup, cv_resume, cv_start, cv_suspend, cv_peek_result, cv_result, cv_line_stub, cv_state, cv_running);
    let ob = c.vm().c_object.get();
    let m = const_get_at(c, ob, intern(b"Coverage")).unwrap_or_else(|| define_module(c, "Coverage"));
    define_singleton_cfunc(c, m, "supported?", cv_supported, 1);
    define_singleton_cfunc(c, m, "line_stub", cv_line_stub, 1);
    let f = |c: &mut Ctx, n: &str, fun: CFunc, ar: i32| define_module_function(c, m, n, fun, ar);
    f(c, "setup", cv_setup, -1); f(c, "start", cv_start, -1); f(c, "resume", cv_resume, 0); f(c, "suspend", cv_suspend, 0);
    f(c, "result", cv_result, -1); f(c, "peek_result", cv_peek_result, 0); f(c, "state", cv_state, 0); f(c, "running?", cv_running, 0);
}
