// Fibers with CRuby's semantics (resume / yield / transfer / raise / kill), the switching of green
// threads (builtins/thread.rs), and Enumerator#next / #peek.  A fiber gets its machine stack, Ctx
// and value stack at its first run and gives them back when it ends or is collected; the machine
// and OS side is fiber_os.rs, this file is safe code but for the one call of the switch.
//
// GC: a Fiber is an ordinary object.  The current fiber is a root (CUR); a switched-out fiber's
// machine stack and contexts are traced from its Fiber object (RData::visit), so a suspended fiber
// nothing refers to is collected without running its ensure clauses, as in CRuby.
#![deny(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
use crate::fiber_os::{self as os, FiberCtx, NativeStack};
use crate::array::*;
use crate::heap::Global;
use crate::stack::*;
use crate::value::*;
use crate::vm::*;
use crate::args::Rooted;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

const VSTACK: usize = (1 << 18) + FRAME;   // the last FRAME slots cannot start a frame
/// Fiber starts between collections: at least this many, and as many as fibers held stacks after the last.
const STARTS_MIN: usize = 1024;
/// Ruby calls raise SystemStackError this close to the bottom of a fiber's machine stack.
const NATIVE_MARGIN: usize = 512 << 10;

pub struct FiberData {
    ctx: Option<FiberCtx>,          // None: not started, finished, or the main thread's root
    stack: Option<NativeStack>,
    vstack: Option<Stack>,
    sp: usize,                      // saved stack pointer while switched out (0: none)
    running: bool,                  // the CPU is on this fiber's stack
    main: bool,                     // the main thread's root fiber (its stack is the main stack)
    started: bool,
    done: bool,
    yielding: bool,
    prev: Value,                    // the fiber that resumed this one
    resuming: Value,                // the fiber this one resumed
    proc_: Value,
    xfer: Value,                    // a green thread's arguments, then its result
    exc: bool,                      // the result is an exception
    storage: Value,                 // Fiber[] / Fiber#storage: nil or a Hash
    locals: Value,                  // fiber-local Thread#[] (a non-root fiber's; roots use RThread's)
    owner: Value,                   // root fiber of the thread the fiber belongs to
    blocking: bool,
    killed: bool,                   // Fiber#kill was called (a second call returns false)
    vdirty: bool,                   // ran since the last collection cleared its value stack above sp
}
impl FiberData {
    fn new(proc_: Value) -> FiberData {
        FiberData { ctx: None, stack: None, vstack: None, sp: 0, running: false, main: false, started: false, done: false, yielding: false,
                    prev: NIL, resuming: NIL, proc_, xfer: NIL, exc: false,
                    storage: NIL, locals: NIL, owner: NIL, blocking: false, killed: false, vdirty: true }
    }
    /// Becoming the running fiber: (saved stack pointer, stack top).
    fn enter(&mut self) -> (usize, usize) {
        self.running = true;
        self.vdirty = true;
        (std::mem::take(&mut self.sp), self.stack.as_ref().map_or(0, |s| s.top()))
    }
    /// Being switched out: where the switch saves the stack pointer.
    fn suspend(&mut self) -> *mut usize { self.running = false; &raw mut self.sp }
}
impl FiberData {
    // the machine stack while switched out: ambiguous words
    #[cfg(not(feature = "no_stack_scan"))]
    fn visit_stack(&self, m: &mut crate::gc::Visitor) {
        if self.running || self.sp == 0 || crate::gc::precise_all() { return; }
        match &self.stack {
            Some(s) => m.visit_ambiguous(s.words(self.sp)),
            None if self.main => m.visit_ambiguous(os::main_stack_words(self.sp, crate::gc::stack_base(), crate::STACK_BYTES)),
            None => {}
        }
    }
}
/// The suspended machine stack of the fiber in `d`, if it is one (GcLang::scan_ambiguous).
#[cfg(not(feature = "no_stack_scan"))]
pub fn visit_machine_stack(d: &mut dyn RData, m: &mut crate::gc::Visitor) {
    if let Some(f) = d.as_any_mut().downcast_mut::<FiberData>() { f.visit_stack(m); }
}
/// Fibers holding stacks.
pub fn stacks() -> usize { STACKS.load(Relaxed) }
impl RData for FiberData {
    fn visit(&mut self, m: &mut crate::gc::Visitor) {
        for v in [&mut self.proc_, &mut self.xfer, &mut self.prev, &mut self.resuming, &mut self.storage, &mut self.locals, &mut self.owner] { m.visit(v); }
        if let Some(c) = &mut self.ctx {
            // its stacks are written without barriers; running too (a minor then skips them, and the fiber must
            // not leave the remembered set before it suspends)
            #[cfg(feature = "gc-copy-gen")]
            m.keep_remembered();
            if c.ptr() != crate::vm::scan_ctx() {
                visit_ctx(m, c.get());
                // docs/gc_moving.md 12.2 (the running context is cleared by vm::visit_roots)
                if self.vdirty && crate::gc::collecting() { c.get().clear_free(crate::gc::stack_fill()); self.vdirty = false; }
            }
        }
        #[cfg(not(feature = "no_stack_scan"))]
        self.visit_stack(m);
    }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
impl Drop for FiberData {
    fn drop(&mut self) {
        if let Some(s) = self.vstack.take() { stack_release(s); STACKS.fetch_sub(1, Relaxed); }
    }
}

static CUR: Global = Global::new();          // the running fiber
static MAIN_ROOT: Global = Global::new();
static THREAD_ROOT: Global = Global::new();  // root fiber of the running green thread
static SCHED: Global = Global::new();        // fiber the scheduler runs in, while a green thread runs
static LAST_OUT: Global = Global::new();     // innermost fiber of the thread that just suspended
static ZOMBIE: Global = Global::new();       // a finished fiber whose stacks are released after the switch
static HAS_ZOMBIE: AtomicBool = AtomicBool::new(false);
static KILL: Global = Global::new();         // throw tag of Fiber#kill
static STACKS: AtomicUsize = AtomicUsize::new(0);        // fibers holding stacks
static STARTS: AtomicUsize = AtomicUsize::new(0);        // fiber starts since the GC numbered GC_SEEN
static GC_SEEN: AtomicUsize = AtomicUsize::new(0);
static STACKS_AT_GC: AtomicUsize = AtomicUsize::new(0);
static CUR_TOP: AtomicUsize = AtomicUsize::new(0);   // top of the running fiber's stack; 0: the main stack

fn fd(c: &Ctx, f: Value) -> &FiberData { c.data::<FiberData>(f).expect("a Fiber") }
fn fdm(c: &mut Ctx, f: Value) -> &mut FiberData { c.data_mut::<FiberData>(f).expect("a Fiber") }

/// Top (highest address) of the stack the CPU is running on.
pub fn current_stack_top() -> usize {
    match CUR_TOP.load(Relaxed) { 0 => crate::gc::stack_base(), t => t }
}

pub fn on_fiber_stack() -> bool { CUR_TOP.load(Relaxed) != 0 }

/// The address below which the compiler stops recursing (the stack it may use is what the call checks leave).
pub fn compile_stack_floor() -> usize {
    let (top, size, keep) = match CUR_TOP.load(Relaxed) {
        0 => (crate::gc::stack_base(), crate::STACK_BYTES, 8 << 20),
        t => (t, os::NATIVE_BYTES, NATIVE_MARGIN + (512 << 10)),
    };
    top.saturating_sub(size) + keep
}

fn new_fiber(c: &mut Ctx, klass: Value, proc_: Value) -> Value { new_fiber_with(c, klass, proc_, false, NIL) }
/// storage goes into the payload before the allocation: a Value held across it would be stale.
fn new_fiber_with(c: &mut Ctx, klass: Value, proc_: Value, blocking: bool, storage: Value) -> Value {
    let mut d = FiberData::new(proc_);
    d.owner = THREAD_ROOT.get(c);
    d.blocking = blocking; d.storage = storage;
    c.alloc(klass, Body::Data(Box::new(d)))
}

/// Give a fiber its stacks and a first frame that runs fiber_main.
fn start(c: &mut Ctx, f: Value) -> Result<(), Esc> {
    // the collection may move the fiber: it is read back from the park
    c.park(1, |c, p| {
        p.set(0, f);
        collect_dead_fibers(c);
        let Some((mut stack, _)) = NativeStack::take() else {
            let k = c.vm().c_fiber_error.get();
            return err(c, k, "can't alloc machine stack to fiber");
        };
        let mut ctx = FiberCtx::new(stack.bottom() + NATIVE_MARGIN);
        let vs = stack_new(VSTACK);
        ctx.get().attach_stack(vs);
        let sp = stack.prepare(&mut ctx).expect("an unused stack");
        let d = fdm(c, p.get(0));
        d.started = true; d.sp = sp;
        d.stack = Some(stack); d.ctx = Some(ctx); d.vstack = Some(vs);
        STACKS.fetch_add(1, Relaxed);
        Ok(())
    })
}

/// Stacks come back only when their fibers are collected: collect once fibers have started as
/// often as there were fibers with stacks after the last collection (amortized, like heap growth).
fn collect_dead_fibers(c: &mut Ctx) {
    let n = crate::gc::collections();
    if n != GC_SEEN.load(Relaxed) {
        GC_SEEN.store(n, Relaxed);
        STARTS.store(0, Relaxed);
        STACKS_AT_GC.store(STACKS.load(Relaxed), Relaxed);
    }
    if STARTS.fetch_add(1, Relaxed) < STACKS_AT_GC.load(Relaxed).max(STARTS_MIN) { return; }
    crate::gc::collect_auto(c);
}

/// Release what a finished fiber no longer needs (it cannot be done on its own stack).
#[inline(always)]
fn reap(c: &mut Ctx) { if HAS_ZOMBIE.load(Relaxed) { reap_zombie(c); } }
#[inline(never)]
fn reap_zombie(c: &mut Ctx) {
    HAS_ZOMBIE.store(false, Relaxed);
    let z = ZOMBIE.get(c);
    ZOMBIE.set(c, NIL);
    let d = fdm(c, z);
    d.stack = None; d.ctx = None; d.sp = 0;
    if let Some(s) = d.vstack.take() { stack_release(s); STACKS.fetch_sub(1, Relaxed); }
}

/// Switch to `to`, entered at (sp, top) by FiberData::enter, passing `v` (an exception if `exc`);
/// the running fiber's stack pointer goes to `save` (FiberData::suspend).  Returns what the
/// switch that comes back passes.
#[inline(always)]
fn leave(c: &mut Ctx, to: Value, (to_sp, top): (usize, usize), save: *mut usize, v: Value, exc: bool) -> (Value, bool) {
    debug_assert!(to_sp != 0);
    CUR.set(c, to);
    CUR_TOP.store(top, Relaxed);
    // SAFETY: to_sp is the stack pointer saved by the last switch out of `to` (or laid out by start),
    // taken from its FiberData, which owns that stack; `to` is reachable (CUR), so the stack stays
    // mapped; `save` points into the running fiber's FiberData and is written before the switch;
    // no borrow is held across it
    #[allow(unsafe_code)]
    let r = unsafe { os::switch(save, to_sp, v, exc) };
    reap(c);
    c.redef = crate::rt::redef_word();   // the others may have redefined an operator meanwhile
    r
}

/// Leave the running fiber `cur` for `to`, passing `v` (an exception to raise there if `exc`).
fn switch_to(c: &mut Ctx, cur: Value, to: Value, v: Value, exc: bool) -> Result<(Value, bool), Esc> {
    // start may collect: the three are read back from the park
    let (cur, to, v) = if fd(c, to).started { (cur, to, v) } else {
        c.park(3, |c, p| { p.set(0, cur); p.set(1, to); p.set(2, v); start(c, p.get(1))?; Ok((p.get(0), p.get(1), p.get(2))) })?
    };
    let e = fdm(c, to).enter();
    let save = fdm(c, cur).suspend();
    Ok(leave(c, to, e, save, v, exc))
}

/// What arrived at a switch back: a value, an exception, or Fiber#kill.
fn received(c: &mut Ctx, (v, exc): (Value, bool)) -> RV {
    if !exc { return Ok(v); }
    if v == KILL.get(c) { c.esc = EscKind::Throw; c.esc_tag_v = v; c.esc_val = NIL; return Err(Esc); }
    Err(raise_exc(c, v))
}

pub(crate) fn fiber_main(c: &mut Ctx, args: Value, exc: bool) -> ! {
    reap(c);
    c.redef = crate::rt::redef_word();
    let f = CUR.get(c);
    let mut top = Frame::empty(c.bottom());
    c.frame = &mut top.h;
    // the arguments and the Proc in slots of this fiber's value stack (above the top frame's self / env), for as long
    // as the fiber lives: this function does not return
    let Some(st) = crate::stack::stage_low(c, 4) else { panic!("fiber_main: no value stack") };
    st[2].set(args);
    st[3].set(fd(c, f).proc_);
    let thread = f == THREAD_ROOT.get(c);
    let r = if exc { received(c, (args, true)) } else {
        let tb = if thread && trace_mask() & EV_THREAD_BEGIN != 0 { crate::builtins::tracepoint::trace_thread(c, EV_THREAD_BEGIN) } else { Ok(()) };
        // read after trace_thread (a GC point), right before the call stages them
        tb.and_then(|_| {
            let args = st[2].get();
            let kw = is_array(args) && crate::heap::obj_flags(args) & crate::object::FL_KWHASH != 0;
            let argv: Vec<Value> = if is_array(args) { c.ary(args).to_vec() } else { vec![args] };
            call_proc_kw(c, st[3].get(), &argv, std::ptr::null(), kw)
        })
    };
    // a thread's scheduler is closed at its end, before thread_end (thread_start_func_2); its error wins
    let r = if thread && crate::builtins::thread::schedulers_set() { thread_scheduler_end(c, r) } else { r };
    let r = if thread && trace_mask() & EV_THREAD_END != 0 { crate::builtins::tracepoint::trace_thread(c, EV_THREAD_END).and(r) } else { r };
    let kill = KILL.get(c);
    let (v, failed) = match r {
        Ok(v) => (v, false),
        Err(_) if c.esc == EscKind::Throw && c.esc_tag_v == kill => (NIL, false),
        Err(_) if c.esc == EscKind::Raise => (c.esc_val, true),
        Err(_) => { let k = c.vm().c_local_jump_error.get(); (make_exception_rb(c, k, "break from proc-closure"), true) }
    };
    c.esc = EscKind::None;
    c.frame = std::ptr::null_mut();
    // feature precise: this fiber again from its root (the `f` above may have moved while the fiber ran)
    let f = if crate::gc::PRECISE { CUR.get(c) } else { f };
    let root = THREAD_ROOT.get(c);
    let d = fdm(c, f);
    d.done = true;
    if f == root { d.xfer = v; d.exc = failed; }   // a green thread's result (take_result)
    let to = return_fiber(c, f);
    ZOMBIE.set(c, f);
    HAS_ZOMBIE.store(true, Relaxed);
    let _ = switch_to(c, f, to, v, failed);
    unreachable!("a finished fiber was switched to");
}

#[inline(never)]
fn thread_scheduler_end(c: &mut Ctx, r: RV) -> RV {
    if crate::builtins::thread::thread_scheduler(c) == NIL { return r; }
    // r and the escape state parked across the scheduler's close (Ruby code); its error wins
    let (r, t) = crate::vm::after_cleanup(c, r, false, |c, _| { c.esc = EscKind::None; crate::builtins::thread::scheduler_finalize(c) });
    t?;
    r
}

/// Where control goes when `cur` ends (CRuby return_fiber(true); fiber_yield does the other case).
fn return_fiber(c: &mut Ctx, cur: Value) -> Value {
    let prev = fd(c, cur).prev;
    if prev != NIL {
        fdm(c, cur).prev = NIL;
        fdm(c, prev).resuming = NIL;
        return prev;
    }
    let root = THREAD_ROOT.get(c);
    if cur == root { return SCHED.get(c); }   // a green thread's root fiber ended
    let mut f = root;
    while fd(c, f).resuming != NIL { f = fd(c, f).resuming; }
    f
}

fn owner_of(c: &Ctx, f: Value) -> Value { let d = fd(c, f); if d.main { MAIN_ROOT.get(c) } else { d.owner } }
/// The root fiber of the thread `f` belongs to.
pub fn thread_root_of(c: &Ctx, f: Value) -> Value { owner_of(c, f) }
/// The root fiber of the running thread.
pub fn current_thread_root(c: &Ctx) -> Value { THREAD_ROOT.get(c) }

fn fiber_err<T>(c: &mut Ctx, msg: &str) -> Result<T, Esc> { let k = c.vm().c_fiber_error.get(); err(c, k, msg) }

/// The Value passed in by a resume with several arguments, or the first one of a fiber not started (the block's
/// arguments Array): `a` goes to slots first, which are roots through the Array allocation (the fast path of a started
/// fiber with 0 / 1 argument makes none).
fn resume_value(c: &mut Ctx, a: &[Value], started: bool) -> Value {
    let kw = !started && kw_arg(c, a).is_some();
    c.park_low(a.len(), |c, q| {
        for (i, &x) in a.iter().enumerate() { q.set(i, x); }
        let r = c.ary_from_slots(q.slots(a.len()));
        if kw { crate::heap::obj_set_flags(r, crate::object::FL_KWHASH); }
        r
    })
}

/// Resume f passing `v`, or the arguments `a` when v is UNDEF.
fn resume_kw(c: &mut Ctx, f: Value, v: Value, a: &[Value], exc: bool) -> RV {
    let cur = CUR.get(c);
    let across = owner_of(c, f) != THREAD_ROOT.get(c);
    let d = fdm(c, f);
    let started = d.started;
    let e = if exc && !d.started { "cannot raise exception on unborn fiber" }
        else if d.done { "attempt to resume a terminated fiber" }
        else if f == cur { "attempt to resume the current fiber" }
        else if d.prev != NIL { "attempt to resume a resumed fiber (double resume)" }
        else if d.resuming != NIL { "attempt to resume a resuming fiber" }
        else if d.started && !d.yielding { "attempt to resume a transferring fiber" }
        else if across { "fiber called across threads" }
        else { "" };
    if !e.is_empty() { return fiber_err(c, e); }
    let d = if started && (v != UNDEF || a.len() <= 1) { d } else {
        // the two fibers and the value parked: the argument Array and the new stack are allocated
        return c.park(3, |c, q| {
            q.set(0, f); q.set(1, cur);
            let v2 = if v != UNDEF { v } else { resume_value(c, a, started) };
            q.set(2, v2);
            if !started { start(c, q.get(0))?; }
            resume_started(c, q.get(1), q.get(0), q.get(2), exc)
        });
    };
    let v = if v != UNDEF { v } else { a.first().copied().unwrap_or(NIL) };
    d.prev = cur; d.yielding = false;
    let e = d.enter();
    let d = fdm(c, cur);
    d.resuming = f;
    let save = d.suspend();
    let r = leave(c, f, e, save, v, exc);
    received(c, r)
}

fn resume_started(c: &mut Ctx, cur: Value, f: Value, v: Value, exc: bool) -> RV {
    let d = fdm(c, f);
    d.prev = cur; d.yielding = false;
    let e = d.enter();
    let d = fdm(c, cur);
    d.resuming = f;
    let save = d.suspend();
    let r = leave(c, f, e, save, v, exc);
    received(c, r)
}

/// Switch into fiber f passing v; returns what it yields/returns.
pub fn resume(c: &mut Ctx, f: Value, v: Value) -> RV { resume_kw(c, f, v, &[], false) }

fn transfer_kw(c: &mut Ctx, f: Value, v: Value, exc: bool) -> RV {
    let d = fd(c, f);
    if d.resuming != NIL { return fiber_err(c, "attempt to transfer to a resuming fiber"); }
    if d.yielding { return fiber_err(c, "attempt to transfer to a yielding fiber"); }
    let cur = CUR.get(c);
    if f == cur { return received(c, (v, exc)); }
    if owner_of(c, f) != THREAD_ROOT.get(c) { return fiber_err(c, "fiber called across threads"); }
    if fd(c, f).done { return fiber_err(c, "dead fiber called"); }
    let r = switch_to(c, cur, f, v, exc)?;
    received(c, r)
}

/// Fiber.yield from the current fiber.
pub fn fiber_yield(c: &mut Ctx, v: Value) -> RV {
    let cur = CUR.get(c);
    let d = fdm(c, cur);
    let prev = d.prev;
    if prev == NIL { return fiber_err(c, "attempt to yield on a not resumed fiber"); }
    d.prev = NIL; d.yielding = true;
    let save = d.suspend();
    let d = fdm(c, prev);
    d.resuming = NIL;
    let e = d.enter();
    let r = leave(c, prev, e, save, v, false);
    received(c, r)
}

// ---- green threads (builtins/thread.rs): a thread is a fiber chain entered from the scheduler ----

pub fn new_thread_fiber(c: &mut Ctx, proc_: Value, args: Value, storage: Value) -> Value {
    // the arguments and storage in the body before the allocation (a collection there visits it)
    let k = c.vm().c_fiber.get();
    let mut d = FiberData::new(proc_);
    d.xfer = args; d.storage = storage; d.blocking = true;
    let f = c.alloc(k, Body::Data(Box::new(d)));
    fdm(c, f).owner = f;
    f
}
pub fn is_done(c: &Ctx, f: Value) -> bool { fd(c, f).done }
pub fn take_result(c: &mut Ctx, f: Value) -> (bool, Value) {
    let d = fdm(c, f);
    (std::mem::take(&mut d.exc), std::mem::replace(&mut d.xfer, NIL))
}
pub fn last_switched_out(c: &Ctx) -> Value { LAST_OUT.get(c) }
/// A thread that never ran: its fiber will not either.
pub fn discard(c: &mut Ctx, f: Value) { let d = fdm(c, f); if !d.started { d.done = true; } }
/// Run a thread (root fiber `root`, resuming at `inner`) until it suspends or ends.
pub fn thread_switch_in(c: &mut Ctx, root: Value, inner: Value) -> Result<(), Esc> {
    let cur = CUR.get(c);
    let (sched, troot) = (SCHED.get(c), THREAD_ROOT.get(c));
    SCHED.set(c, cur);
    THREAD_ROOT.set(c, root);
    let args = if fd(c, inner).started { NIL } else { std::mem::replace(&mut fdm(c, inner).xfer, NIL) };
    // the outer scheduler / root in slots across the switch (feature precise: a moving collection updates them;
    // elsewhere the machine-stack scan sees the locals)
    let (r, sched, troot) = if crate::gc::PRECISE {
        c.park_low(2, |c, q| { q.set(0, sched); q.set(1, troot); let r = switch_to(c, cur, inner, args, false); (r, q.get(0), q.get(1)) })
    } else { (switch_to(c, cur, inner, args, false), sched, troot) };
    SCHED.set(c, sched);
    THREAD_ROOT.set(c, troot);
    r.map(|_| ())
}
/// Suspend the running thread (whatever fiber it is in) back to the scheduler.
pub fn thread_switch_out(c: &mut Ctx) {
    let cur = CUR.get(c);
    LAST_OUT.set(c, cur);
    let to = SCHED.get(c);
    let _ = switch_to(c, cur, to, NIL, false);
}

// ---- Fiber methods --------------------------------------------------------------------------

fn args_value(c: &mut Ctx, a: &[Value]) -> Value { match a.len() { 0 => NIL, 1 => a[0], _ => c.ary_new_from(a) } }
/// A fiber's first run gets its block's arguments as an Array.
fn pass_args(c: &mut Ctx, f: Value, a: &[Value]) -> Value { if fd(c, f).started { args_value(c, a) } else { start_args(c, a) } }
/// The block arguments of a fiber's (or thread's) start; FL_KWHASH on the Array: the last is keywords.
pub fn start_args(c: &mut Ctx, a: &[Value]) -> Value {
    // asked before the allocation: a's Values may be stale after it
    let kw = kw_arg(c, a).is_some();
    let r = c.ary_new_from(a);
    if kw { crate::heap::obj_set_flags(r, crate::object::FL_KWHASH); }
    r
}

/// Fiber.new (builtins/fiber_methods.rs): storage is nil or a Hash already copied.
pub fn new_user_fiber(c: &mut Ctx, klass: Value, proc_: Value, blocking: bool, storage: Value) -> Value {
    new_fiber_with(c, klass, proc_, blocking, storage)
}
pub fn current(c: &Ctx) -> Value { CUR.get(c) }
pub fn storage(c: &Ctx, f: Value) -> Value { fd(c, f).storage }
pub fn set_storage(c: &mut Ctx, f: Value, h: Value) { fdm(c, f).storage = h; }
pub fn is_blocking(c: &Ctx, f: Value) -> bool { fd(c, f).blocking }
pub fn set_blocking(c: &mut Ctx, f: Value, b: bool) { fdm(c, f).blocking = b; }
/// The fiber's proc (NIL for a thread's root fiber, whose inspect shows no location).
pub fn first_proc(c: &Ctx, f: Value) -> Value { let d = fd(c, f); if d.main || d.owner == f { NIL } else { d.proc_ } }
/// CRuby's fiber_status_name, plus whether it resumed another fiber.
pub fn status(c: &Ctx, f: Value) -> (&'static str, bool) {
    let d = fd(c, f);
    let s = if d.done { "terminated" } else if !d.started { "created" } else if d.running { "resumed" } else { "suspended" };
    (s, d.resuming != NIL)
}
/// A thread's root fiber (Thread#[] of those lives in the Thread).
pub fn is_root(c: &Ctx, f: Value) -> bool { let d = fd(c, f); d.main || d.owner == f }
/// Thread#[] storage of a non-root fiber, made on first use.
pub fn locals(c: &mut Ctx, f: Value) -> Value {
    let l = fd(c, f).locals;
    if l != NIL { return l; }
    // f parked: the Hash allocation may move it
    c.park_low(1, |c, p| {
        p.set(0, f);
        let h = c.hash_new();
        fdm(c, p.get(0)).locals = h;
        h
    })
}
/// The main thread's running fiber while a green thread runs (the scheduler's), else the current one.
pub fn main_thread_fiber(c: &Ctx) -> Value { if THREAD_ROOT.get(c) == MAIN_ROOT.get(c) { CUR.get(c) } else { SCHED.get(c) } }
// the arguments go to resume_value's slots before anything allocates; no GC point between a.vals and there
crate::cfa!(f_resume, |c, a, _b| { let av = a.vals(c); resume_kw(c, a.recv().v(c), UNDEF, &av, false) });
// the fiber read from its slot after the arguments' Array is made
crate::cfa!(f_transfer, |c, a, _b| { let v = pass_args(c, a.recv().v(c), &a.vals(c)); transfer_kw(c, a.recv().v(c), v, false) });
crate::cfa!(f_s_yield, |c, a, _b| {
    let v = match a.len() { 0 => NIL, 1 => a.arg(0).v(c), _ => c.ary_from_slots(a.slots()) };
    fiber_yield(c, v)
});
crate::cfa!(f_alive, |c, a, _b| { Ok(Value::bool(!fd(c, a.recv().v(c)).done)) });
crate::cfa!(f_s_current, |c, a, _b| { Ok(CUR.get(c)) });
// Fiber#raise: resume a yielding fiber (transfer to a transferring one) raising there.
crate::cfa!(f_raise, |c, a, _b| {
    let e = crate::builtins::kernel::exception_setup(c, &a.vals(c))?;
    raise_in(c, a.recv().v(c), e)
});
/// CRuby fiber_raise: a fiber that resumed another passes it on to that one.
fn raise_in(c: &mut Ctx, f: Value, e: Value) -> RV {
    if f == CUR.get(c) { return received(c, (e, true)); }
    let d = fd(c, f);
    if d.resuming != NIL { let r = d.resuming; return raise_in(c, r, e); }
    if d.started && !d.done && !d.running && !d.yielding { transfer_kw(c, f, e, true) } else { resume_kw(c, f, e, &[], true) }
}
/// Fiber#backtrace(start = 0, length = nil) / #backtrace_locations: the running fiber's frames ([] for
/// a terminated one; a suspended fiber's frames are not walked: [] too).
fn f_backtrace_any(c: &mut Ctx, slf: Value, a: &[Value], locs: bool) -> RV {
    if slf != CUR.get(c) { return Ok(c.ary_new()); }
    let (start, len) = if a.is_empty() { (0, None) } else {
        let Some(r) = crate::builtins::exception::caller_range(c, a, |c| backtrace_lines_n(c, 0, None).map_or(0, |v| v.len()))? else { return Ok(NIL) };
        r
    };
    let Some(lines) = backtrace_lines_n(c, start, len) else { return Ok(NIL) };
    if locs { return Ok(crate::builtins::exception::locations_from_lines(c, lines)); }
    c.ary_of_new_strs(lines)
}
/// The frames of suspended fiber `f`, read through its own context (None: it has none, e.g. the main root).
pub fn suspended_backtrace(c: &mut Ctx, f: Value, skip: usize, n: Option<usize>) -> Option<Option<Vec<BtLine>>> {
    if f == CUR.get(c) || fd(c, f).running { return None; }
    let mut ctx = fdm(c, f).ctx.take()?;
    let r = backtrace_locs_n(ctx.get(), skip, n);
    fdm(c, f).ctx = Some(ctx);
    Some(r)
}
crate::cfa!(f_backtrace, |c, a, _b| { f_backtrace_any(c, a.recv().v(c), &a.vals(c), false) });
crate::cfa!(f_backtrace_locations, |c, a, _b| { f_backtrace_any(c, a.recv().v(c), &a.vals(c), true) });
// Fiber#kill: unwind the fiber (its ensure clauses run) and let it end.
crate::cfa!(f_kill, |c, a, _b| {
    let d = fdm(c, a.recv().v(c));
    if d.killed { return Ok(FALSE); }
    d.killed = true;
    if d.done { return Ok(a.recv().v(c)); }
    if !d.started { fdm(c, a.recv().v(c)).done = true; return Ok(a.recv().v(c)); }
    if a.recv().v(c) == CUR.get(c) { return received(c, (KILL.get(c), true)); }
    // the fiber parked: its ensure clauses run (and allocate) before it is returned
    crate::args::rooted(c, a.recv().v(c), |c, s| { raise_in(c, s.get(), KILL.get(c))?; Ok(s.get()) })
});

// ---- Enumerator#next / #peek ----------------------------------------------------------------

/// next_ii: hand the packed values to #next, then give yield the value #feed left.
fn enum_feed(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV {
    let v = if a.len() == 1 { let x = a.arg(0).v(c); c.ary_new_from(&[x]) } else { a.with_vals(c, |c, _, args| c.ary_new_from(args)) };
    fiber_yield(c, v)?;
    let e = a.recv_slot().get();   // the data slot: kept current by the collector
    let e = if crate::gc::PRECISE { cur_enum(c, e) } else { e };
    let en = c.data_mut::<REnum>(e).expect("an Enumerator");
    let f = std::mem::replace(&mut en.feed, UNDEF);
    Ok(if f == UNDEF { NIL } else { f })
}
/// next_i: the iteration's result goes into the StopIteration kept for #next.
fn enum_body(c: &mut Ctx, a: crate::args::Args, _b: Blk, _o: Blk) -> RV { a.with_vals(c, |c, e, _args| {
    let blk = Block::cfunc(c, enum_feed, e);
    let r = crate::builtins::enumerator::enum_each_with(c, e, Blk::of(&blk))?;
    // the iteration's result parked while the StopIteration is made
    c.park(1, |c, q| {
        q.set(0, r);
        let k = c.vm().c_stop_iteration.get();
        let ex = make_exception_rb(c, k, "iteration reached an end");
        ivar_set_raw(c, ex, crate::symbol::intern(b"result"), q.get(0));
        let e = if crate::gc::PRECISE { cur_enum(c, e) } else { e };
        c.data_mut::<REnum>(e).expect("an Enumerator").stop = ex;
        Ok(UNDEF)
    })
}) }
/// Feature precise: the Enumerator `e` of the running #next fiber read again from that fiber's Proc (a root): a
/// Rust local holding it is not updated by a moving collection while the fiber is switched out (the default build's
/// machine-stack scan pins it; three downcasts per #next cost enum_next 5.6 %).  `e` itself when the block was
/// called on another fiber.
#[cold]
#[inline(never)]
fn cur_enum(c: &Ctx, e: Value) -> Value {
    let f = CUR.get(c);
    let p = fd(c, f).proc_;
    if !p.is_heap() || !matches!(c.body_of(p), Body::Proc(_)) { return e; }
    let x = c.proc_data(p).blk.data.get();
    if c.data::<REnum>(x).is_some_and(|en| en.fiber == f) { x } else { e }
}

use crate::builtins::enumerator::REnum;
fn renum(c: &Ctx, e: Value) -> &REnum { c.data::<REnum>(e).expect("an Enumerator") }

fn enum_fiber(c: &mut Ctx, e: Value) -> Value {
    // slot 0: the Enumerator, slot 1: the new Fiber (the allocations below may move them)
    c.park_low(2, |c, q| {
        q.set(0, e);
        let blk = Block::cfunc(c, enum_body, e);
        let pk = c.vm().c_proc.get();
        let p = c.alloc(pk, Body::Proc(Box::new(ProcData { blk, is_lambda: false, from_method: NIL })));
        c.proc_data_mut(p).blk.proc_val.set(p);
        let fk = c.vm().c_fiber.get();
        let f = new_fiber(c, fk, p);
        q.set(1, f);
        // a copy of the storage of the fiber that calls next (as Fiber.new)
        let st = storage(c, CUR.get(c));
        if st != NIL { let st = crate::builtins::object::obj_dup(c, st, false, None).unwrap_or(NIL); fdm(c, q.get(1)).storage = st; }
        let f = q.get(1);
        let en = c.data_mut::<REnum>(q.get(0)).expect("an Enumerator");
        en.fiber = f; en.look = UNDEF;
        f
    })
}

/// Fiber-free #next for an `each` of a plain Array or Range: the steps of the builtin loop taken from the cursor
/// `pos`, the Array's length read again at each (as the loop does).  buf == TRUE marks a live cursor: it outlives a
/// later redefinition of #each, as the running Fiber would.  Some(the one value it yields) or Some(Err); None: not
/// such an Enumerator (nothing changed).
pub fn enum_fast_next(c: &mut Ctx, e: Value) -> Option<RV> {
    let en = renum(c, e);
    if en.fiber != NIL || en.stop != NIL { return None; }
    if en.buf != TRUE {
        if en.gen != NIL || en.procs != NIL || en.lz != 0 || en.arith.is_some() || en.mid != crate::symbol::s::each || en.kw { return None; }
        if !is_array(en.args) || c.ary_len(en.args) != 0 || !fast_each_recv(c, en.recv) { return None; }
        let m = c.data_mut::<REnum>(e).expect("an Enumerator");
        m.buf = TRUE; m.pos = 0;
    } else if en.pos > 0 {
        // the value #feed left is taken when the iteration resumes (next_ii)
        c.data_mut::<REnum>(e).expect("an Enumerator").feed = UNDEF;
    }
    let en = renum(c, e);
    let (r, pos) = (en.recv, en.pos);
    // Ok(the value) / Err(an Integer still to make): pos moves before any allocation, so `e` is not read after one
    let v = if is_array(r) {
        if pos < c.ary_len(r) { Some(Ok(c.ary_get(r, pos))) } else { None }
    } else {
        let (b, l, x) = c.range_parts(r);
        let i = b.as_fix() + pos as i64;
        if l.is_fixnum() { let l = l.as_fix(); if i < l || (!x && i == l) { Some(Ok(Value::fix(i))) } else { None } } else { Some(Err(i)) }
    };
    match v {
        Some(v) => {
            c.data_mut::<REnum>(e).expect("an Enumerator").pos = pos + 1;
            Some(Ok(match v { Ok(v) => v, Err(i) => c.int_from_i64(i) }))
        }
        None => Some(enum_stop(c, e)),
    }
}
/// A receiver whose builtin `each` the cursor can run: an Array, or a Range of a Fixnum begin up to a Fixnum, nil or Float::INFINITY.
fn fast_each_recv(c: &Ctx, r: Value) -> bool {
    use crate::rt::{redef, R_ARY_EACH, R_RANGE_EACH, R_INT_SUCC, R_INT_CMP, R_FLO_CMP};
    let vmr = c.vm();
    if is_array(r) { return obj_klass(r) == vmr.c_array.get() && !redef(R_ARY_EACH); }
    if !is_range(r) || obj_klass(r) != vmr.c_range.get() || redef(R_RANGE_EACH) { return false; }
    let (b, e, _) = c.range_parts(r);
    b.is_fixnum() && (e.is_fixnum() || e == NIL
        || (crate::heap::is_float(e) && crate::heap::float_val(e) == f64::INFINITY && !redef(R_INT_SUCC | R_INT_CMP | R_FLO_CMP)))
}
/// The end of a cursor iteration: the StopIteration (result: the receiver, what `each` returns) kept for #next.
#[cold]
#[inline(never)]
fn enum_stop(c: &mut Ctx, e: Value) -> RV {
    // slot 0: the Enumerator, 1: the exception
    c.park(2, |c, q| {
        q.set(0, e);
        let k = c.vm().c_stop_iteration.get();
        let ex = make_exception_rb(c, k, "iteration reached an end");
        q.set(1, ex);
        let rv = renum(c, q.get(0)).recv;
        ivar_set_raw(c, q.get(1), crate::symbol::intern(b"result"), rv);
        let (ex, e) = (q.get(1), q.get(0));
        let en = c.data_mut::<REnum>(e).expect("an Enumerator");
        en.stop = ex; en.buf = NIL; en.look = UNDEF; en.feed = UNDEF;
        Err(raise_exc(c, ex))
    })
}

/// get_next_values: the next yielded values (an Array); a fiber ended by an exception starts over.
pub fn enum_next_values(c: &mut Ctx, e: Value) -> RV {
    // slot 0: the Enumerator, then the value to pack
    c.park(1, |c, p| {
        p.set(0, e);
        if let Some(r) = enum_fast_next(c, p.get(0)) {
            p.set(0, r?);
            return Ok(c.ary_new_from(&[p.get(0)]));
        }
        enum_next_values_fiber(c, p.get(0))
    })
}
/// enum_next_values by the Fiber.
pub fn enum_next_values_fiber(c: &mut Ctx, e: Value) -> RV {
    // slot 0: the Enumerator; 1 - 3: what is kept across the allocations and the resume
    c.park(4, |c, p| {
        p.set(0, e);
        let stop = renum(c, e).stop;
        if stop != NIL {
            p.set(1, stop);
            p.set(2, ivar_get(c, stop, crate::symbol::intern(b"result")));
            let m = ivar_get(c, stop, crate::symbol::s::mesg);
            let m = if is_string(m) { c.str_copy(m) } else { m };
            p.set(3, m);
            let k = c.vm().c_stop_iteration.get();
            let ex = crate::vm::new_object(c, k);
            p.set(3, { let m = p.get(3); ivar_set_raw(c, ex, crate::symbol::s::mesg, m); ex });
            ivar_set_raw(c, p.get(3), crate::symbol::s::cause, p.get(1));
            ivar_set_raw(c, p.get(3), crate::symbol::intern(b"result"), p.get(2));
            return Err(raise_exc(c, p.get(3)));
        }
        let f = renum(c, e).fiber;
        let f = if f == NIL || fd(c, f).done { enum_fiber(c, p.get(0)) } else { f };
        let v = resume(c, f, NIL)?;
        p.set(1, v);
        let stop = renum(c, p.get(0)).stop;
        if stop != NIL {
            let en = c.data_mut::<REnum>(p.get(0)).expect("an Enumerator");
            en.fiber = NIL; en.look = UNDEF; en.feed = UNDEF;
            return Err(raise_exc(c, stop));
        }
        Ok(p.get(1))
    })
}
/// Enumerator `e` is between #next calls (CRuby's e->fib, cleared when the iteration ended).
pub fn enum_fiber_live(c: &Ctx, e: Value) -> bool { let en = renum(c, e); (en.fiber != NIL && !fd(c, en.fiber).done) || en.buf == TRUE }

pub fn init(c: &mut Ctx) {
    let vmr = c.vm();
    let k = define_class(c, "Fiber", vmr.c_object.get());
    class_set_alloc(c, k, AllocKind::None);
    vmr.c_fiber.set(k);
    define_singleton_cfunc(c, k, "yield", f_s_yield, -1);
    define_singleton_cfunc(c, k, "current", f_s_current, 0);
    define_cfunc(c, k, "resume", f_resume, -1);
    define_cfunc(c, k, "transfer", f_transfer, -1);
    define_cfunc(c, k, "raise", f_raise, -1);
    define_cfunc(c, k, "kill", f_kill, 0);
    define_cfunc(c, k, "alive?", f_alive, 0);
    define_cfunc(c, k, "backtrace", f_backtrace, -1);
    define_cfunc(c, k, "backtrace_locations", f_backtrace_locations, -1);
    let mut d = FiberData::new(NIL);
    d.main = true; d.started = true; d.running = true; d.blocking = true;
    let root = c.alloc(k, Body::Data(Box::new(d)));
    MAIN_ROOT.set_vm(vmr, root);
    THREAD_ROOT.set_vm(vmr, root);
    CUR.set_vm(vmr, root);
    let tag = c.alloc(vmr.c_array.get(), Body::Array(crate::avec::AVec::new()));
    KILL.set_vm(vmr, tag);
}
