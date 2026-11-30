// Fiber.new(blocking:, storage:), fiber storage (Fiber[] / []= / #storage), blocking fibers and
// Fiber#inspect; the switching itself is fiber.rs.
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::builtins::kernel::*;
use crate::builtins::thread::key_sym;
use crate::args::Rooted;
use crate::fiber::{current, storage, set_storage};
use crate::hash::*;
use crate::heap::is_frozen;
use crate::object::*;
use crate::value::*;
use crate::vm::*;
use crate::symbol::intern;

fn dup(c: &mut Ctx, v: Value) -> RV { if v == NIL { Ok(NIL) } else { crate::builtins::object::obj_dup(c, v, false, None) } }

fn validate(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    if v == NIL { return Ok(()); }
    if !is_hash(v) { return type_err(c, "storage must be a hash"); }
    if is_frozen(v) { let k = c.vm().c_frozen_error.get(); return err(c, k, "storage must not be frozen"); }
    crate::hash::hash_each(c, v, |c, k, _| {
        if !k.is_sym() { return type_err(c, format!("wrong argument type {} (expected Symbol)", class_name_for_err(c, k))); }
        Ok(())
    })
}

/// A copy of the running fiber's storage, for a new fiber or thread.
pub fn inherited_storage(c: &mut Ctx) -> RV { let f = current(c); let s = storage(c, f); dup(c, s) }

crate::cfa!(f_s_new, |c, a, b| {
    let mut blocking = false;
    let mut st = UNDEF;
    if let Some(h) = a.kw(c) {
        let (kb, kp, ks) = (sym_value("blocking"), sym_value("pool"), sym_value("storage"));
        let mut unknown = vec![];
        crate::hash::hash_each(c, h.v(c), |c, k, v| {
            if k == kb { blocking = v.truthy(); } else if k == ks { st = v; } else if k != kp { unknown.push(inspect_str(c, k)?); }
            Ok(())
        })?;
        if !unknown.is_empty() { return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", "))); }
    }
    if b.is_null() { return arg_err(c, "tried to create Proc object without a block"); }
    // slots: the class, the Proc, the storage (st read from the keyword Hash is parked too)
    c.park(3, |c, ps| {
        ps.set(0, a.recv().v(c)); ps.set(2, st);
        ps.set(1, block_to_proc(c, b)?);
        let st = if st == UNDEF || st == TRUE { inherited_storage(c)? } else { validate(c, ps.get(2))?; dup(c, ps.get(2))? };
        ps.set(2, st);
        Ok(crate::fiber::new_user_fiber(c, ps.get(0), ps.get(1), blocking, ps.get(2)))
    })
});

crate::cfa!(f_s_aref, |c, a, _b| {
    let k = key_sym(c, a.arg(0).v(c))?;
    let h = storage(c, current(c));
    if h == NIL { return Ok(NIL); }
    Ok(hash_get_opt(c, h, k)?.unwrap_or(NIL))
});

crate::cfa!(f_s_aset, |c, a, _b| {
    // v parked first (key_sym may run Ruby code) and across the storage Hash allocation; the fiber and its storage are read again from CUR
    c.park(2, |c, q| {
        q.set(0, a.arg(1).v(c));
        let ksym = key_sym(c, a.arg(0).v(c))?; q.set(1, ksym);
        if storage(c, current(c)) == NIL {
            if q.get(0) == NIL { return Ok(NIL); }
            let h = c.hash_new();
            set_storage(c, current(c), h);
        }
        if q.get(0) == NIL { return Ok(hash_delete(c, storage(c, current(c)), q.get(1))?.unwrap_or(NIL)); }
        hash_aset(c, storage(c, current(c)), q.get(1), q.get(0))?;
        Ok(q.get(0))
    })
});

fn same_fiber(c: &mut Ctx, f: Value) -> Result<(), Esc> {
    if f != current(c) { return arg_err(c, "Fiber storage can only be accessed from the Fiber it belongs to"); }
    Ok(())
}

crate::cfa!(f_storage, |c, a, _b| {
    same_fiber(c, a.recv().v(c))?;
    let h = storage(c, a.recv().v(c));
    dup(c, h)
});

crate::cfa!(f_storage_set, |c, a, _b| {
    if let (Some(f), true) = (c.caller_frame(), crate::builtins::misc::warning_category_enabled(1)) {
        let msg = format!("{}:{}: warning: Fiber#storage= is experimental and may be removed in the future!\n", frame_file(f), f.line());
        warn_str(c, &msg);
    }
    // slots: the fiber, the argument
    c.park(2, |c, p| {
        p.set(0, a.recv().v(c)); p.set(1, a.arg(0).v(c));
        same_fiber(c, p.get(0))?;
        validate(c, p.get(1))?;
        let h = dup(c, p.get(1))?;
        set_storage(c, p.get(0), h);
        Ok(p.get(1))
    })
});

crate::cfa!(f_blocking_p, |c, a, _b| { Ok(Value::bool(crate::fiber::is_blocking(c, a.recv().v(c)))) });

// The thread's blocking count, which is 1 while a blocking fiber runs (CRuby th->blocking).
crate::cfa!(f_s_blocking_p, |c, a, _b| {
    Ok(if crate::fiber::is_blocking(c, current(c)) { Value::fix(1) } else { FALSE })
});

crate::cfa!(f_s_blocking, |c, a, b| {
    let f = current(c);
    if crate::fiber::is_blocking(c, f) { return yield1(c, b, f); }
    crate::fiber::set_blocking(c, f, true);
    let r = yield1(c, b, f);
    // the fiber that ran the block is the current one again (f may have moved)
    let f = current(c);
    crate::fiber::set_blocking(c, f, false);
    r
});

// Fiber.set_scheduler(s): the old one is closed first.
crate::cfa!(f_s_set_scheduler, |c, a, _b| crate::builtins::thread::set_scheduler(c, a.arg(0).v(c)));
crate::cfa!(f_s_scheduler, |c, a, _b| { Ok(crate::builtins::thread::thread_scheduler(c)) });
crate::cfa!(f_s_current_scheduler, |c, a, _b| { Ok(crate::builtins::thread::scheduler_current(c)) });
// Fiber.schedule(*args, &b): the scheduler's #fiber makes and starts the fiber (rb_fiber_s_schedule).
crate::cfa!(f_s_schedule, |c, a, b| {
    let s = crate::builtins::thread::thread_scheduler(c);
    if s == NIL { return err(c, c.vm().c_runtime_error.get(), "No scheduler is available!"); }
    match a.kw(c) {
        Some(_) => funcall_kw(c, s, intern(b"fiber"), &a.vals(c), b, true),
        None => funcall(c, s, intern(b"fiber"), &a.vals(c), b),
    }
});

// CRuby fiber_to_s: "#<Fiber:0x... file:line (status)>", no location for a thread's root fiber.
crate::cfa!(f_inspect, |c, a, _b| {
    let (st, resuming) = crate::fiber::status(c, a.recv().v(c));
    let p = crate::fiber::first_proc(c, a.recv().v(c));
    let loc = if p != NIL && is_proc(p) {
        match c.proc_data(p).blk.kind { BlockKind::Iseq(is) => c.iseq_ref(is).map_or(String::new(), |is| format!(" {}:{}", is.info.file, is.info.line)), _ => String::new() }
    } else { String::new() };
    let t = format!("#<{}:{:#018x}{} ({}{})>", class_path(c, real_class_of(c, a.recv().v(c))), a.recv().v(c).raw(), loc, st, if resuming { " by resuming" } else { "" });
    Ok(c.str_new(t.as_bytes()))
});

pub fn init(c: &mut Ctx) {
    let vmr = c.vm();
    let k = vmr.c_fiber.get();
    define_singleton_cfunc(c, k, "new", f_s_new, -1);
    define_singleton_cfunc(c, k, "[]", f_s_aref, 1);
    define_singleton_cfunc(c, k, "[]=", f_s_aset, 2);
    define_singleton_cfunc(c, k, "blocking?", f_s_blocking_p, 0);
    define_singleton_cfunc(c, k, "blocking", f_s_blocking, 0);
    crate::cfa_pairs!(f_s_set_scheduler, f_s_new, f_s_aref, f_s_aset, f_storage, f_storage_set, f_blocking_p, f_s_blocking_p, f_s_blocking, f_s_scheduler, f_s_current_scheduler, f_s_schedule, f_inspect);
    define_singleton_cfunc(c, k, "set_scheduler", f_s_set_scheduler, 1);
    define_singleton_cfunc(c, k, "scheduler", f_s_scheduler, 0);
    define_singleton_cfunc(c, k, "current_scheduler", f_s_current_scheduler, 0);
    define_singleton_cfunc(c, k, "schedule", f_s_schedule, -1);
    define_cfunc(c, k, "storage", f_storage, 0);
    define_cfunc(c, k, "storage=", f_storage_set, 1);
    define_cfunc(c, k, "blocking?", f_blocking_p, 0);
    define_cfunc(c, k, "to_s", f_inspect, 0);
    crate::builtins::object::alias_builtin(c, k, "inspect", "to_s");
}
