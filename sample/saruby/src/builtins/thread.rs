// Green threads: each Thread is a fiber chain switched by the main thread's scheduler at
// blocking points (join, Queue, Mutex, ConditionVariable, sleep, pipe reads, Thread.pass), and
// preempted at check points after its time slice (the timer thread below, docs/io_design.md).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).
#![forbid(unsafe_code)]
#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_str::*;
use crate::heap::{is_frozen, Global};
use crate::array::*;
use crate::builtins::kernel::*;
use crate::builtins::numeric_methods::num_to_long;
use crate::hash::*;
use crate::string::*;
use crate::symbol::intern;
use crate::args::Rooted;
use crate::cfa;
use crate::value::*;
use crate::vm::*;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::{Relaxed, SeqCst}};
use std::time::{Duration, Instant};
use crate::builtins::blop::{self, Id, Op, Res};
use crate::builtins::sys::{self, PollFd};

pub struct RThread {
    fiber: Value, inner: Value, started: bool, dead: bool, value: Value, exc: Value, locals: Value, tvars: Value, name: Value,
    blop: Option<Id>,   // the op it is parked on (None: runnable when switched out)
    waiting: bool, wake: bool,
    pending: Value,   // queued Thread#raise exceptions and KILL (an Array, or nil when empty)
    masks: Value,     // Thread.handle_interrupt stack: Symbol (every exception) or [mod, sym, ...] (nil: empty)
    priority: i32,
    report: Value, abort: bool, loc: String,
    start: Value,   // [proc, args] until the first run makes the fiber (stacks only for threads that run)
    last_status: u64,   // $? (process.rs)
    ractor: Value,   // the Ractor it belongs to (nil: the main one; ractor.rs)
    scheduler: Value,   // Fiber.set_scheduler (nil: none)
    group: Value,   // ThreadGroup (nil: ThreadGroup::Default)
    inited: bool,   // Thread#initialize ran
    aborting: bool,   // being killed (status "aborting")
    nointr: bool,   // re-locking after Mutex#sleep: interrupts wait
    locking: Value,   // the Mutex it waits for (the deadlock report)
    serial: u64,   // creation order (main: 1), the report's mutex owner
}
impl RData for RThread {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { for v in [&mut self.fiber, &mut self.inner, &mut self.value, &mut self.exc, &mut self.locals, &mut self.tvars, &mut self.name, &mut self.pending, &mut self.masks, &mut self.report, &mut self.start, &mut self.ractor, &mut self.scheduler, &mut self.group, &mut self.locking] { m.visit(v); } }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
impl RThread {
    fn blank(locals: Value, tvars: Value) -> RThread {
        RThread { fiber: NIL, inner: NIL, started: false, dead: false, value: NIL, exc: NIL, locals, tvars, name: NIL,
            blop: None, waiting: false, wake: false, pending: NIL, masks: NIL, priority: 0, report: UNDEF, abort: false, loc: String::new(), start: NIL,
            last_status: crate::builtins::process::NO_STATUS, ractor: NIL, scheduler: NIL, group: NIL, inited: false, aborting: false, nointr: false, locking: NIL, serial: 1 }
    }
    /// An interrupt a blocking call would deliver is queued.
    fn interrupted(&self, c: &Ctx) -> bool { self.pending != NIL && self.deliverable(c, true).is_some() }
    /// The scheduler should switch it in: not started, yielded, its op completed, or interrupted.
    fn runnable(&self, c: &Ctx) -> bool { !self.dead && (!self.started || self.blop.is_none_or(|id| blop::is_done(c, id)) || self.interrupted(c)) }
    /// Index of the first queued interrupt the masks let through now (rb_threadptr_pending_interrupt_deque).
    fn deliverable(&self, c: &Ctx, blocking: bool) -> Option<usize> {
        if self.pending == NIL || self.nointr { return None; }
        c.ary(self.pending).iter().position(|&e| match self.timing(c, e) { Timing::Never => false, Timing::OnBlocking => blocking, Timing::Immediate => true })
    }
    /// rb_threadptr_pending_interrupt_check_mask: the innermost mask naming an ancestor of e's class.
    fn timing(&self, c: &Ctx, e: Value) -> Timing {
        if self.masks == NIL { return Timing::Immediate; }
        let anc = crate::vm::ancestors(c, class_of(e));
        for &m in c.ary(self.masks).iter().rev() {
            // a bare symbol does not cover Thread#kill (queued as an Integer, as CRuby's)
            if m.is_sym() { if e != kill_mark() { return Timing::of(m); } continue; }
            let pairs = c.ary(m);
            for &k in anc.iter() { if let Some(p) = pairs.chunks(2).find(|p| p[0] == k) { return Timing::of(p[1]); } }
        }
        Timing::Immediate
    }
}
static LIST: Global = Global::new();      // Array of live non-main threads
static MAIN: Global = Global::new();
static CURRENT: Global = Global::new();
static C_KILL: Global = Global::new();    // internal exception unwinding a killed thread
static C_FATAL: Global = Global::new();   // the unnamed-constant `fatal` exception class
static ABORT_ALL: AtomicBool = AtomicBool::new(false);
static REPORT_ALL: AtomicBool = AtomicBool::new(true);
/// Thread.ignore_deadlock: a deadlock waits (for a signal) instead of raising fatal.
pub static IGNORE_DEADLOCK: AtomicBool = AtomicBool::new(false);
static FORKED: AtomicBool = AtomicBool::new(false);   // a forked child whose main thread was a green thread
#[derive(Clone, Copy, PartialEq)]
enum Timing { Immediate, OnBlocking, Never }
impl Timing {
    fn of(sym: Value) -> Timing { if sym == sym_value("never") { Timing::Never } else if sym == sym_value("on_blocking") { Timing::OnBlocking } else { Timing::Immediate } }
}
/// Thread#kill in the interrupt queue (CRuby's RUBY_FATAL_THREAD_KILLED, INT2FIX(0)).
fn kill_mark() -> Value { Value::fix(0) }
/// The exception unwinding a killed thread (not rescued, not $!).
#[inline]
pub fn is_kill(c: &Ctx, e: Value) -> bool { e.is_heap() && class_of(e) == C_KILL.get(c) }
fn kill_exc(c: &mut Ctx) -> Esc {
    let me = cur(c);
    th_mut(c, me).aborting = true;
    let k = make_exception(c, C_KILL.get(c), "killed");
    raise_exc(c, k)
}

fn th(c: &Ctx, v: Value) -> &RThread { c.data::<RThread>(v).expect("a Thread") }
fn th_mut(c: &mut Ctx, v: Value) -> &mut RThread { c.data_mut::<RThread>(v).expect("a Thread") }
fn thr(c: &mut Ctx, v: Value) -> Result<(), Esc> { if c.data::<RThread>(v).is_some() { Ok(()) } else { type_err(c, "wrong argument type (expected Thread)") } }
fn cur(c: &Ctx) -> Value { CURRENT.get(c) }
/// Thread.current
pub fn current_thread(c: &Ctx) -> Value { cur(c) }
/// The creation serial of the current thread (a stable identity: the Thread object may move).
pub fn current_serial(c: &Ctx) -> u64 { th(c, cur(c)).serial }
/// The Ractor of the current thread (nil: the main Ractor).
pub fn current_ractor(c: &Ctx) -> Value { th(c, cur(c)).ractor }
/// (started, parked, dead) of a thread, for Ractor#inspect.
pub fn thread_state(c: &Ctx, t: Value) -> (bool, bool, bool) { let r = th(c, t); (r.started, r.waiting, r.dead) }
pub fn last_status(c: &Ctx) -> u64 { c.data::<RThread>(cur(c)).map_or(crate::builtins::process::NO_STATUS, |r| r.last_status) }
pub fn set_last_status(c: &mut Ctx, w: u64) { let t = cur(c); if let Some(r) = c.data_mut::<RThread>(t) { r.last_status = w; } }
#[inline]
pub fn is_main(c: &Ctx) -> bool { CURRENT.get(c) == MAIN.get(c) }
pub fn main_thread(c: &Ctx) -> Value { MAIN.get(c) }
/// Other threads exist (or we are inside one), or some thread has a Fiber scheduler: blocking calls
/// must go through the scheduler.  One load: COOP counts the live non-main threads and the threads
/// with a Fiber scheduler (not #[inline]: the static then stays local, no GOT load).
pub fn active(_c: &Ctx) -> bool { COOP.load(Relaxed) != 0 }
static COOP: AtomicUsize = AtomicUsize::new(0);
static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(2);
// the locals Hash parked while the thread-variable Hash is made (a body is a root only during its own alloc)
fn new_thread(c: &mut Ctx, klass: Value) -> RV {
    // both Hashes in slots, read when the body is built (the allocation may collect first)
    c.park(2, |c, p| {
        p.set(0, c.hash_new());
        p.set(1, c.hash_new());
        Ok(c.alloc_with(klass, || Body::Data(Box::new(RThread::blank(p.get(0), p.get(1))))))
    })
}
fn list_remove(c: &mut Ctx, t: Value) {
    let q = std::mem::replace(&mut th_mut(c, t).pending, NIL);
    if q != NIL { let n = c.ary_len(q); QUEUED.fetch_sub(n, Relaxed); }
    let l = LIST.get(c);
    let n = c.ary_len(l);
    c.ary_mut(l).retain(|&x| x != t);
    COOP.fetch_sub(n - c.ary_len(l), Relaxed);
    if c.ary_len(l) == 0 { timer_run(false); }
}

/// Deliver t's first interrupt the masks let through (`blocking`: at a blocking call, where
/// :on_blocking ones go too).
#[inline]
fn check_interrupt_at(c: &mut Ctx, t: Value, blocking: bool) -> Result<(), Esc> {
    if th(c, t).pending == NIL { return Ok(()); }
    deliver_interrupt(c, t, blocking)
}
#[inline(never)]
fn deliver_interrupt(c: &mut Ctx, t: Value, blocking: bool) -> Result<(), Esc> {
    let r = th(c, t);
    let Some(i) = r.deliverable(c, blocking) else { return Ok(()) };
    let q = r.pending;
    let e = c.ary_mut(q).remove(i);
    QUEUED.fetch_sub(1, Relaxed);
    if c.ary_len(q) == 0 { th_mut(c, t).pending = NIL; }
    if e == kill_mark() { return Err(kill_exc(c)); }
    // the target makes its own with #exception (rb_threadptr_execute_interrupts)
    // e is off the queue now: parked while #exception runs
    c.park(1, |c, p| {
        p.set(0, e);
        let x = if respond_to(c, p.get(0), intern(b"exception"), true) { let x = funcall(c, p.get(0), intern(b"exception"), &[], std::ptr::null())?; if is_exception(c, x) { x } else { p.get(0) } } else { p.get(0) };
        Err(raise_exc(c, x))
    })
}
fn check_interrupt(c: &mut Ctx, t: Value) -> Result<(), Esc> { check_interrupt_at(c, t, true) }
/// Interrupts queued in all threads: lets a blocking IO call skip the queue test.
static QUEUED: AtomicUsize = AtomicUsize::new(0);
/// puts / print / IO#write are blocking calls: :on_blocking interrupts are delivered before the write.
#[inline(always)]
pub fn blocking_point(c: &mut Ctx) -> Result<(), Esc> {
    if QUEUED.load(Relaxed) != 0 { return blocking_point_slow(c); }
    Ok(())
}
#[cold]
#[inline(never)]
fn blocking_point_slow(c: &mut Ctx) -> Result<(), Esc> { let me = cur(c); check_interrupt_at(c, me, true) }
/// Queue an interrupt for t (rb_threadptr_pending_interrupt_enque) and wake it if it may take it.
fn enqueue_interrupt(c: &mut Ctx, t: Value, e: Value) {
    // the thread and the interrupt are parked while the queue is made or grown
    c.park_low(2, |c, p| {
        p.set(0, t); p.set(1, e);
        let q = th(c, p.get(0)).pending;
        if q == NIL { let q = c.ary_new_from(&[p.get(1)]); let t = p.get(0); th_mut(c, t).pending = q; } else { c.ary_push(q, p.get(1)); }
        QUEUED.fetch_add(1, Relaxed);
        let t = p.get(0);
        if th(c, t).interrupted(c) { kick(c, t); }
    })
}
/// Make a parked thread runnable (an interrupt or a wakeup was posted for it).
fn kick(c: &mut Ctx, t: Value) { if let Some(id) = th(c, t).blop { blop::interrupt(c, id, blop::ECANCELED); } }
/// A thread's root fiber returned: record value / exception.
fn finish_thread(c: &mut Ctx, t: Value) -> Result<(), Esc> {
    // slots: 0 the thread, 1 its result (everything below allocates or runs Ruby code)
    c.park(2, |c, p| {
        p.set(0, t);
        let f = th(c, p.get(0)).fiber;
        let (is_err, v) = crate::fiber::take_result(c, f);
        p.set(1, v);
        th_mut(c, p.get(0)).dead = true;
        list_remove(c, p.get(0));
        release_locks(c, p.get(0))?; wake_all_on(c, p.get(0), 0)?;
        if FORKED.load(Relaxed) && p.get(0) == MAIN.get(c) { forked_main_exit(c, is_err, p.get(1)); }
        if !is_err { let v = p.get(1); th_mut(c, p.get(0)).value = v; return Ok(()); }
        if is_kind_of(c, p.get(1), C_KILL.get(c)) { return Ok(()); }
        if is_kind_of(c, p.get(1), c.vm().c_system_exit.get()) { let v = p.get(1); th_mut(c, p.get(0)).exc = v; return Err(raise_exc(c, v)); }
        let v = p.get(1);
        let r = th_mut(c, p.get(0));
        r.exc = v;
        let report = if r.report == UNDEF { REPORT_ALL.load(Relaxed) } else { r.report.truthy() };
        if report {
            let head = format!("{} terminated with exception (report_on_exception is true):\n", inspect_thread(c, p.get(0), "run"));
            let msg = crate::builtins::exception::full_message(c, p.get(1)).unwrap_or_default();
            // rb_threadptr_error_print writes to $stderr
            if stderr_write(c, format!("{}{}", head, msg).as_bytes()).is_err() { c.esc = EscKind::None; }
        }
        if th(c, p.get(0)).abort || ABORT_ALL.load(Relaxed) { return Err(raise_exc(c, p.get(1))); }
        Ok(())
    })
}
/// A child forked from a green thread ends when that thread does (it is the child's main thread).
fn forked_main_exit(c: &mut Ctx, is_err: bool, v: Value) -> ! {
    let r = if !is_err || is_kind_of(c, v, C_KILL.get(c)) { Ok(NIL) } else { Err(raise_exc(c, v)) };
    crate::builtins::process::child_exit(c, r)
}
/// Give every runnable thread one turn; true when any ran.
fn run_pass(c: &mut Ctx) -> Result<bool, Esc> {
    if !c.ary(LIST.get(c)).iter().any(|&t| th(c, t).runnable(c)) { return Ok(false); }
    // a thread killed during the pass leaves LIST: the parked snapshot keeps it alive; a thread's start Array
    // parked while its fiber is made; t re-read from the snapshot after each switch
    c.park(2, |c, q| {
        // the snapshot is filled from LIST itself: a Vec of threads would not move with them
        q.set(0, c.ary_new());
        let mut j = 0;
        while j < c.ary_len(LIST.get(c)) {
            let t = c.ary_get(LIST.get(c), j);
            j += 1;
            if th(c, t).runnable(c) { c.ary_push(q.get(0), t); }
        }
        let mut i = 0;
        while let Some(&t) = c.ary(q.get(0)).get(i) {
            i += 1;
            if th(c, t).dead { continue; }   // runnable at the snapshot, and an op does not un-complete
            let r = th_mut(c, t);
            r.started = true;
            if r.fiber == NIL {
                q.set(1, std::mem::replace(&mut r.start, NIL));
                let st = q.get(1);
                let (p, args, storage) = (c.ary_get(st, 0), c.ary_get(st, 1), c.ary_get(st, 2));
                let f = crate::fiber::new_thread_fiber(c, p, args, storage);
                let t = c.ary_get(q.get(0), i - 1);
                let r = th_mut(c, t);
                r.fiber = f; r.inner = f;
                q.set(1, NIL);
            }
            let t = c.ary_get(q.get(0), i - 1);
            let r = th(c, t);
            let (f, inner) = (r.fiber, r.inner);
            CURRENT.set(c, t);
            slice_start();
            let r = crate::fiber::thread_switch_in(c, f, inner);
            CURRENT.set(c, MAIN.get(c));
            r?;
            let t = c.ary_get(q.get(0), i - 1);
            let f = th(c, t).fiber;
            if crate::fiber::is_done(c, f) { finish_thread(c, t)?; } else { let o = crate::fiber::last_switched_out(c); th_mut(c, t).inner = o; }
        }
        Ok(true)
    })
}
/// Duration of a Ruby time interval (huge / NaN values mean "practically forever").
fn secs(f: f64) -> Duration { Duration::from_secs_f64(if f.is_finite() { f.clamp(0.0, 1e9) } else if f == f64::NEG_INFINITY { 0.0 } else { 1e9 }) }

/// The one suspension point (koruby's korb_blop_wait): park the current green thread until `op`
/// completes, its deadline passes (Err(ETIMEDOUT)) or the thread is interrupted (Err(ECANCELED)).
/// The op comes back with its result; a pending Thread#raise / #kill is delivered on return
/// (a completion that raced it is dropped, as in CRuby).
pub fn wait(c: &mut Ctx, op: Op, deadline: Option<Instant>, deadlockable: bool) -> Result<(Option<Op>, Res), Esc> {
    run_unblocks(c)?;
    let me = cur(c);
    check_interrupt(c, me)?;
    let id = blop::submit(c, op, deadline, deadlockable);
    let r = park(c, id);
    // this thread again from its root (`me` may have moved while it was switched out)
    let me = cur(c);
    let out = blop::take(c, id);
    // a notify_one this thread got but will not act on goes to the next waiter
    if r.is_err() || th(c, me).interrupted(c) { if let (Some(Op::Wake(k)), Ok(_)) = &out { pass_on(c, *k); } }
    r?;
    check_interrupt(c, me)?;
    Ok(out)
}
/// The current thread is read again from CURRENT after every switch (a moving collection may have moved it).
fn park(c: &mut Ctx, id: Id) -> Result<(), Esc> {
    if !is_main(c) {
        while !blop::is_done(c, id) && !{ let me = cur(c); th(c, me).interrupted(c) } {
            let me = cur(c);
            let r = th_mut(c, me);
            r.blop = Some(id); r.waiting = true;
            crate::fiber::thread_switch_out(c);
            let me = cur(c);
            let r = th_mut(c, me);
            r.blop = None; r.waiting = false;
        }
        return Ok(());
    }
    let me = cur(c);
    th_mut(c, me).waiting = true;
    let r = schedule(c, id);
    let me = cur(c);
    th_mut(c, me).waiting = false;
    r
}
/// The main thread's loop while it waits on `id`: trap handlers, the runnable threads, and the
/// engine's pump (the only place the interpreter sleeps) when nobody can run.
fn schedule(c: &mut Ctx, id: Id) -> Result<(), Esc> {
    loop {
        // the current thread is read from its root at each test: unblock hooks and trap handlers run Ruby code
        run_unblocks(c)?;
        if blop::is_done(c, id) || th(c, cur(c)).interrupted(c) { return Ok(()); }
        if crate::builtins::process::signals_pending() {
            crate::builtins::process::run_pending_signals(c)?;
            if blop::is_done(c, id) || th(c, cur(c)).interrupted(c) { return Ok(()); }
        }
        if run_pass(c)? { blop::pump(c, false); continue; }
        if !blop::can_finish_alone(c) && !IGNORE_DEADLOCK.load(Relaxed) { let m = deadlock_message(c, id); return err(c, C_FATAL.get(c), m); }
        // idle: no time slice to measure
        timer_run(false);
        blop::pump(c, true);
        timer_run(c.ary_len(LIST.get(c)) > 0);
    }
}
/// rb_check_deadlock's message with debug_deadlock_check's dump. Addresses are of the Thread
/// objects (no rb_thread_t; green threads have no native thread of their own).
#[cold]
fn deadlock_message(c: &mut Ctx, main_op: Id) -> String {
    // the threads in a parked Array, re-read by index after each backtrace (an allocation)
    c.park_low(1, |c, q| {
        let l = c.ary_new_from(&[MAIN.get(c)]);
        q.set(0, l);
        let mut i = 0;
        while let Some(&t) = c.ary(LIST.get(c)).get(i) { i += 1; if !th(c, t).dead && th(c, t).ractor == NIL { c.ary_push(q.get(0), t); } }
        deadlock_message_of(c, main_op, &q)
    })
}
fn deadlock_message_of(c: &mut Ctx, main_op: Id, q: &crate::gc::Park<'_>) -> String {
    let n = c.ary_len(q.get(0));
    let mut m = format!("No live threads left. Deadlock?\n{} threads, {} sleeps current:0x{:016x} main thread:0x{:016x}\n", n, n, cur(c).raw(), MAIN.get(c).raw());
    for ti in 0..n {
        let t = c.ary_get(q.get(0), ti);
        let ts = c.ary(q.get(0));
        m.push_str(&format!("* {}\n   rb_thread_t:0x{:016x} native:0x{:016x} int:0", inspect_thread(c, t, "sleep_forever"), t.raw(), t.raw()));
        let lm = th(c, t).locking;
        if lm != NIL {
            let o = lk(c, lm).owner;
            let owner = ts.iter().copied().find(|&u| o != NIL && crate::fiber::thread_root_of(c, o) == thread_root(c, u)).map_or(0, |u| th(c, u).serial);
            let waiting = ts.iter().filter(|&&u| th(c, u).locking == lm).count();
            m.push_str(&format!(" mutex:{} cond:{}", owner, waiting));
        }
        // join_list: the latest joiner first
        let us: Vec<Value> = c.ary(q.get(0)).to_vec();
        for &u in us.iter().rev() { if wait_key(c, u, main_op) == Some(wkey(t)) { m.push_str(&format!("\n    depended by: tb_thread_id:0x{:016x}", u.raw())); } }
        let t = c.ary_get(q.get(0), ti);
        let lines = if t == cur(c) { backtrace_locs_n(c, 0, None) } else {
            let r = th(c, t);
            let f = if r.inner != NIL { r.inner } else { r.fiber };
            if f == NIL { None } else { crate::fiber::suspended_backtrace(c, f, 0, None).flatten() }
        };
        let lines: Vec<String> = lines.unwrap_or_default().iter().map(|l| l.to_string()).collect();
        m.push_str("\n   ");
        m.push_str(&lines.join("\n   "));
        m.push('\n');
    }
    m
}
/// The key of the Wake op a parked thread waits on (Thread#join's is the joined Thread's wkey).
fn wait_key(c: &Ctx, t: Value, main_op: Id) -> Option<u64> {
    let id = if t == MAIN.get(c) { Some(main_op) } else { th(c, t).blop };
    id.and_then(|id| blop::wake_key(c, id))
}
fn thread_root(c: &Ctx, t: Value) -> Value { if t == MAIN.get(c) { crate::fiber::thread_root_of(c, crate::fiber::main_thread_fiber(c)) } else { th(c, t).fiber } }
/// Block the current thread until cond holds (Ok(true)) or the deadline passes (Ok(false)).
/// `key`: what blop::notify ends the wait (an object's wkey; None: only time or an interrupt does).
pub fn block_on(c: &mut Ctx, cond: impl FnMut(&mut Ctx) -> Result<bool, Esc>, key: Option<u64>, deadline: Option<Instant>, deadlockable: bool) -> Result<bool, Esc> {
    block_on_by(c, Hook::None, NIL, cond, key, deadline, deadlockable)
}
/// block_on; a non-blocking fiber with a scheduler calls `hook` instead of waiting, and a notify of
/// `key` calls the scheduler's unblock(`ublocker`, fiber).
/// The hook's value and `ublocker` are parked (q0 / q1) across the waits; `cond` reads what it tests from roots.
fn block_on_by(c: &mut Ctx, hook: Hook, ublocker: Value, mut cond: impl FnMut(&mut Ctx) -> Result<bool, Esc>, key: Option<u64>, deadline: Option<Instant>, deadlockable: bool) -> Result<bool, Esc> {
    let (kind, hv) = match hook { Hook::Block(b) => (1, b), Hook::Join(b) => (2, b), Hook::Sleep(d) => (3, d), Hook::None => (0, NIL) };
    c.park(2, |c, q| {
        q.set(0, hv); q.set(1, ublocker);
        loop {
            // the current thread read again after each wait (the others run and may move it)
            check_interrupt(c, cur(c))?;
            if cond(c)? { return Ok(true); }
            if deadline.is_some_and(|d| Instant::now() >= d) { return Ok(false); }
            if let (Some(k), true) = (key, kind != 0) {
                let s = scheduler_current(c);
                let h = match kind { 1 => Hook::Block(q.get(0)), 2 => Hook::Join(q.get(0)), _ => Hook::Sleep(q.get(0)) };
                if s != NIL { sched_block(c, s, k, h, q.get(1), deadline)?; continue; }
            }
            let op = match key { Some(k) => Op::Wake(k), None => Op::Timer };
            let _ = wait(c, op, deadline, deadlockable)?;   // any wake re-checks cond
        }
    })
}
/// Kernel#sleep when threads are in play.
pub fn sleep(c: &mut Ctx, dur: Option<f64>) -> Result<(), Esc> { sleep_as(c, dur, false) }
/// `deadlockable`: a sleep forever counts for deadlock detection (Mutex#sleep does, Kernel#sleep does not, as CRuby).
fn sleep_as(c: &mut Ctx, dur: Option<f64>, deadlockable: bool) -> Result<(), Esc> {
    th_mut(c, cur(c)).wake = false;
    let deadline = dur.map(|d| Instant::now() + secs(d));
    // the current thread read at each test (others run during the wait and may move it)
    block_on(c, |c| Ok(std::mem::take(&mut th_mut(c, cur(c)).wake)), None, deadline, deadlockable)?;
    Ok(())
}
/// Sleep `d` through the scheduler (back-off of a retried call that has no fd to wait on).
pub fn sleep_for(c: &mut Ctx, d: Duration) -> Result<(), Esc> {
    let deadline = Instant::now() + d;
    block_on(c, |_| Ok(false), None, Some(deadline), false)?;
    Ok(())
}
fn closed_in_another_thread(c: &mut Ctx) -> Esc {
    let k = c.vm().c_io_error.get();
    let e = make_exception(c, k, "stream closed in another thread");
    raise_exc(c, e)
}
/// Wait for readiness of `fds` (poll(2) events): Some(fds with revents) or None at the deadline.
/// IOError if another thread closes one of them.
pub fn poll_wait(c: &mut Ctx, mut fds: Vec<PollFd>, deadline: Option<Instant>) -> Result<Option<Vec<PollFd>>, Esc> {
    if sys::poll(&mut fds, 0) > 0 { return Ok(Some(fds)); }
    loop {
        if deadline.is_some_and(|d| Instant::now() >= d) { return Ok(None); }
        let (op, r) = wait(c, Op::Poll(fds), deadline, false)?;
        let Some(Op::Poll(f)) = op else { unreachable!() };
        match r {
            Ok(_) => return Ok(Some(f)),
            Err(blop::ETIMEDOUT) => return Ok(None),
            Err(blop::EBADF) => return Err(closed_in_another_thread(c)),
            Err(_) => fds = f,   // Thread#wakeup: wait again
        }
    }
}
/// Wait until fd is readable, letting other threads run meanwhile.
pub fn wait_readable(c: &mut Ctx, fd: i32) -> Result<(), Esc> { poll_wait(c, vec![PollFd { fd, events: sys::POLLIN, revents: 0 }], None)?; Ok(()) }
/// Wait until fd is writable, letting other threads run meanwhile.
pub fn wait_writable(c: &mut Ctx, fd: i32) -> Result<(), Esc> { poll_wait(c, vec![PollFd { fd, events: sys::POLLOUT, revents: 0 }], None)?; Ok(()) }
/// One read(2) of fd into `buf` once it is readable (a READ blop): (buf, bytes valid in it or errno).
pub fn read_op(c: &mut Ctx, fd: i32, mut buf: Vec<u8>) -> Result<(Vec<u8>, Result<usize, i64>), Esc> {
    loop {
        let (op, r) = wait(c, Op::Read { fd, buf }, None, false)?;
        let Some(Op::Read { buf: b, .. }) = op else { unreachable!() };
        match r {
            Err(blop::EBADF) => return Err(closed_in_another_thread(c)),
            Err(blop::ECANCELED) => buf = b,   // Thread#wakeup
            r => return Ok((b, r)),
        }
    }
}
/// One write(2) of (a prefix of) `buf` once fd is writable (a WRITE blop): bytes written or errno.
pub fn write_op(c: &mut Ctx, fd: i32, mut buf: Vec<u8>) -> Result<Result<usize, i64>, Esc> {
    loop {
        let (op, r) = wait(c, Op::Write { fd, buf }, None, false)?;
        let Some(Op::Write { buf: b, .. }) = op else { unreachable!() };
        match r {
            Err(blop::EBADF) => return Err(closed_in_another_thread(c)),
            Err(blop::ECANCELED) => buf = b,
            r => return Ok(r),
        }
    }
}
/// Forked child: only the forking thread survives, and it is the child's main thread (as CRuby).
pub fn after_fork_child(c: &mut Ctx) {
    blop::after_fork(c);
    // the others re-read by index from LIST (release_locks is a GC point; the list is cleared below)
    for i in 0..c.ary_len(LIST.get(c)) {
        let t = c.ary_get(LIST.get(c), i);
        if t == cur(c) { continue; }
        let r = th_mut(c, t); r.dead = true; r.blop = None; r.waiting = false; r.pending = NIL;
        // their locks are abandoned (rb_mutex_abandon_all)
        let _ = release_locks(c, t);
        c.esc = EscKind::None;
    }
    let me = cur(c);
    let l = LIST.get(c);
    let q = th(c, me).pending;
    QUEUED.store(if q == NIL { 0 } else { c.ary_len(q) }, Relaxed);
    COOP.fetch_sub(c.ary_len(l), Relaxed);
    c.ary_mut(l).clear();
    // the child has no scheduler, and the forking fiber is blocking (rb_thread_atfork)
    if SCHEDULERS.load(Relaxed) != 0 {
        let all: Vec<Value> = std::iter::once(MAIN.get(c)).chain(std::iter::once(me)).collect();
        for t in all { th_mut(c, t).scheduler = NIL; }
        COOP.fetch_sub(SCHEDULERS.swap(0, Relaxed), Relaxed);
        let f = crate::fiber::current(c);
        crate::fiber::set_blocking(c, f, true);
    }
    // the timer thread did not survive the fork: timer_run spawns another
    TIMER_RUN.store(false, SeqCst);
    TIMER_UP.store(false, SeqCst);
    let main = MAIN.get(c);
    if me != main {
        let r = th_mut(c, main); r.dead = true; r.waiting = false;
        th_mut(c, me).blop = None;
        MAIN.set(c, me);
        FORKED.store(true, Relaxed);
    }
}

// ---- time slice -------------------------------------------------------------------------------
// CRuby's timer thread: while other threads exist and the interpreter is not idle in the pump, an
// OS thread ticks every TICK and sets the interrupt bit (vm::set_ints).  The check points (a call
// site's cache miss, a loop's back edge, Kernel#loop) then poll: after the current thread's quantum
// it gives the others a turn.  The timer touches nothing but atomics.

const TICK: Duration = Duration::from_millis(10);
static TIMER_RUN: AtomicBool = AtomicBool::new(false);
static TIMER_PARKED: AtomicBool = AtomicBool::new(false);
static TIMER_UP: AtomicBool = AtomicBool::new(false);   // spawned in this process
static TIMER: std::sync::Mutex<Option<std::thread::Thread>> = std::sync::Mutex::new(None);
static TICKS: AtomicU32 = AtomicU32::new(0);
static SLICE_START: AtomicU32 = AtomicU32::new(0);   // TICKS when the running thread was switched in

fn timer_main() {
    sys::block_all_signals();   // signals stay with the interpreter thread (EINTR, trap)
    let mut idle = 0;
    loop {
        std::thread::sleep(TICK);
        if TIMER_RUN.load(Relaxed) { idle = 0; TICKS.fetch_add(1, Relaxed); crate::vm::set_ints(); continue; }
        // park after a while idle: no wake-ups while nothing runs (the store / load pairs with timer_run's)
        idle += 1;
        if idle < 10 { continue; }
        TIMER_PARKED.store(true, SeqCst);
        if !TIMER_RUN.load(SeqCst) { std::thread::park(); }
        TIMER_PARKED.store(false, SeqCst);
        idle = 0;
    }
}
/// Ticks wanted (other threads exist, the interpreter is not idle) or not.
fn timer_run(on: bool) {
    if TIMER_RUN.load(Relaxed) == on { return; }
    TIMER_RUN.store(on, SeqCst);
    if !on { return; }
    let mut t = TIMER.lock().unwrap_or_else(|e| e.into_inner());
    if !TIMER_UP.load(Relaxed) {
        // first use, or a forked child (the thread is not copied)
        TIMER_PARKED.store(false, SeqCst);
        if let Ok(h) = std::thread::Builder::new().name("saruby-timer".into()).spawn(timer_main) { *t = Some(h.thread().clone()); TIMER_UP.store(true, Relaxed); }
    } else if TIMER_PARKED.load(SeqCst) { if let Some(h) = &*t { h.unpark(); } }
}
fn slice_start() { SLICE_START.store(TICKS.load(Relaxed), Relaxed); }
/// The running thread used its quantum: CRuby's 100 ms, << priority (>> for a negative one).
fn slice_over(pri: i32) -> bool {
    let us: u64 = if pri >= 0 { 100_000 << pri } else { 100_000 >> -pri };
    let ticks = us.div_ceil(TICK.as_micros() as u64) as u32;
    TICKS.load(Relaxed).wrapping_sub(SLICE_START.load(Relaxed)) >= ticks
}
/// A check point saw the interrupt bit (vm::ints_pending): the time slice, trap handlers, then the
/// current thread's immediate interrupts (rb_threadptr_execute_interrupts).
#[cold]
#[inline(never)]
pub fn poll(c: &mut Ctx) -> Result<(), Esc> {
    crate::vm::clear_ints();
    run_unblocks(c)?;
    if crate::builtins::ractor::multi() { crate::builtins::ractor::check_deferred(c)?; }
    let me = cur(c);
    let main = is_main(c);
    let sig = crate::builtins::process::signals_pending();
    if active(c) && (slice_over(th(c, me).priority) || (sig && !main)) {
        // the others' turn; trap handlers run in the main thread
        if main { blop::pump(c, false); run_pass(c)?; } else { crate::fiber::thread_switch_out(c); }
        slice_start();
    }
    if main && crate::builtins::process::signals_pending() { crate::builtins::process::run_pending_signals(c)?; }
    crate::builtins::misc::run_finalizer_queue(c, crate::builtins::misc::FinAt::Here);
    // the current thread read again: trap handlers and finalizers ran Ruby code
    let me = cur(c);
    check_interrupt_at(c, me, false)
}

// Thread.handle_interrupt(hash) { }: push a mask; queued interrupts it lets through are delivered
// before the block, the ones it held back when it is popped (rb_thread_s_handle_interrupt).
cfa!(th_s_handle_interrupt, |c, a, b| {
    a.check_argc(c, 1, 1)?;
    if b.is_null() { return arg_err(c, "block is needed."); }
    if !is_hash(a.arg(0).v(c)) { return type_err(c, format!("no implicit conversion of {} into Hash", class_name_for_err(c, a.arg(0).v(c)))); }
    let (imm, onb, nev) = (sym_value("immediate"), sym_value("on_blocking"), sym_value("never"));
    let pairs = c.hash_pairs(a.arg(0).v(c));
    if pairs.iter().any(|p| p.1 != imm && p.1 != onb && p.1 != nev) { return arg_err(c, "unknown mask signature"); }
    if pairs.is_empty() { return yield_block(c, b, &[NIL]); }
    let exc = c.vm().c_exception.get();
    let mask = if pairs.len() == 1 && pairs[0].0 == exc { pairs[0].1 } else {
        let v: Vec<Value> = pairs.iter().flat_map(|p| [p.0, p.1]).collect();
        c.ary_from_vec(v)
    };
    // the thread is read again from its root (cur) at each use, the mask and the saved raise value are parked
    c.park(3, |c, q| {
        q.set(0, mask);
        let ms = th(c, cur(c)).masks;
        if ms == NIL { let ms = c.ary_new_from(&[q.get(0)]); let me = cur(c); th_mut(c, me).masks = ms; } else { c.ary_push(ms, q.get(0)); }
        let me = cur(c);
        let r = check_interrupt_at(c, me, false).and_then(|_| yield_block(c, b, &[NIL]));
        let ek = c.esc;
        q.set(2, c.esc_val);
        let ms = th(c, cur(c)).masks;
        c.ary_mut(ms).pop();
        if c.ary_len(ms) == 0 { let me = cur(c); th_mut(c, me).masks = NIL; }
        // a held-back interrupt replaces the block's result or exception
        let me = cur(c);
        check_interrupt_at(c, me, false)?;
        if r.is_err() { c.esc = ek; c.esc_val = q.get(2); }
        r
    })
});
/// Thread.pending_interrupt?(err = nil) / Thread#pending_interrupt?
fn pending_interrupt_p(c: &mut Ctx, t: Value, a: &[Value]) -> RV {
    check_argc(c, a, 0, 1)?;
    let q = th(c, t).pending;
    if q == NIL { return Ok(FALSE); }
    let Some(&k) = a.first() else { return Ok(TRUE) };
    if !is_class_or_module(k) { return type_err(c, "class or module required for rescue clause"); }
    let es = c.ary(q).to_vec();
    Ok(Value::bool(es.into_iter().any(|e| is_kind_of(c, e, k))))
}
cfa!(th_priority, |c, _a, _b| { thr(c, _a.recv().v(c))?; Ok(Value::fix(th(c, _a.recv().v(c)).priority as i64)) });
cfa!(th_set_priority, |c, a, _b| {
    thr(c, a.recv().v(c))?;
    let p = num_to_long(c, a.arg(0).v(c))?.clamp(-3, 3) as i32;
    th_mut(c, a.recv().v(c)).priority = p;
    Ok(Value::fix(p as i64))
});

// ---- Fiber scheduler (scheduler.c) -------------------------------------------------------------
// A thread's scheduler (Fiber.set_scheduler) is called instead of blocking while a non-blocking fiber
// runs: kernel_sleep, block / unblock (Mutex, Queue, ConditionVariable, Thread#join), io_wait (io.rs,
// socket.rs), io_select, process_wait, address_resolve.  A fiber blocked through `block` keeps a Wake op
// in the blop wait list, so the notify that would have woken a thread calls the scheduler's unblock.

static SCHEDULERS: AtomicUsize = AtomicUsize::new(0);   // threads with a scheduler set
static FWAITS: Global = Global::new();   // [idx, gen, ublocker, fiber, thread] per fiber blocked through `block`
/// What a blocking call asks the scheduler: nothing (not routed), block(blocker, timeout), kernel_sleep(timeout).
#[derive(Clone, Copy)]
enum Hook { None, Block(Value), Sleep(Value), Join(Value) }   // Join: block(thread), unblock(the waiting thread)

/// Some thread has a Fiber scheduler.  Not #[inline]: SCHEDULERS then stays local to the crate (a
/// RIP-relative compare; reached from an exported inline function it would go through the GOT).
pub fn schedulers_set() -> bool { SCHEDULERS.load(Relaxed) != 0 }
/// The running thread's scheduler (Fiber.scheduler).
pub fn thread_scheduler(c: &Ctx) -> Value { th(c, cur(c)).scheduler }
/// rb_fiber_scheduler_current: the thread's scheduler while a non-blocking fiber runs, else nil.
pub fn scheduler_current(c: &Ctx) -> Value { if SCHEDULERS.load(Relaxed) == 0 { NIL } else { scheduler_current_slow(c) } }
#[inline(never)]
fn scheduler_current_slow(c: &Ctx) -> Value {
    let s = th(c, cur(c)).scheduler;
    if s == NIL || crate::fiber::is_blocking(c, crate::fiber::current(c)) { NIL } else { s }
}
fn set_thread_scheduler(c: &mut Ctx, t: Value, s: Value) {
    let r = th_mut(c, t);
    let (was, now) = (r.scheduler != NIL, s != NIL);
    r.scheduler = s;
    if was && !now { SCHEDULERS.fetch_sub(1, Relaxed); COOP.fetch_sub(1, Relaxed); }
    if now && !was { SCHEDULERS.fetch_add(1, Relaxed); COOP.fetch_add(1, Relaxed); }
}
/// rb_fiber_scheduler_set: the old one is closed first (and dropped even if close raises).
pub fn set_scheduler(c: &mut Ctx, s: Value) -> RV {
    // the new scheduler and the old one are parked (the checks may allocate); the current thread is read again from its root
    c.park(2, |c, q| {
        q.set(0, s);
        if s != NIL {
            for m in ["block", "unblock", "kernel_sleep", "io_wait"] {
                if !respond_to(c, q.get(0), intern(m.as_bytes()), false) { return arg_err(c, format!("Scheduler must implement #{}", m)); }
            }
            if !respond_to(c, q.get(0), intern(b"fiber_interrupt"), false) { gvar_warn(c, "Scheduler should implement #fiber_interrupt", false)?; }
        }
        let old = th(c, cur(c)).scheduler;
        q.set(1, old);
        if old != NIL {
            let r = scheduler_close(c, q.get(1));
            set_thread_scheduler(c, cur(c), NIL);
            r?;
        }
        set_thread_scheduler(c, cur(c), q.get(0));
        Ok(q.get(0))
    })
}
/// rb_fiber_scheduler_close: scheduler_close, else close.
fn scheduler_close(c: &mut Ctx, s: Value) -> RV {
    for m in [&b"scheduler_close"[..], b"close"] {
        if respond_to(c, s, intern(m), true) { return funcall(c, s, intern(m), &[], std::ptr::null()); }
    }
    Ok(NIL)
}
/// The thread ends (or the process exits): its scheduler runs to completion (set_scheduler(nil)).
/// rb_thread_terminate_all at process end: kill the other threads and wait, so their current fibers' ensure clauses run.
pub fn terminate_all(c: &mut Ctx) {
    if cur(c) != MAIN.get(c) { return; }
    let ts: Vec<Value> = c.ary(LIST.get(c)).iter().copied().filter(|&t| !th(c, t).dead && th(c, t).ractor == NIL).collect();
    if ts.is_empty() { return; }
    TERMINATING.store(true, Relaxed);
    // in a parked Array: a thread that ends leaves LIST, and the Vec is no root
    let r = c.park(1, |c, q| {
        let l = c.ary_from_vec(ts);
        q.set(0, l);
        let n = c.ary_len(q.get(0));
        for i in 0..n { let t = c.ary_get(q.get(0), i); if crate::args::rooted(c, t, |c, t| kill_thread(c, t)).is_err() { c.esc = EscKind::None; } }
        for i in 0..n {
            let t = c.ary_get(q.get(0), i);
            if block_on_by(c, Hook::Join(t), NIL, |c| Ok(th(c, c.ary_get(q.get(0), i)).dead), Some(wkey(t)), None, true).is_err() { c.esc = EscKind::None; }
        }
        Ok(())
    });
    if r.is_err() { c.esc = EscKind::None; }
}
pub fn scheduler_finalize(c: &mut Ctx) -> Result<(), Esc> {
    if thread_scheduler(c) == NIL { return Ok(()); }
    set_scheduler(c, NIL).map(|_| ())
}
/// A scheduler hook the scheduler may lack (rb_check_funcall): None when it does not respond.
pub fn sched_hook(c: &mut Ctx, s: Value, name: &str, args: &[Value]) -> Result<Option<Value>, Esc> {
    let m = intern(name.as_bytes());
    if !respond_to(c, s, m, true) { return Ok(None); }
    funcall(c, s, m, args, std::ptr::null()).map(Some)
}
/// The scheduler has hook `name` (rb_respond_to).
pub fn sched_has(c: &Ctx, s: Value, name: &str) -> bool { respond_to(c, s, intern(name.as_bytes()), true) }
/// The timeout argument of a hook: the time left to `deadline`, or nil.
fn timeout_value(c: &mut Ctx, deadline: Option<Instant>) -> Value {
    match deadline { Some(d) => c.float_new(d.saturating_duration_since(Instant::now()).as_secs_f64()), None => NIL }
}
static FIOS: Global = Global::new();   // [io, fiber, thread] per fiber in a scheduler's io_wait (IO#close interrupts them)
/// rb_fiber_scheduler_io_wait(io, events, timeout): Some(ready events) or None (timed out).
pub fn sched_io_wait(c: &mut Ctx, s: Value, io: Value, events: i16, timeout: Value) -> Result<Option<i16>, Esc> {
    let r = sched_io_wait_v(c, s, io, events, timeout)?;
    Ok(if r.is_fixnum() { Some(r.as_fix() as i16) } else if r.truthy() { Some(events) } else { None })
}
/// The scheduler's #io_wait result as is (nil and false differ for rb_io_maybe_wait_*).
pub fn sched_io_wait_v(c: &mut Ctx, s: Value, io: Value, events: i16, timeout: Value) -> RV {
    // slots: the scheduler, the io, the timeout, the FIOS entry (the allocations and the hook collect)
    c.park(4, |c, p| {
        p.set(0, s); p.set(1, io); p.set(2, timeout);
        if FIOS.get(c) == NIL { let l = c.ary_new(); FIOS.set(c, l); }
        let (f, me) = (crate::fiber::current(c), cur(c));
        let ent = c.ary_new_from(&[p.get(1), f, me]);
        p.set(3, ent);
        let l = FIOS.get(c);
        c.ary_push(l, p.get(3));
        let r = funcall(c, p.get(0), intern(b"io_wait"), &[p.get(1), Value::fix(events as i64), p.get(2)], std::ptr::null());
        let (l, ent) = (FIOS.get(c), p.get(3));
        c.ary_mut(l).retain(|&e| e != ent);
        // an IO#close waiting for this fiber to leave io_wait goes on
        if CLOSING.load(Relaxed) != 0 { pass_on_all(c, wkey(p.get(1)) | 2); }
        r
    })
}
static CLOSING: AtomicUsize = AtomicUsize::new(0);   // IO#close calls waiting in io_close_interrupt
fn fio_waiting(c: &Ctx, io: Value) -> bool { let l = FIOS.get(c); l != NIL && c.ary(l).iter().any(|&e| c.ary_get(e, 0) == io) }
/// IO#close: a fiber waiting on `io` in its scheduler's io_wait gets IOError through fiber_interrupt,
/// and the close waits until it has left (rb_thread_io_close_interrupt / _wait).
pub fn io_close_interrupt(c: &mut Ctx, io: Value) -> Result<(), Esc> {
    let l = FIOS.get(c);
    if l == NIL || c.ary_len(l) == 0 { return Ok(()); }
    // slots: the io, the snapshot of its entries (the hooks may end those waits: their entries leave FIOS)
    c.park(2, |c, p| {
        p.set(0, io);
        let ents: Vec<Value> = c.ary(l).iter().copied().filter(|&e| c.ary_get(e, 0) == io).collect();
        let snap = c.ary_from_vec(ents);
        p.set(1, snap);
        let mut any = false;
        let mut i = 0;
        while let Some(&e) = c.ary(p.get(1)).get(i) {
            i += 1;
            let t = c.ary_get(e, 2);
            let s = th(c, t).scheduler;
            if s == NIL || !respond_to(c, s, intern(b"fiber_interrupt"), true) { continue; }
            let k = c.vm().c_io_error.get();
            let x = make_exception(c, k, "stream closed in another thread");
            // the entry read again: the exception was allocated
            let e = c.ary_get(p.get(1), i - 1);
            let (f, s) = (c.ary_get(e, 1), th(c, c.ary_get(e, 2)).scheduler);
            funcall(c, s, intern(b"fiber_interrupt"), &[f, x], std::ptr::null())?;
            any = true;
        }
        if !any { return Ok(()); }
        CLOSING.fetch_add(1, Relaxed);
        let hook = if scheduler_current(c) != NIL { Hook::Sleep(NIL) } else { Hook::None };
        let r = block_on_by(c, hook, NIL, |c| Ok(!fio_waiting(c, p.get(0))), Some(wkey(p.get(0)) | 2), None, false);
        CLOSING.fetch_sub(1, Relaxed);
        r.map(|_| ())
    })
}
/// wake_all while an exception may be on its way out.
fn pass_on_all(c: &mut Ctx, key: u64) {
    let _ = crate::vm::after_cleanup(c, Err(Esc), true, |c, _| { let _ = wake_all(c, key); Ok(()) });
}
fn fwaits(c: &mut Ctx) -> Value {
    let l = FWAITS.get(c);
    if l != NIL { return l; }
    let l = c.ary_new();
    FWAITS.set(c, l);
    l
}
/// Block the running non-blocking fiber through scheduler `s` until a notify of `key` (or the hook returns).
// parked: q0 the scheduler, q1 the hook's value, q2 the waiter entry, q3 the unblocker (each step below allocates or runs Ruby code)
fn sched_block(c: &mut Ctx, s: Value, key: u64, hook: Hook, ublocker: Value, deadline: Option<Instant>) -> Result<(), Esc> {
    let (kind, hv) = match hook { Hook::Block(b) => (1, b), Hook::Join(b) => (2, b), Hook::Sleep(d) => (3, d), Hook::None => (0, NIL) };
    c.park(4, |c, q| {
        q.set(0, s); q.set(1, hv); q.set(3, ublocker);
        let id = blop::submit_fiber(c, key);
        let (i, g) = id.parts();
        let (f, me) = (crate::fiber::current(c), cur(c));
        let ublocker = if kind == 2 { me } else { q.get(3) };
        q.set(2, c.ary_new_from(&[Value::fix(i), Value::fix(g), ublocker, f, me]));
        let l = fwaits(c);
        c.ary_push(l, q.get(2));
        let t = timeout_value(c, deadline);
        let r = match kind {
            1 | 2 => funcall(c, q.get(0), intern(b"block"), &[q.get(1), t], std::ptr::null()),
            3 => funcall(c, q.get(0), intern(b"kernel_sleep"), &[q.get(1)], std::ptr::null()),
            _ => Ok(NIL),
        };
        let ent = q.get(2);
        let l = fwaits(c);
        c.ary_mut(l).retain(|&e| e != ent);
        let (_, res) = blop::take(c, id);
        // a wake-up this fiber got but leaves without acting on goes to the next waiter
        if r.is_err() && res.is_ok() { pass_on(c, key); }
        r.map(|_| ())
    })
}
/// The scheduler's unblock for the fibers whose ops a notify completed (rb_fiber_scheduler_unblock;
/// called at the waker's next check point or wait instead of inside the notify: the notify paths then
/// carry no test of their own).
#[inline]
fn run_unblocks(c: &mut Ctx) -> Result<(), Esc> {
    if !blop::unblocks_pending() { return Ok(()); }
    run_unblocks_now(c)
}
#[cold]
#[inline(never)]
fn run_unblocks_now(c: &mut Ctx) -> Result<(), Esc> {
    for id in blop::take_unblocks(c) { sched_unblock(c, id)?; }
    Ok(())
}
/// The op `id` was completed by a notify: if a fiber blocked through a scheduler owns it, unblock it.
#[cold]
fn sched_unblock(c: &mut Ctx, id: blop::Id) -> Result<(), Esc> {
    let (i, g) = id.parts();
    let l = fwaits(c);
    let Some(ent) = c.ary(l).iter().copied().find(|&e| c.ary_get(e, 0) == Value::fix(i) && c.ary_get(e, 1) == Value::fix(g)) else { return Ok(()) };
    let (ub, f, t) = (c.ary_get(ent, 2), c.ary_get(ent, 3), c.ary_get(ent, 4));
    let s = th(c, t).scheduler;
    if s == NIL { return Ok(()); }
    funcall(c, s, intern(b"unblock"), &[ub, f], std::ptr::null())?;
    Ok(())
}
/// Wake the oldest waiter on `key`; a fiber blocked through its scheduler is unblocked now, in the waker (as CRuby).
#[inline(always)]
fn wake_one(c: &mut Ctx, key: u64) -> Result<(), Esc> { if blop::notify_one(c, key) { run_unblocks_now(c)?; } Ok(()) }
/// The blop key of a wait on object v: its id, which a move keeps (ids are multiples of 8: tags go in
/// the low bits; bit 62 keeps them apart from feature-name keys).
pub fn wkey(v: Value) -> u64 { crate::vm::object_id(v) | 1 << 62 }
/// wake_one / wake_all on object v's key (tag in the low bits), computed only when someone waits.
fn wake_one_on(c: &mut Ctx, v: Value, tag: u64) -> Result<(), Esc> { if blop::has_waiters(c) { wake_one(c, wkey(v) | tag) } else { Ok(()) } }
fn wake_all_on(c: &mut Ctx, v: Value, tag: u64) -> Result<(), Esc> { if blop::has_waiters(c) { wake_all(c, wkey(v) | tag) } else { Ok(()) } }
/// Wake every waiter on `key`.
#[inline(always)]
fn wake_all(c: &mut Ctx, key: u64) -> Result<(), Esc> { if blop::notify(c, key) { run_unblocks_now(c)?; } Ok(()) }
/// Hand a wake-up on `key` to the next waiter while an exception is on its way out.
fn pass_on(c: &mut Ctx, key: u64) {
    let _ = crate::vm::after_cleanup(c, Err(Esc), true, |c, _| { let _ = wake_one(c, key); Ok(()) });
}
/// Kernel#sleep with a scheduler: kernel_sleep(*args).
pub fn sched_kernel_sleep(c: &mut Ctx, s: Value, args: &[Value]) -> Result<(), Esc> {
    funcall(c, s, intern(b"kernel_sleep"), args, std::ptr::null())?;
    Ok(())
}

// ---- Thread ---------------------------------------------------------------------------------

// at process end (terminate_all) the main thread counts as dead and the others as being killed
static TERMINATING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn terminating_main(c: &Ctx, t: Value) -> bool { TERMINATING.load(Relaxed) && t == MAIN.get(c) }
fn status_str(c: &Ctx, t: Value) -> &'static str {
    let r = th(c, t);
    if r.dead { "dead" } else if TERMINATING.load(Relaxed) { if t == MAIN.get(c) { "dead" } else { "aborting" } }
    else if t != cur(c) && r.waiting && r.started { "sleep" } else if r.aborting { "aborting" } else { "run" }
}
fn inspect_thread(c: &Ctx, t: Value, status: &str) -> String {
    let r = th(c, t);
    let name = if r.name != NIL { format!("@{}", String::from_utf8_lossy(c.str_bytes(r.name))) } else { String::new() };
    let loc = if r.loc.is_empty() { String::new() } else { format!(" {}", r.loc) };
    format!("#<{}:0x{:016x}{}{} {}>", class_path(c, real_class_of(c, t)), crate::vm::inspect_addr(t), name, loc, status)
}
// Thread.new: allocate, then #initialize (a subclass's must call super with the block).
// the new Thread parked until it is returned (thread_setup puts it in LIST)
cfa!(th_s_new, |c, a, b| {
    let t = new_thread(c, a.recv().v(c))?;
    c.park(1, |c, p| {
        p.set(0, t);
        let me = lookup_method(c, a.recv().v(c), crate::symbol::s::initialize);
        if me as usize == TH_INIT.load(Relaxed) { thread_setup_checked(c, p.get(0), a, b)?; } else {
            let kw = a.kw(c).is_some();
            funcall_kw(c, p.get(0), crate::symbol::s::initialize, &a.vals(c), b, kw)?;
        }
        if !th(c, p.get(0)).inited {
            let k = class_path(c, a.recv().v(c));
            return err(c, c.vm().c_thread_error.get(), format!("uninitialized thread - check '{}#initialize'", k));
        }
        Ok(p.get(0))
    })
});
// Thread.start / Thread.fork: no #initialize.
cfa!(th_s_start, |c, a, b| {
    if b.is_null() { return arg_err(c, "tried to create Proc object without a block"); }
    let t = new_thread(c, a.recv().v(c))?;
    c.park(1, |c, p| { p.set(0, t); thread_setup(c, p.get(0), a, b)?; Ok(p.get(0)) })
});
/// Thread#initialize's entry (Thread.new skips the call when a class keeps it)
static TH_INIT: AtomicUsize = AtomicUsize::new(0);
cfa!(th_initialize, |c, a, b| { thread_setup_checked(c, a.recv().v(c), a, b)?; Ok(NIL) });
fn thread_setup_checked(c: &mut Ctx, t: Value, a: crate::args::Args<'_>, b: Blk) -> Result<(), Esc> {
    if b.is_null() { return err(c, c.vm().c_thread_error.get(), "must be called with a block"); }
    if th(c, t).inited {
        let loc = th(c, t).loc.clone();
        return err(c, c.vm().c_thread_error.get(), format!("already initialized thread - {}", loc));
    }
    thread_setup(c, t, a, b)
}
// t is rooted by the caller; the start Array's parts parked while the next one is made
fn thread_setup(c: &mut Ctx, t: Value, a: crate::args::Args<'_>, b: Blk) -> Result<(), Esc> {
    let (_, _, group) = { let m = th(c, cur(c)); (m.priority, m.ractor, m.group) };
    if group != NIL && is_frozen(group) { return err(c, c.vm().c_thread_error.get(), "can't start a new thread (frozen ThreadGroup)"); }
    // slot 2: the new Thread (the allocations below may move it)
    c.park(4, |c, q| {
        q.set(2, t);
        q.set(0, block_to_proc(c, b)?);
        // fiber::start_args reads its slice after the allocation: built here from fresh reads
        let sa = c.ary_new_from(&a.vals(c));
        if a.kw(c).is_some() { crate::heap::obj_set_flags(sa, crate::object::FL_KWHASH); }
        q.set(1, sa);
        // the new thread gets a copy of the creating fiber's storage (rb_fiber_inherit_storage)
        let storage = crate::builtins::fiber_methods::inherited_storage(c)?;
        let start = c.ary_new_from(&[q.get(0), q.get(1), storage]);
        q.set(3, start);
        // rb_thread_to_s shows the block's location
        let loc = crate::builtins::proc::proc_location(c, q.get(0)).map(|(f, l)| format!("{}:{}", f, l)).unwrap_or_default();
        // read after the last allocation: the creating thread's Values may have moved
        let (pri, ractor, group) = { let m = th(c, cur(c)); (m.priority, m.ractor, m.group) };
        let r = th_mut(c, q.get(2));
        r.start = q.get(3); r.loc = loc; r.priority = pri; r.ractor = ractor; r.group = group; r.inited = true;
        r.serial = SERIAL.fetch_add(1, Relaxed);
        let l = LIST.get(c);
        c.ary_push(l, q.get(2));
        Ok(())
    })?;
    COOP.fetch_add(1, Relaxed);
    timer_run(true);
    Ok(())
}
/// The main thread of a new Ractor: runs `p` (ractor.rs), no location in its inspect (as CRuby).
// t, p, the args Array and the ractor parked while the next part is made
pub fn spawn_ractor_thread(c: &mut Ctx, p: Value, ractor: Value) -> RV {
    c.park(4, |c, q| {
        q.set(1, p); q.set(3, ractor);
        q.set(0, new_thread(c, c.vm().c_thread.get())?);
        q.set(2, c.ary_new());
        let storage = crate::builtins::fiber_methods::inherited_storage(c)?;
        let start = c.ary_new_from(&[q.get(1), q.get(2), storage]);
        let r = th_mut(c, q.get(0));
        r.start = start; r.ractor = q.get(3); r.inited = true;
        let l = LIST.get(c);
        c.ary_push(l, q.get(0));
        COOP.fetch_add(1, Relaxed);
        timer_run(true);
        Ok(q.get(0))
    })
}
// the joined thread read from its slot: the other threads run (and allocate) while this one waits
fn join_impl(c: &mut Ctx, slf: impl Rooted, limit: Option<crate::args::Arg<'_>>) -> Result<bool, Esc> {
    thr(c, slf.v(c))?;
    if slf.v(c) == cur(c) { return err(c, c.vm().c_thread_error.get(), "Target thread must not be current thread"); }
    if slf.v(c) == MAIN.get(c) { return err(c, c.vm().c_thread_error.get(), "Target thread must not be main thread"); }
    let deadline = match limit { Some(t) if t.v(c) != NIL => { let f = crate::builtins::numeric_methods::num2dbl(c, t.v(c))?; Some(Instant::now() + secs(f)) } _ => None };
    if !block_on_by(c, Hook::Join(slf.v(c)), NIL, |c| Ok(th(c, slf.v(c)).dead), Some(wkey(slf.v(c))), deadline, true)? { return Ok(false); }
    let e = th(c, slf.v(c)).exc;
    if e != NIL { return Err(raise_exc(c, e)); }
    Ok(true)
}
crate::cfa!(th_join, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    let limit = if a.len() == 1 { Some(a.arg(0)) } else { None };
    Ok(if join_impl(c, a.recv(), limit)? { a.recv().v(c) } else { NIL })
});
crate::cfa!(th_value, |c, a, _b| { join_impl(c, a.recv(), None)?; Ok(th(c, a.recv().v(c)).value) });
cfa!(th_current, |c, _a, _b| { Ok(cur(c)) });
// Thread.main / Thread.list see the current Ractor's threads only.
cfa!(th_main, |c, _a, _b| {
    let r = current_ractor(c);
    Ok(if r == NIL { MAIN.get(c) } else { crate::builtins::ractor::main_thread(c, r) })
});
cfa!(th_list, |c, _a, _b| {
    let r = current_ractor(c);
    let mut v = if r == NIL { vec![MAIN.get(c)] } else { vec![] };
    v.extend(c.ary(LIST.get(c)).iter().copied().filter(|&t| !th(c, t).dead && th(c, t).ractor == r));
    Ok(c.ary_from_vec(v))
});
cfa!(th_pass, |c, _a, _b| {
    let me = cur(c);
    if is_main(c) { run_pass(c)?; blop::pump(c, false); } else {
        check_interrupt_at(c, me, false)?;
        crate::fiber::thread_switch_out(c);
    }
    let me = if crate::gc::PRECISE { cur(c) } else { me };   // feature precise: `me` may have moved while the others ran
    // not a blocking call: :on_blocking interrupts wait (rb_thread_schedule's RUBY_VM_CHECK_INTS)
    check_interrupt_at(c, me, false)?;
    Ok(NIL)
});
/// Thread.pass
pub fn pass(c: &mut Ctx) -> Result<(), Esc> { th_pass::call(c, NIL, &[], Blk::NONE).map(|_| ()) }
cfa!(th_stop, |c, _a, _b| {
    let me = cur(c);
    // rb_thread_alone
    if c.ary(LIST.get(c)).iter().all(|&t| th(c, t).dead || t == me) && is_main(c) {
        return err(c, c.vm().c_thread_error.get(), "stopping only thread\n\tnote: use sleep to stop forever");
    }
    th_mut(c, me).wake = false;
    block_on(c, |c| Ok(std::mem::take(&mut th_mut(c, cur(c)).wake)), None, None, true)?;
    Ok(NIL)
});
fn exit_exception(c: &mut Ctx) -> Value {
    let e = make_exception(c, c.vm().c_system_exit.get(), "exit");
    ivar_set_raw(c, e, crate::symbol::s::status, Value::fix(0));
    e
}
fn kill_thread(c: &mut Ctx, t: impl Rooted) -> RV {
    thr(c, t.v(c))?;
    if th(c, t.v(c)).dead { return Ok(t.v(c)); }
    if t.v(c) == cur(c) {
        if is_main(c) { let e = exit_exception(c); return Err(raise_exc(c, e)); }
        return Err(kill_exc(c));
    }
    if t.v(c) == MAIN.get(c) { let e = exit_exception(c); enqueue_interrupt(c, t.v(c), e); return Ok(t.v(c)); }
    if !th(c, t.v(c)).started {
        let r = th_mut(c, t.v(c));
        r.dead = true;
        r.start = NIL;
        list_remove(c, t.v(c));
        wake_all_on(c, t.v(c), 0)?;
        // the fiber read after the wakeups (Ruby code ran)
        let f = th(c, t.v(c)).fiber;
        if f != NIL { crate::fiber::discard(c, f); }
        return Ok(t.v(c));
    }
    enqueue_interrupt(c, t.v(c), kill_mark());
    Ok(t.v(c))
}
cfa!(th_kill, |c, _a, _b| { kill_thread(c, _a.recv()) });
cfa!(th_s_kill, |c, a, _b| { kill_thread(c, a.arg(0)) });
cfa!(th_s_exit, |c, _a, _b| { let t = cur(c); crate::args::rooted(c, t, |c, t| kill_thread(c, t)) });
cfa!(th_raise, |c, a, _b| {
    thr(c, a.recv().v(c))?;
    if th(c, a.recv().v(c)).dead { return Ok(NIL); }
    // the thread is parked while the exception is made
    c.park(2, |c, p| {
        p.set(0, a.recv().v(c));
        let e = exception_setup(c, &a.vals(c))?;
        p.set(1, e);
        if p.get(0) == cur(c) {
            if th(c, p.get(0)).masks == NIL { return Err(raise_exc(c, p.get(1))); }
            // under a handle_interrupt mask: queued like another thread's, delivered when the mask allows (at its end)
            enqueue_interrupt(c, p.get(0), p.get(1));
            let me = cur(c);
            check_interrupt_at(c, me, false)?;
            return Ok(NIL);
        }
        enqueue_interrupt(c, p.get(0), p.get(1));
        Ok(NIL)
    })
});
cfa!(th_wakeup, |c, _a, _b| {
    thr(c, _a.recv().v(c))?;
    if th(c, _a.recv().v(c)).dead { return err(c, c.vm().c_thread_error.get(), "killed thread"); }
    th_mut(c, _a.recv().v(c)).wake = true;
    kick(c, _a.recv().v(c));
    Ok(_a.recv().v(c))
});
cfa!(th_run, |c, a, b| { th_wakeup::call(c, a.recv().v(c), &a.vals(c), b)?; th_pass::call(c, a.recv().v(c), &a.vals(c), b)?; Ok(a.recv().v(c)) });
cfa!(th_alive, |c, _a, _b| { thr(c, _a.recv().v(c))?; Ok(Value::bool(!th(c, _a.recv().v(c)).dead && !terminating_main(c, _a.recv().v(c)))) });
cfa!(th_stop_p, |c, _a, _b| { thr(c, _a.recv().v(c))?; let r = th(c, _a.recv().v(c)); Ok(Value::bool(r.dead || (r.waiting && _a.recv().v(c) != cur(c)))) });
cfa!(th_status, |c, _a, _b| {
    thr(c, _a.recv().v(c))?;
    let r = th(c, _a.recv().v(c));
    if r.dead || terminating_main(c, _a.recv().v(c)) { return Ok(if r.exc != NIL { NIL } else { FALSE }); }
    let st = status_str(c, _a.recv().v(c));
    Ok(c.str_new(st.as_bytes()))
});
// rb_thread_to_s: BINARY (rb_sprintf) unless a name or path brings in non-ASCII bytes.
cfa!(th_inspect, |c, _a, _b| {
    thr(c, _a.recv().v(c))?;
    let t = inspect_thread(c, _a.recv().v(c), status_str(c, _a.recv().v(c)));
    Ok(c.str_new_enc(t.as_bytes(), if t.is_ascii() { ENC_BINARY } else { ENC_UTF8 }))
});
/// rb_frozen_error_raise(thread, "can't modify frozen thread locals")
fn frozen_locals(c: &mut Ctx, t: impl Rooted) -> Esc {
    let e = make_exception(c, c.vm().c_frozen_error.get(), "can't modify frozen thread locals");
    ivar_set_raw(c, e, crate::symbol::s::receiver, t.v(c));
    raise_exc(c, e)
}
/// rb_to_symbol: a Symbol, a String, or what #to_str makes a String.
pub fn key_sym(c: &mut Ctx, k: Value) -> RV {
    if k.is_sym() { return Ok(k); }
    if is_string(k) { return Ok(c.str_to_sym(k)); }
    // k parked: respond_to? and #to_str run Ruby code
    c.park(1, |c, p| {
        p.set(0, k);
        if respond_to(c, p.get(0), intern(b"to_str"), true) {
            let s = funcall(c, p.get(0), intern(b"to_str"), &[], std::ptr::null())?;
            if is_string(s) { return Ok(c.str_to_sym(s)); }
        }
        let d = inspect_str(c, p.get(0))?;
        type_err(c, format!("{} is not a symbol nor a string", d))
    })
}
/// key_sym as the Symbol's id: an immediate, so it is not a Value held across the calls that follow.
fn key_id(c: &mut Ctx, k: Value) -> Result<Sym, Esc> { Ok(key_sym(c, k)?.as_sym()) }
/// Thread#[] is fiber-local: the fiber the thread is running (a root fiber's are the Thread's own).
fn locals(c: &mut Ctx, t: Value) -> RV {
    thr(c, t)?;
    let f = if t == cur(c) { crate::fiber::current(c) }
        else if t == MAIN.get(c) { crate::fiber::main_thread_fiber(c) }
        else { let r = th(c, t); if r.dead { NIL } else if r.inner != NIL { r.inner } else { r.fiber } };
    if f == NIL || crate::fiber::is_root(c, f) { return Ok(th(c, t).locals); }
    Ok(crate::fiber::locals(c, f))
}
pub fn current_locals(c: &mut Ctx) -> RV { let t = cur(c); locals(c, t) }
fn tvars(c: &mut Ctx, t: Value) -> RV { thr(c, t)?; Ok(th(c, t).tvars) }
fn hash_keys(c: &mut Ctx, h: Value) -> Value { let v: Vec<Value> = c.hash_pairs(h).into_iter().map(|p| p.0).collect(); c.ary_from_vec(v) }
cfa!(th_aref, |c, a, _b| {
    let k = key_id(c, a.arg(0).v(c))?;
    if Value::sym(k) == recursive_key() && a.recv().v(c) == cur(c) { return crate::builtins::kernel::rec_outer(c); }
    let h = locals(c, a.recv().v(c))?; Ok(hash_get_opt(c, h, Value::sym(k))?.unwrap_or(NIL))
});
/// :__recursive_key__ (the recursion guard's Hash) is hidden from key? and keys, as in CRuby
fn recursive_key() -> Value { Value::sym(crate::symbol::intern(b"__recursive_key__")) }
cfa!(th_aset, |c, a, _b| {
    let k = key_id(c, a.arg(0).v(c))?;
    if is_frozen(a.recv().v(c)) { return Err(frozen_locals(c, a.recv())); }
    let h = locals(c, a.recv().v(c))?;
    if a.arg(1).v(c) == NIL { hash_delete(c, h, Value::sym(k))?; } else { hash_set(c, h, Value::sym(k), a.arg(1).v(c))?; }
    Ok(a.arg(1).v(c))
});
cfa!(th_key_p, |c, a, _b| { let k = key_id(c, a.arg(0).v(c))?; if Value::sym(k) == recursive_key() { return Ok(FALSE); } let h = locals(c, a.recv().v(c))?; Ok(Value::bool(hash_lookup(c, h, Value::sym(k))?.is_some())) });
cfa!(th_keys, |c, _a, _b| {
    let h = locals(c, _a.recv().v(c))?;
    let v: Vec<Value> = c.hash_pairs(h).into_iter().map(|p| p.0).filter(|&k| k != recursive_key()).collect();
    Ok(c.ary_from_vec(v))
});
cfa!(th_fetch, |c, a, b| {
    a.check_argc(c, 1, 2)?;
    if !b.is_null() && a.len() == 2 { gvar_warn(c, "block supersedes default value argument", false)?; }
    let k = key_id(c, a.arg(0).v(c))?;
    let h = locals(c, a.recv().v(c))?;
    match hash_get_opt(c, h, Value::sym(k))? {
        Some(v) => Ok(v),
        None if !b.is_null() => yield1(c, b, a.arg(0).v(c)),
        None if a.len() > 1 => Ok(a.arg(1).v(c)),
        None => { let d = inspect_str(c, Value::sym(k))?; err(c, c.vm().c_key_error.get(), format!("key not found: {}", d)) }
    }
});
cfa!(th_tv_get, |c, a, _b| { let k = key_id(c, a.arg(0).v(c))?; let h = tvars(c, a.recv().v(c))?; Ok(hash_get_opt(c, h, Value::sym(k))?.unwrap_or(NIL)) });
cfa!(th_tv_set, |c, a, _b| {
    let k = key_id(c, a.arg(0).v(c))?;
    if is_frozen(a.recv().v(c)) { return Err(frozen_locals(c, a.recv())); }
    let h = tvars(c, a.recv().v(c))?;
    if a.arg(1).v(c) == NIL { hash_delete(c, h, Value::sym(k))?; } else { hash_set(c, h, Value::sym(k), a.arg(1).v(c))?; }
    Ok(a.arg(1).v(c))
});
cfa!(th_tv_p, |c, a, _b| { let k = key_id(c, a.arg(0).v(c))?; let h = tvars(c, a.recv().v(c))?; Ok(Value::bool(hash_lookup(c, h, Value::sym(k))?.is_some())) });
cfa!(th_tvs, |c, _a, _b| { let h = tvars(c, _a.recv().v(c))?; Ok(hash_keys(c, h)) });
cfa!(th_name, |c, _a, _b| { thr(c, _a.recv().v(c))?; Ok(th(c, _a.recv().v(c)).name) });
cfa!(th_set_name, |c, a, _b| {
    // slots: the thread, the argument, the frozen copy (the copy allocates)
    c.park(3, |c, p| {
        p.set(0, a.recv().v(c)); p.set(1, a.arg(0).v(c));
        let n = if p.get(1) == NIL { NIL } else {
            let v = expect_str(c, p.get(1))?;
            if c.str_bytes(v).contains(&0) { return arg_err(c, "string contains null byte"); }
            let d = c.str_dup(v); crate::heap::obj_set_flags(d, crate::object::FL_FROZEN); d
        };
        p.set(2, n);
        thr(c, p.get(0))?;
        th_mut(c, p.get(0)).name = p.get(2);
        Ok(p.get(1))
    })
});
cfa!(th_report, |c, _a, _b| { thr(c, _a.recv().v(c))?; let r = th(c, _a.recv().v(c)).report; Ok(if r == UNDEF { Value::bool(REPORT_ALL.load(Relaxed)) } else { r }) });
cfa!(th_set_report, |c, a, _b| { thr(c, a.recv().v(c))?; th_mut(c, a.recv().v(c)).report = Value::bool(a.arg(0).v(c).truthy()); Ok(a.arg(0).v(c)) });
cfa!(th_abort, |c, _a, _b| { thr(c, _a.recv().v(c))?; Ok(Value::bool(th(c, _a.recv().v(c)).abort)) });
cfa!(th_set_abort, |c, a, _b| { thr(c, a.recv().v(c))?; th_mut(c, a.recv().v(c)).abort = a.arg(0).v(c).truthy(); Ok(a.arg(0).v(c)) });
cfa!(th_group, |c, _a, _b| {
    thr(c, _a.recv().v(c))?;
    Ok(group_of(c, _a.recv().v(c)))
});
static TG_DEFAULT: Global = Global::new();
fn group_of(c: &mut Ctx, t: Value) -> Value {
    let g = th(c, t).group;
    if g != NIL { return g; }
    init_sync(c);
    TG_DEFAULT.get(c)
}
fn tg_enclosed(c: &mut Ctx, g: Value) -> bool { ivar_get(c, g, intern(b"__enclosed")).truthy() }
cfa!(tg_list, |c, a, b| {
    let all = th_list::call(c, NIL, &a.vals(c), b)?;
    // p: [group, all, out]; each thread re-read after group_of (init_sync allocates)
    c.precise_cfunc(a.recv().v(c), &[all, NIL], |c, p| {
        let out = c.ary_new();
        p.set(2, out);
        let mut i = 0;
        while let Some(&t) = c.ary(p.get(1)).get(i) {
            i += 1;
            if group_of(c, t) == p.get(0) { let t = c.ary_get(p.get(1), i - 1); c.ary_push(p.get(2), t); }
        }
        Ok(p.get(2))
    })
});
// thgroup_add
cfa!(tg_add, |c, a, _b| {
    let t = a.arg(0);
    if c.data::<RThread>(t.v(c)).is_none() { let k = class_name_for_err(c, t.v(c)); return type_err(c, format!("wrong argument type {} (expected VM/thread)", k)); }
    let te = c.vm().c_thread_error.get();
    if is_frozen(a.recv().v(c)) { return err(c, te, "can't move to the frozen thread group"); }
    if tg_enclosed(c, a.recv().v(c)) { return err(c, te, "can't move to the enclosed thread group"); }
    let from = group_of(c, t.v(c));
    if is_frozen(from) { return err(c, te, "can't move from the frozen thread group"); }
    if tg_enclosed(c, from) { return err(c, te, "can't move from the enclosed thread group"); }
    th_mut(c, t.v(c)).group = a.recv().v(c);
    Ok(a.recv().v(c))
});

// ---- Mutex / Monitor --------------------------------------------------------------------------
// Owned by a fiber, as CRuby's (the ec): another fiber of the same thread does not own it.

static HELD: AtomicUsize = AtomicUsize::new(0); // locks currently owned (skips the heap walk at thread exit)
fn held_dec() { let _ = HELD.fetch_update(Relaxed, Relaxed, |n| Some(n.saturating_sub(1))); }
#[derive(Clone, Copy)]
pub struct RLock { owner: Value, count: usize, monitor: bool }   // owner: a fiber
impl RData for RLock {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.owner); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
fn lk(c: &Ctx, v: Value) -> RLock { *c.data::<RLock>(v).expect("a Mutex") }
fn lk_mut(c: &mut Ctx, v: Value) -> &mut RLock { c.data_mut::<RLock>(v).expect("a Mutex") }
#[inline]
fn cur_fiber(c: &Ctx) -> Value { crate::fiber::current(c) }
/// Mutex#dup / Monitor#dup: a fresh unlocked one.
pub fn dup_lock(c: &mut Ctx, v: Value) -> Option<Value> { let monitor = c.data::<RLock>(v)?.monitor; let k = crate::vm::real_class_of(c, v); Some(c.alloc(k, Body::Data(Box::new(RLock { owner: NIL, count: 0, monitor })))) }
pub fn alloc_lock(c: &mut Ctx, klass: Value) -> Option<Value> {
    let (km, kx) = (c.vm().c_monitor.get(), c.vm().c_mutex.get());
    let mon = km != NIL && crate::builtins::inherits(c, klass, km);
    if mon || (kx != NIL && crate::builtins::inherits(c, klass, kx)) { return Some(c.alloc(klass, Body::Data(Box::new(RLock { owner: NIL, count: 0, monitor: mon })))); }
    None
}
/// A dead thread gives its locks back (those of every fiber of it).
#[inline]
fn release_locks(c: &mut Ctx, t: Value) -> Result<(), Esc> {
    if HELD.load(Relaxed) == 0 { return Ok(()); }
    release_locks_of(c, t)
}
#[cold]
#[inline(never)]
fn release_locks_of(c: &mut Ctx, t: Value) -> Result<(), Esc> {
    let root = if t == MAIN.get(c) { crate::fiber::thread_root_of(c, crate::fiber::main_thread_fiber(c)) } else { th(c, t).fiber };
    if root == NIL { return Ok(()); }
    // each_object does not allocate: the closure's short borrows of c are the only ones
    let mut owned = vec![];
    crate::gc::each_object(|v| { if let Some(l) = c.data::<RLock>(v) { if l.owner != NIL { owned.push(v); } } });
    let mut freed = vec![];
    for v in owned { if crate::fiber::thread_root_of(c, lk(c, v).owner) == root { let l = lk_mut(c, v); l.owner = NIL; l.count = 0; held_dec(); freed.push(wkey(v)); } }
    for k in freed { wake_one(c, k)?; }
    Ok(())
}
fn acquire(c: &mut Ctx, m: Value) -> Result<(), Esc> {
    if crate::builtins::process::IN_TRAP.load(std::sync::atomic::Ordering::Relaxed) { return trap_lock_err(c); }
    let me = cur_fiber(c);
    let l = lk(c, m);
    if l.owner == me {
        if l.monitor { lk_mut(c, m).count += 1; return Ok(()); }
        return err(c, c.vm().c_thread_error.get(), "deadlock; recursive locking");
    }
    if l.owner != NIL { return crate::args::rooted(c, m, |c, m| { lock_wait(c, m)?; take_lock(c, m.get()); Ok(()) }); }
    take_lock(c, m);
    Ok(())
}
#[cold]
fn trap_lock_err(c: &mut Ctx) -> Result<(), Esc> { err(c, c.vm().c_thread_error.get(), "can't be called from trap context") }
fn take_lock(c: &mut Ctx, m: Value) {
    let me = cur_fiber(c);
    let l = lk_mut(c, m);
    l.owner = me; l.count = 1;
    HELD.fetch_add(1, Relaxed);
}
#[inline(never)]
// m in a slot: other threads run during the wait
fn lock_wait(c: &mut Ctx, m: &crate::slots::Slot) -> Result<(), Esc> {
    let o = lk(c, m.get()).owner;
    if scheduler_current(c) == NIL && !IGNORE_DEADLOCK.load(Relaxed) && crate::fiber::thread_root_of(c, o) == crate::fiber::current_thread_root(c) {
        return err(c, c.vm().c_thread_error.get(), "deadlock; lock already owned by another fiber belonging to the same thread");
    }
    th_mut(c, cur(c)).locking = m.get();
    let r = block_on_by(c, Hook::Block(m.get()), m.get(), |c| Ok(lk(c, m.get()).owner == NIL), Some(wkey(m.get())), None, true);
    th_mut(c, cur(c)).locking = NIL;
    r.map(|_| ())
}
fn release(c: &mut Ctx, m: Value) -> Result<(), Esc> {
    let l = lk(c, m);
    if l.owner == NIL { return err(c, c.vm().c_thread_error.get(), if l.monitor { "current fiber not owner" } else { "Attempt to unlock a mutex which is not locked" }); }
    if l.owner != cur_fiber(c) { return err(c, c.vm().c_thread_error.get(), if l.monitor { "current fiber not owner" } else { "Attempt to unlock a mutex which is locked by another thread/fiber" }); }
    let l = lk_mut(c, m);
    l.count -= 1;
    if l.count == 0 { l.owner = NIL; held_dec(); wake_one_on(c, m, 0)?; }
    Ok(())
}
cfa!(mx_lock, |c, _a, _b| { acquire(c, _a.recv().v(c))?; Ok(_a.recv().v(c)) });
cfa!(mx_unlock, |c, _a, _b| { release(c, _a.recv().v(c))?; Ok(_a.recv().v(c)) });
cfa!(mx_try_lock, |c, _a, _b| {
    let me = cur_fiber(c);
    let l = lk_mut(c, _a.recv().v(c));
    if l.owner == NIL { l.owner = me; l.count = 1; HELD.fetch_add(1, Relaxed); return Ok(TRUE); }
    if l.owner == me && l.monitor { l.count += 1; return Ok(TRUE); }
    Ok(FALSE)
});
cfa!(mx_locked, |c, _a, _b| { Ok(Value::bool(lk(c, _a.recv().v(c)).owner != NIL)) });
cfa!(mx_owned, |c, _a, _b| { Ok(Value::bool(lk(c, _a.recv().v(c)).owner == cur_fiber(c))) });
cfa!(mx_sync, |c, _a, b| {
    if b.is_null() { return err(c, c.vm().c_thread_error.get(), "must be called with a block"); }
    // slots: the mutex, the block's result (or the pending raise value): releasing may collect
    c.park(2, |c, p| {
        p.set(0, _a.recv().v(c));
        acquire(c, _a.recv().v(c))?;
        let r = yield_block(c, b, &[]);
        let ek = c.esc;
        p.set(1, match &r { Ok(v) => *v, Err(_) => c.esc_val });
        if lk(c, p.get(0)).owner == cur_fiber(c) { release(c, p.get(0))?; }
        match r { Ok(_) => Ok(p.get(1)), Err(e) => { c.esc = ek; c.esc_val = p.get(1); Err(e) } }
    })
});
// monitor_synchronize: rb_ensure(yield, monitor_exit), so leaving unowned raises.
cfa!(mon_sync, |c, _a, b| {
    acquire(c, _a.recv().v(c))?;
    if b.is_null() { release(c, _a.recv().v(c))?; return err(c, c.vm().c_local_jump_error.get(), "no block given"); }
    // slots: the monitor, the block's result (or the pending raise value): releasing may collect
    c.park(2, |c, p| {
        p.set(0, _a.recv().v(c));
        let r = yield_block(c, b, &[]);
        let ek = c.esc;
        p.set(1, match &r { Ok(v) => *v, Err(_) => c.esc_val });
        release(c, p.get(0))?;
        match r { Ok(_) => Ok(p.get(1)), Err(e) => { c.esc = ek; c.esc_val = p.get(1); Err(e) } }
    })
});
cfa!(mx_sleep, |c, a, _b| { a.check_argc(c, 0, 1)?; mutex_sleep(c, a.recv().v(c), a.get(0).map_or(NIL, |x| x.v(c)), NIL) });
/// time(2): CLOCK_REALTIME_COARSE's seconds (vDSO; SystemTime's conversion costs ~150 instructions a call)
fn unix_secs() -> i64 { let mut t = sys::Timespec { sec: 0, nsec: 0 }; sys::clock_gettime(5, &mut t); t.sec }
/// rb_mutex_sleep: whole seconds slept (by the clock), nil when the timeout passed. `token`: the
/// ConditionVariable waiter whose signal also ends the sleep (nil: none).
fn mutex_sleep(c: &mut Ctx, m: Value, t: Value, token: Value) -> RV {
    // slots: the mutex, the timeout, the waiter token (the wait and the re-lock collect)
    c.park(3, |c, q| {
        q.set(0, m); q.set(1, t); q.set(2, token);
        let dur = if q.get(1) != NIL { Some(crate::builtins::process::time_interval(c, q.get(1))?) } else { None };
        let beg = unix_secs();
        release(c, q.get(0))?;
        let r = sleep_wait(c, q.slot(2), q.slot(1), dur, q.slot(0)).map(Value::bool);
        let (r, waited) = crate::vm::after_cleanup(c, r, false, |c, _| relock(c, q.get(0)));
        let waited = waited?;
        if !r?.truthy() { return Ok(NIL); }
        // what arrived while re-locking (the sleep's own wait delivered the earlier ones)
        if waited { let me = cur(c); check_interrupt(c, me)?; }
        Ok(Value::fix(unix_secs() - beg))
    })
}
/// mutex_lock_uninterruptible: interrupts wait until the lock is held again. true: it waited.
fn relock(c: &mut Ctx, m: Value) -> Result<bool, Esc> {
    if lk(c, m).owner == NIL { acquire(c, m)?; return Ok(false); }
    let was = std::mem::replace(&mut th_mut(c, cur(c)).nointr, true);
    let r = acquire(c, m);
    // the current thread read again: the wait for the lock let the others run (and move it)
    th_mut(c, cur(c)).nointr = was;
    r.map(|_| true)
}
/// Mutex#sleep's wait with the lock released: until `token` is signalled, Thread#wakeup / #run, or
/// the deadline (Ok(false)).  With a scheduler: its kernel_sleep (a signal calls its unblock).
// token / t / ublocker read from the caller's slots: other threads run during the wait
fn sleep_wait(c: &mut Ctx, token: &crate::slots::Slot, t: &crate::slots::Slot, dur: Option<f64>, ublocker: &crate::slots::Slot) -> Result<bool, Esc> {
    let sch = scheduler_current(c);
    if sch != NIL && token.get() == NIL { funcall(c, sch, intern(b"kernel_sleep"), &[t.get()], std::ptr::null())?; return Ok(true); }
    th_mut(c, cur(c)).wake = false;
    let deadline = dur.map(|d| Instant::now() + secs(d));
    let hook = if sch != NIL { Hook::Sleep(t.get()) } else { Hook::None };
    let key = if token.get() == NIL { None } else { Some(wkey(token.get())) };
    block_on_by(c, hook, ublocker.get(), |c| Ok((token.get() != NIL && c.ary_get(token.get(), 0).truthy()) || std::mem::take(&mut th_mut(c, cur(c)).wake)), key, deadline, true)
}
cfa!(mon_new_cond, |c, a, b| { let f = c.str_new(b"monitor"); crate::builtins::kernel::require_feature(c, f, false)?; funcall(c, a.recv().v(c), intern(b"new_cond"), &a.vals(c), b) });
cfa!(mon_check_owner, |c, _a, _b| {
    if lk(c, _a.recv().v(c)).owner != cur_fiber(c) { return err(c, c.vm().c_thread_error.get(), "current fiber not owner"); }
    Ok(NIL)
});
// Monitor#wait_for_cond(cond, timeout): fully release, wait on cond, re-enter with the old count.
cfa!(mon_wait_for_cond, |c, a, _b| {
    // slots: the monitor, the condition variable, the timeout (the wait and the re-lock collect)
    c.park(3, |c, q| {
        q.set(0, a.recv().v(c)); q.set(1, a.arg(0).v(c)); q.set(2, a.arg(1).v(c));
        let count = lk(c, q.get(0)).count;
        let l = lk_mut(c, q.get(0));
        l.owner = NIL; l.count = 0;
        held_dec();
        wake_one_on(c, q.get(0), 0)?;
        let r = cv_wait_raw(c, q.get(1), q.get(2), q.get(0)).map(Value::bool);
        let (r, waited) = crate::vm::after_cleanup(c, r, false, |c, _| relock(c, q.get(0)));
        let waited = waited?;
        lk_mut(c, q.get(0)).count = count;
        if waited && r.is_ok() { let me = cur(c); check_interrupt(c, me)?; }
        r?;
        Ok(TRUE)
    })
});

// ---- ConditionVariable ------------------------------------------------------------------------

fn cv_waiters(c: &mut Ctx, cv: Value) -> Value {
    let w = ivar_get(c, cv, intern(b"__waiters"));
    if w != NIL { return w; }
    // the condition variable is parked while the list is made
    c.park_low(2, |c, p| {
        p.set(0, cv);
        let w = c.ary_new();
        p.set(1, w);
        ivar_set_raw(c, p.get(0), intern(b"__waiters"), p.get(1));
        p.get(1)
    })
}
/// A waiter: [signalled, thread, sleeps natively] (a Mutex; else the object's #sleep, which a signal ends by Thread#wakeup).
fn cv_token(c: &mut Ctx, w: Value, native: bool) -> Value {
    // the waiter list and the token are parked: each allocation may move them
    c.park_low(2, |c, p| {
        p.set(0, w);
        let me = cur(c);
        let token = c.ary_new_from(&[FALSE, me, Value::bool(native)]);
        p.set(1, token);
        c.ary_push(p.get(0), p.get(1));
        p.get(1)
    })
}
fn cv_untoken(c: &mut Ctx, w: Value, token: Value) { c.ary_mut(w).retain(|&x| x != token); }
/// Monitor#wait_for_cond's wait (the monitor already released).
fn cv_wait_raw(c: &mut Ctx, cv: Value, timeout: Value, mutex: Value) -> Result<bool, Esc> {
    // slots: 0 the condition variable, 1 the timeout, 2 the mutex, 3 the waiter list, 4 the token (the wait collects)
    c.park(5, |c, p| {
        p.set(0, cv); p.set(1, timeout); p.set(2, mutex);
        let dur = if p.get(1) == NIL { None } else { Some(crate::builtins::process::time_interval(c, p.get(1))?) };
        let w = cv_waiters(c, p.get(0));
        p.set(3, w);
        let token = cv_token(c, p.get(3), true);
        p.set(4, token);
        let r = sleep_wait(c, p.slot(4), p.slot(1), dur, p.slot(2));
        cv_untoken(c, p.get(3), p.get(4));
        r
    })
}
// rb_condvar_wait: mutex.sleep(timeout) while queued as a waiter.
cfa!(cv_wait, |c, a, _b| {
    a.check_argc(c, 1, 2)?;
    // slots: 0 the condition variable, 1 the mutex, 2 the timeout, 3 the waiter list, 4 the token (the wait collects)
    c.park(5, |c, p| {
        p.set(0, a.recv().v(c)); p.set(1, a.arg(0).v(c)); p.set(2, a.get(1).map_or(NIL, |x| x.v(c)));
        let native = c.data::<RLock>(p.get(1)).is_some_and(|l| !l.monitor);
        let w = cv_waiters(c, p.get(0));
        p.set(3, w);
        let token = cv_token(c, p.get(3), native);
        p.set(4, token);
        let r = if native { mutex_sleep(c, p.get(1), p.get(2), p.get(4)) } else { funcall(c, p.get(1), intern(b"sleep"), &[p.get(2)], std::ptr::null()) };
        cv_untoken(c, p.get(3), p.get(4));
        r
    })
});
/// Wake a waiter (sync_wakeup): its token, and the thread itself when it sleeps in another object's #sleep.
fn cv_wake(c: &mut Ctx, token: Value) -> Result<(), Esc> {
    c.ary_mut(token)[0] = TRUE;
    if !c.ary_get(token, 2).truthy() { let t = c.ary_get(token, 1); if !th(c, t).dead { th_mut(c, t).wake = true; kick(c, t); } }
    wake_all_on(c, token, 0)
}
cfa!(cv_signal, |c, _a, _b| {
    // the condition variable and the waiter are parked: waking runs hooks
    c.park(2, |c, p| {
        p.set(0, _a.recv().v(c));
        let w = cv_waiters(c, p.get(0));
        if c.ary_len(w) > 0 { let t = c.ary_mut(w).remove(0); p.set(1, t); cv_wake(c, p.get(1))?; }
        Ok(p.get(0))
    })
});
cfa!(cv_broadcast, |c, _a, _b| {
    // the condition variable and the snapshot are parked: waking runs hooks
    c.park(2, |c, p| {
        p.set(0, _a.recv().v(c));
        let w = cv_waiters(c, p.get(0));
        let ts = c.ary(w).to_vec();
        c.ary_mut(w).clear();
        let snap = c.ary_from_vec(ts);   // keeps the tokens alive while unblock hooks run
        p.set(1, snap);
        let mut i = 0;
        while let Some(&t) = c.ary(p.get(1)).get(i) { i += 1; cv_wake(c, t)?; }
        Ok(p.get(0))
    })
});

// ---- Queue / SizedQueue -------------------------------------------------------------------------

#[derive(Clone, Copy)]
pub struct RQueue { items: Value, head: usize, closed: bool, max: usize, waiting: usize }   // items[head..] are queued
impl RData for RQueue {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { m.visit(&mut self.items); }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}
fn qu(c: &Ctx, v: Value) -> RQueue { *c.data::<RQueue>(v).expect("a Queue") }
fn qu_mut(c: &mut Ctx, v: Value) -> &mut RQueue { c.data_mut::<RQueue>(v).expect("a Queue") }
fn q_len(c: &Ctx, q: Value) -> usize { let q = qu(c, q); c.ary_len(q.items) - q.head }
pub fn alloc_queue(c: &mut Ctx, klass: Value) -> Option<Value> {
    let k = c.vm().c_queue.get();
    if k != NIL && crate::builtins::inherits(c, klass, k) {
        // the items Array in a slot, read when the body is built (the allocation may collect first)
        return c.park(1, |c, p| {
            p.set(0, c.ary_new());
            Ok(c.alloc_with(klass, || Body::Data(Box::new(RQueue { items: p.get(0), head: 0, closed: false, max: 0, waiting: 0 }))))
        }).ok();
    }
    None
}
cfa!(q_init, |c, a, _b| {
    a.check_argc(c, 0, 1)?;
    if let Some(init) = a.get(0) {
        if !respond_to(c, init.v(c), intern(b"to_a"), true) { return type_err(c, format!("can't convert {} into Array", class_name_for_err(c, init.v(c)))); }
        let l = funcall(c, init.v(c), intern(b"to_a"), &[], std::ptr::null())?;
        if !is_array(l) { return type_err(c, format!("can't convert {} into Array ({}#to_a gives {})", class_name_for_err(c, init.v(c)), class_name_for_err(c, init.v(c)), class_name_for_err(c, l))); }
        let v = c.ary(l).to_vec();
        let items = c.ary_from_vec(v);
        let q = qu_mut(c, a.recv().v(c));
        q.items = items; q.head = 0;
    }
    Ok(NIL)
});
cfa!(sq_init, |c, a, _b| {
    let m = num_to_long(c, a.arg(0).v(c))?;
    if m <= 0 { return arg_err(c, "queue size must be positive"); }
    qu_mut(c, a.recv().v(c)).max = m as usize;
    Ok(NIL)
});
fn q_opts(c: &mut Ctx, a: &[Value]) -> Result<(bool, Option<Instant>), Esc> {
    let (pos, opts) = kw_split(c, a);
    let nb = pos.first().map(|v| v.truthy()).unwrap_or(false);
    let mut deadline = None;
    if let Some(h) = opts { if let Some(t) = hash_get_opt(c, h, sym_value("timeout"))? { if t != NIL {
        if nb { return arg_err(c, "can't set a timeout if non_block is enabled"); }
        let f = crate::builtins::numeric_methods::num2dbl(c, t)?; deadline = Some(Instant::now() + secs(f));
    } } }
    Ok((nb, deadline))
}
/// SizedQueue pushers wait on this key, poppers on the queue's address (heap addresses are 8-aligned).
fn space_key(q: Value) -> u64 { wkey(q) | 1 }
fn q_closed_err<T>(c: &mut Ctx) -> Result<T, Esc> { err(c, c.vm().c_closed_queue_error.get(), "queue closed") }
// the queue and the item parked: q_opts, the wait and the wakeups run Ruby code or other threads
cfa!(q_push, |c, a, _b| {
    c.park(2, |c, pk| {
        pk.set(0, a.recv().v(c)); pk.set(1, a.get(0).map_or(NIL, |x| x.v(c)));
        if a.is_empty() { let mx = if qu(c, pk.get(0)).max == 0 { 1 } else { 2 }; return argc_err(c, 0, 1, mx); }
        let q = qu(c, pk.get(0));
        let (mut nb, mut deadline) = (false, None);
        if a.len() > 1 {
            if q.max == 0 { return argc_err(c, a.len(), 1, 1); }
            (nb, deadline) = q_opts(c, &a.from(1).vals(c))?;
        }
        if q.closed { return q_closed_err(c); }
        if q.max > 0 && q_len(c, pk.get(0)) >= q.max {
            if nb { return err(c, c.vm().c_thread_error.get(), "queue full"); }
            qu_mut(c, pk.get(0)).waiting += 1;
            let r = block_on_by(c, Hook::Block(pk.get(0)), pk.get(0), |c| { let q = qu(c, pk.get(0)); Ok(q.closed || q_len(c, pk.get(0)) < q.max) }, Some(space_key(pk.get(0))), deadline, true);
            qu_mut(c, pk.get(0)).waiting -= 1;
            if !r? { return Ok(NIL); }
            if qu(c, pk.get(0)).closed { return q_closed_err(c); }
        }
        let items = qu(c, pk.get(0)).items;
        c.ary_push(items, pk.get(1));
        wake_one_on(c, pk.get(0), 0)?;
        Ok(pk.get(0))
    })
});
// the queue parked: q_opts, the wait and the wakeups run Ruby code or other threads
cfa!(q_pop, |c, a, _b| {
    c.park(2, |c, pk| {
        pk.set(0, a.recv().v(c));
        let (nb, deadline) = q_opts(c, &a.vals(c))?;
        if q_len(c, pk.get(0)) == 0 {
            if nb { return err(c, c.vm().c_thread_error.get(), "queue empty"); }
            if qu(c, pk.get(0)).closed { return Ok(NIL); }
            qu_mut(c, pk.get(0)).waiting += 1;
            let r = block_on_by(c, Hook::Block(pk.get(0)), pk.get(0), |c| Ok(qu(c, pk.get(0)).closed || q_len(c, pk.get(0)) > 0), Some(wkey(pk.get(0))), deadline, true);
            qu_mut(c, pk.get(0)).waiting -= 1;
            if !r? || q_len(c, pk.get(0)) == 0 { return Ok(NIL); }
        }
        // O(1): advance head; the dead prefix is dropped once it is the larger half
        let RQueue { items, head, .. } = qu(c, pk.get(0));
        let v = c.ary_mut(items);
        let x = std::mem::replace(&mut v[head], NIL);
        let head = head + 1;
        let head = if head == v.len() { v.clear(); 0 } else if head >= 64 && head * 2 >= v.len() { v.drain(..head); 0 } else { head };
        let q = qu_mut(c, pk.get(0));
        q.head = head;
        // the item in a slot while a pusher is woken
        if q.max > 0 { pk.set(1, x); wake_one_on(c, pk.get(0), 1)?; return Ok(pk.get(1)); }
        Ok(x)
    })
});
cfa!(q_size, |c, _a, _b| { Ok(Value::fix(q_len(c, _a.recv().v(c)) as i64)) });
cfa!(q_empty, |c, _a, _b| { Ok(Value::bool(q_len(c, _a.recv().v(c)) == 0)) });
cfa!(q_clear, |c, _a, _b| { let items = qu(c, _a.recv().v(c)).items; c.ary_mut(items).clear(); qu_mut(c, _a.recv().v(c)).head = 0; wake_all_on(c, _a.recv().v(c), 1)?; Ok(_a.recv().v(c)) });
cfa!(q_close, |c, _a, _b| { qu_mut(c, _a.recv().v(c)).closed = true; wake_all_on(c, _a.recv().v(c), 0)?; wake_all_on(c, _a.recv().v(c), 1)?; Ok(_a.recv().v(c)) });
cfa!(q_closed, |c, _a, _b| { Ok(Value::bool(qu(c, _a.recv().v(c)).closed)) });
cfa!(q_num_waiting, |c, _a, _b| { Ok(Value::fix(qu(c, _a.recv().v(c)).waiting as i64)) });
cfa!(q_freeze, |c, _a, _b| { type_err(c, format!("cannot freeze #<{}:0x{:016x}>", class_path(c, real_class_of(c, _a.recv().v(c))), _a.recv().v(c).raw())) });
cfa!(sq_max, |c, _a, _b| { Ok(Value::fix(qu(c, _a.recv().v(c)).max as i64)) });
cfa!(sq_set_max, |c, a, _b| {
    let m = num_to_long(c, a.arg(0).v(c))?;
    if m <= 0 { return arg_err(c, "queue size must be positive"); }
    qu_mut(c, a.recv().v(c)).max = m as usize;
    wake_all_on(c, a.recv().v(c), 1)?;
    Ok(a.arg(0).v(c))
});

/// Boot: Thread and the main thread.
pub fn init(c: &mut Ctx) {
    let vmr = c.vm();
    let ob = vmr.c_object.get();
    let th = define_class(c, "Thread", ob);
    class_set_alloc(c, th, AllocKind::None);
    vmr.c_thread.set(th);
    let list = c.alloc(vmr.c_array.get(), Body::Array(crate::avec::AVec::new()));
    LIST.set_vm(vmr, list);
    let main = c.park(2, |c, p| {
        p.set(0, c.hash_new());
        p.set(1, c.hash_new());
        Ok(c.alloc_with(th, || { let mut r = RThread::blank(p.get(0), p.get(1)); r.started = true; r.inited = true; Body::Data(Box::new(r)) }))
    }).expect("boot: a park");
    MAIN.set_vm(vmr, main);
    CURRENT.set_vm(vmr, main);
    let kill = new_class(c, vmr.c_exception.get());
    C_KILL.set_vm(vmr, kill);
    let fatal = new_class(c, vmr.c_exception.get());
    name_class(c, fatal, ob, intern(b"fatal"));
    C_FATAL.set_vm(vmr, fatal);
    let ds = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_singleton_cfunc(c, th, n, f, a);
    ds(c, "new", th_s_new, -1); ds(c, "start", th_s_start, -1); ds(c, "fork", th_s_start, -1); ds(c, "current", th_current, 0); ds(c, "main", th_main, 0); ds(c, "list", th_list, 0);
    ds(c, "pass", th_pass, 0); ds(c, "stop", th_stop, 0); ds(c, "kill", th_s_kill, 1); ds(c, "exit", th_s_exit, 0);
    ds(c, "abort_on_exception", |_c, _s, _a, _b| Ok(Value::bool(ABORT_ALL.load(Relaxed))), 0);
    ds(c, "abort_on_exception=", |_c, _s, a, _b| { ABORT_ALL.store(a[0].get().truthy(), Relaxed); Ok(a[0].get()) }, 1);
    ds(c, "report_on_exception", |_c, _s, _a, _b| Ok(Value::bool(REPORT_ALL.load(Relaxed))), 0);
    ds(c, "report_on_exception=", |_c, _s, a, _b| { REPORT_ALL.store(a[0].get().truthy(), Relaxed); Ok(a[0].get()) }, 1);
    ds(c, "handle_interrupt", th_s_handle_interrupt, -1);
    ds(c, "pending_interrupt?", |c, s0, a, _b| { let t = cur(c); pending_interrupt_p(c, t, &crate::args::Args::of_slots(s0, a).vals(c)) }, -1);
    let d = |c: &mut Ctx, n: &str, f: CFunc, a: i32| define_cfunc(c, th, n, f, a);
    define_private_cfunc(c, th, "initialize", th_initialize, -1);
    TH_INIT.store(lookup_method(c, th, crate::symbol::s::initialize) as usize, Relaxed);
    d(c, "join", th_join, -1); d(c, "value", th_value, 0); d(c, "[]", th_aref, 1); d(c, "[]=", th_aset, 2); d(c, "key?", th_key_p, 1); d(c, "keys", th_keys, 0);
    d(c, "thread_variable_get", th_tv_get, 1); d(c, "thread_variable_set", th_tv_set, 2); d(c, "thread_variable?", th_tv_p, 1); d(c, "thread_variables", th_tvs, 0);
    d(c, "alive?", th_alive, 0); d(c, "stop?", th_stop_p, 0); d(c, "status", th_status, 0); d(c, "to_s", th_inspect, 0); crate::builtins::object::alias_builtin(c, th, "inspect", "to_s");
    d(c, "name", th_name, 0); d(c, "name=", th_set_name, 1); d(c, "kill", th_kill, 0); d(c, "terminate", th_kill, 0); d(c, "exit", th_kill, 0); d(c, "raise", th_raise, -1);
    d(c, "wakeup", th_wakeup, 0); d(c, "run", th_run, 0); d(c, "report_on_exception", th_report, 0); d(c, "report_on_exception=", th_set_report, 1);
    d(c, "abort_on_exception", th_abort, 0); d(c, "abort_on_exception=", th_set_abort, 1); d(c, "group", th_group, 0);
    d(c, "priority", th_priority, 0); d(c, "priority=", th_set_priority, 1);
    d(c, "backtrace", |c, s, a, _b| th_backtrace(c, s.get(), &crate::args::Args::of_slots(s, a).vals(c), false), -1); d(c, "backtrace_locations", |c, s, a, _b| th_backtrace(c, s.get(), &crate::args::Args::of_slots(s, a).vals(c), true), -1);
    // as under CRuby's M:N scheduler: only the running thread is on a native thread
    d(c, "native_thread_id", |c, s, _a, _b| { thr(c, s.get())?; Ok(if s.get() == cur(c) { Value::fix(crate::builtins::sys::getpid() as i64) } else { NIL }) }, 0);
    d(c, "pending_interrupt?", |c, s, a, _b| { thr(c, s.get())?; pending_interrupt_p(c, s.get(), &crate::args::Args::of_slots(s, a).vals(c)) }, -1);
    d(c, "fetch", th_fetch, -1);
    for n in ["Mutex", "Queue", "SizedQueue", "ConditionVariable"] { crate::builtins::prelude::lazy_const(c, th, n, "saruby/sync"); crate::builtins::prelude::lazy_const(c, ob, n, "saruby/sync"); }
    crate::builtins::prelude::lazy_const(c, ob, "Monitor", "saruby/sync");
    crate::builtins::prelude::lazy_const(c, ob, "ThreadGroup", "saruby/sync");
}
/// Thread#backtrace / #backtrace_locations: the current thread's, or a parked thread's own frames.
fn th_backtrace(c: &mut Ctx, t: Value, a: &[Value], locs: bool) -> RV {
    c.park(1, |c, p| { p.set(0, t); th_backtrace_in(c, p.slot(0), a, locs) })
}
// the thread read from its slot after the range argument is converted (Ruby code may run there)
fn th_backtrace_in(c: &mut Ctx, ts: &crate::slots::Slot, a: &[Value], locs: bool) -> RV {
    thr(c, ts.get())?;
    let (start, len) = if a.is_empty() { (0, None) } else {
        let size = |c: &mut Ctx| {
            if ts.get() == cur(c) { return backtrace_locs_n(c, 0, None).map_or(0, |v| v.len()); }
            let r = th(c, ts.get());
            let f = if r.inner != NIL { r.inner } else { r.fiber };
            if f == NIL { return 0; }
            crate::fiber::suspended_backtrace(c, f, 0, None).flatten().map_or(0, |v| v.len())
        };
        let Some(r) = crate::builtins::exception::caller_range(c, a, size)? else { return Ok(NIL) };
        r
    };
    let r = th(c, ts.get());
    if r.dead { return Ok(NIL); }
    let lines = if ts.get() == cur(c) { backtrace_locs_n(c, start, len) } else {
        let f = if r.inner != NIL { r.inner } else { r.fiber };
        if f == NIL { return Ok(c.ary_new()); }
        match crate::fiber::suspended_backtrace(c, f, start, len) { Some(l) => l, None => return Ok(c.ary_new()) }
    };
    let Some(lines) = lines else { return Ok(NIL) };
    if locs { return Ok(crate::builtins::exception::locations_from_locs(c, lines)); }
    c.ary_of_new_strs(lines.into_iter().map(|l| l.to_string()))
}
/// ThreadGroup, Mutex, Monitor, Queue, SizedQueue, ConditionVariable (the "saruby/sync" feature).
pub fn init_sync(c: &mut Ctx) {
    if c.vm().c_mutex.get() != NIL { return; }
    let (ob, th) = (c.vm().c_object.get(), c.vm().c_thread.get());
    let tg = define_class(c, "ThreadGroup", ob);
    let dg = new_object(c, tg);
    const_set(c, tg, intern(b"Default"), dg);
    TG_DEFAULT.set(c, dg);
    define_cfunc(c, tg, "list", tg_list, 0);
    define_cfunc(c, tg, "add", tg_add, 1);
    define_cfunc(c, tg, "enclose", |c, s, _a, _b| { ivar_set_raw(c, s.get(), intern(b"__enclosed"), TRUE); Ok(s.get()) }, 0);
    define_cfunc(c, tg, "enclosed?", |c, s, _a, _b| Ok(Value::bool(tg_enclosed(c, s.get()))), 0);
    // Mutex / Monitor
    let mx = define_class_under(c, th, "Mutex", ob);
    class_set_alloc(c, mx, AllocKind::None);
    const_set(c, ob, intern(b"Mutex"), mx);
    c.vm().c_mutex.set(mx);
    define_private_cfunc(c, mx, "initialize", |_c, _s, _a, _b| Ok(NIL), 0);
    let mon = define_class(c, "Monitor", ob);
    class_set_alloc(c, mon, AllocKind::None);
    c.vm().c_monitor.set(mon);
    for (k, pre) in [(mx, ""), (mon, "mon_")] {
        define_cfunc(c, k, "synchronize", if k == mon { mon_sync } else { mx_sync }, 0);
        define_cfunc(c, k, &format!("{}locked?", pre), mx_locked, 0);
        define_cfunc(c, k, &format!("{}owned?", pre), mx_owned, 0);
    }
    define_cfunc(c, mx, "lock", mx_lock, 0); define_cfunc(c, mx, "unlock", mx_unlock, 0); define_cfunc(c, mx, "try_lock", mx_try_lock, 0); define_cfunc(c, mx, "sleep", mx_sleep, -1);
    define_cfunc(c, mon, "enter", mx_lock, 0); define_cfunc(c, mon, "exit", mx_unlock, 0); define_cfunc(c, mon, "try_enter", mx_try_lock, 0);
    define_cfunc(c, mon, "new_cond", mon_new_cond, 0);
    define_cfunc(c, mon, "mon_synchronize", mon_sync, 0); define_cfunc(c, mon, "mon_check_owner", mon_check_owner, 0); define_cfunc(c, mon, "wait_for_cond", mon_wait_for_cond, 2);
    // Queue / SizedQueue / ConditionVariable
    let q = define_class_under(c, th, "Queue", ob);
    class_set_alloc(c, q, AllocKind::None);
    const_set(c, ob, intern(b"Queue"), q);
    c.vm().c_queue.set(q);
    define_private_cfunc(c, q, "initialize", q_init, -1);
    define_cfunc(c, q, "push", q_push, -1); define_cfunc(c, q, "pop", q_pop, -1); define_cfunc(c, q, "length", q_size, 0);
    for (n, o) in [("<<", "push"), ("enq", "push"), ("shift", "pop"), ("deq", "pop"), ("size", "length")] { crate::builtins::object::alias_builtin(c, q, n, o); }
    define_cfunc(c, q, "empty?", q_empty, 0); define_cfunc(c, q, "clear", q_clear, 0); define_cfunc(c, q, "close", q_close, 0); define_cfunc(c, q, "closed?", q_closed, 0);
    define_cfunc(c, q, "num_waiting", q_num_waiting, 0); define_cfunc(c, q, "freeze", q_freeze, 0);
    define_cfunc(c, q, "marshal_dump", cant_dump, 0);
    let sq = define_class_under(c, th, "SizedQueue", q);
    const_set(c, ob, intern(b"SizedQueue"), sq);
    define_private_cfunc(c, sq, "initialize", sq_init, 1);
    // own entries in CRuby (and frames labelled SizedQueue)
    // one cache clear for all: a define after boot costs a full clear
    let mut ents: Vec<(Sym, *const MethodEntry)> = vec![];
    for (n, f, ar, als) in [("push", q_push as CFunc, -1, &["<<", "enq"][..]), ("pop", q_pop as CFunc, -1, &["shift", "deq"][..]),
                            ("clear", q_clear as CFunc, 0, &[][..]), ("close", q_close as CFunc, 0, &[][..]), ("num_waiting", q_num_waiting as CFunc, 0, &[][..]),
                            ("max", sq_max as CFunc, 0, &[][..]), ("max=", sq_set_max as CFunc, 1, &[][..])] {
        let s = intern(n.as_bytes());
        ents.push((s, new_me(s, sq, VISI_PUBLIC, MKind::Cfunc(f, ar))));
        // an alias keeps the original name (CRuby's frame label) and records its own
        for a in als { let a = intern(a.as_bytes()); let me = new_me(s, sq, VISI_PUBLIC, MKind::Cfunc(f, ar)); c.vm().alias_names.borrow_mut().insert(me as usize, a); ents.push((a, me)); }
    }
    define_methods_me(c, sq, &ents);
    let cv = define_class_under(c, th, "ConditionVariable", ob);
    const_set(c, ob, intern(b"ConditionVariable"), cv);
    define_cfunc(c, cv, "wait", cv_wait, -1); define_cfunc(c, cv, "signal", cv_signal, 0); define_cfunc(c, cv, "broadcast", cv_broadcast, 0);
    define_cfunc(c, cv, "marshal_dump", cant_dump, 0);
    define_private_cfunc(c, cv, "initialize", |_c, _s, _a, _b| Ok(NIL), 0);
}
cfa!(cant_dump, |c, _a, _b| { let k = class_path(c, real_class_of(c, _a.recv().v(c))); type_err(c, format!("can't dump {}", k)) });
