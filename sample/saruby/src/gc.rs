// saruby's binding to the ASTrust GC framework (runtime/gc, docs/gc.md): the heap
// instance, the backend choice, and what the collector asks of the language —
// roots (vm.rs, fiber.rs), the edges of an object, finalization.
//
// Roots today: heap objects and the VM value stacks (docs/gc_moving.md 12.2) are
// traced exactly; the machine stacks (with the callee-saved registers) are
// ambiguous roots, so nothing they point at can move.
//
// Rule for Rust code: a Value may live in locals/registers freely, but never only
// in a Rust heap buffer (Vec<Value> etc.) across an allocation — use a Ruby Array.
// (The body passed to `alloc` is the exception: its values are roots during that call.)
use crate::astrust_gc::{self as rt, Gc, GcLang};
pub use crate::astrust_gc::{EdgeVisitor, GcHeader, RootVisitor, WeakVisitor};
use crate::heap::{obj_flags, obj_klass};
use crate::object::*;
use crate::value::*;
use crate::vm::Ctx;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The language binding is the context that allocates or collects: the collector scans that
/// context through the caller's borrow.
pub type Saruby = Ctx;

#[cfg(all(not(feature = "gc-bitmap"), not(feature = "gc-copy"), not(feature = "gc_check")))]
pub type Backend = rt::mark_sweep::MarkSweep<Saruby>;
// make FEATURES=gc_check: quarantine + poison, and precise zones (docs/gc_moving.md 2.5, 11)
#[cfg(all(not(feature = "gc-bitmap"), not(feature = "gc-copy"), feature = "gc_check"))]
pub type Backend = rt::mark_sweep::MarkSweep<Saruby, true>;
// make GC=copy (docs/gc_moving.md 6); with FEATURES=gc_check: PURGE on, dead non-moving slots poisoned
#[cfg(all(feature = "gc-copy", not(feature = "gc-copy-gen"), not(feature = "gc_check")))]
pub type Backend = rt::copy::Copy<Saruby>;
#[cfg(all(feature = "gc-copy", not(feature = "gc-copy-gen"), feature = "gc_check"))]
pub type Backend = rt::copy::Copy<Saruby, true>;
// make GC=copy_gen (docs/gc_moving.md 14).  heap.rs's accessors run the write barrier (`wb`) and the minor
// collection roots only the remembered old objects (GcLang::WRITE_BARRIERS); ARO_GC_REMEMBER_ALL=1 is the stand-in.
#[cfg(all(feature = "gc-copy-gen", not(feature = "gc_check")))]
pub type Backend = rt::copy_gen::CopyGen<Saruby>;
#[cfg(all(feature = "gc-copy-gen", feature = "gc_check"))]
pub type Backend = rt::copy_gen::CopyGen<Saruby, true>;
#[cfg(feature = "gc-bitmap")]
pub type Backend = rt::mark_bitmap::MarkBitmap<Saruby>;

pub type Heap = Gc<Saruby, Backend>;
/// What `RData::visit` receives (object-safe form of the visitor; ambiguous words for fiber stacks).
pub type Visitor<'a> = dyn RootVisitor<Saruby> + 'a;

static mut HEAP: Option<Heap> = None;
static STACK_BASE: AtomicUsize = AtomicUsize::new(0);
static STRESS: AtomicUsize = AtomicUsize::new(0);

// `heap(&mut Scope)`: the temporary Scope ends with the statement, so no `&mut Heap` outlives it.
// None nests: the collector's callbacks call no gc.rs function (asserted in debug builds).
struct Scope;

#[cfg(debug_assertions)]
static IN_HEAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(debug_assertions)]
impl Drop for Scope { fn drop(&mut self) { IN_HEAP.store(false, Relaxed); } }

#[inline(always)]
fn heap(_: &mut Scope) -> &mut Heap {
    #[cfg(debug_assertions)]
    assert!(!IN_HEAP.swap(true, Relaxed), "gc: nested heap borrow");
    // SAFETY: init runs first; one borrow at a time (above)
    unsafe { (*&raw mut HEAP).as_mut().unwrap_unchecked() }
}

/// Top of the main machine stack.
#[inline(always)]
pub fn stack_base() -> usize { STACK_BASE.load(Relaxed) }

static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
/// Seconds from process start to `t` (GC::Profiler's invoke time).
pub fn since_start(t: std::time::Instant) -> f64 { t.saturating_duration_since(*START.get_or_init(std::time::Instant::now)).as_secs_f64() }

pub fn init(stack_base: usize) {
    START.get_or_init(std::time::Instant::now);
    unsafe { HEAP = Some(Heap::new()); }
    STACK_BASE.store(stack_base, Relaxed);
    // ASTRO_GC_STRESS: the name ASTro's runtime reads (N > 1: every N-th allocation; anything else: every one)
    if let Ok(s) = std::env::var("SARUBY_GC_STRESS").or_else(|_| std::env::var("ASTRO_GC_STRESS")) { STRESS.store(s.parse().unwrap_or(1).max(1), Relaxed); }
    #[cfg(feature = "gc-copy")]
    if std::env::var_os("ASTRO_GC_BANNER").is_some() {
        let mut s = Scope;
        let b = heap(&mut s).backend();
        eprintln!("saruby gc={} threshold_min={} purge={} stress={} precise_all={}", backend_name_of(), b.threshold(), b.purge(), STRESS.load(Relaxed), precise_all());
        #[cfg(feature = "gc-copy-gen")]
        eprintln!("saruby gc={} young={} promote_age={} remember_all={}", backend_name_of(), b.young_bytes(), b.promote_age(), b.remember_all());
    }
}

/// The VM has booted: SARUBY_GC_STRESS=n (collect at every n-th allocation) takes effect.
pub fn booted() {
    #[cfg(feature = "gc_check")] { let _ = rt::arena::DIE_NOTE.set(who::note); rt::sched::init_from_env(); } heap(&mut Scope).set_stress(STRESS.load(Relaxed)); }

#[inline]
pub fn malloc_increase(n: usize) { heap(&mut Scope).account_external(n); }

/// Allocate an object by `c` (Ctx::alloc).  May run a GC, which scans `c` through this borrow:
/// every live Value must be reachable from the machine stack, the VM value stack, the heap, or `body`.
#[inline(always)]
pub fn alloc(c: &mut Ctx, klass: Value, body: Body) -> Value { alloc_by(c, klass, body) }
#[inline(always)]
pub fn alloc_with(c: &mut Ctx, klass: Value, make: impl FnOnce() -> Body) -> Value { alloc_with_by(c, klass, 0, make) }
#[inline(always)]
pub fn alloc_with_flags(c: &mut Ctx, klass: Value, flags: u32, make: impl FnOnce() -> Body) -> Value { alloc_with_by(c, klass, flags, make) }

/// Backend-specific counters for the --verbose exit line.
pub fn backend_note() -> String {
    #[cfg(feature = "gc-copy")]
    {
        let vm = crate::vm::vm();
        let held = format!(" node_values={} frozen_lits={} symproc={} sym_names={} enc_objs={}", vm.node_values.borrow().len(), vm.frozen_lits.borrow().len(),
                           vm.symproc_cache.borrow().len(), vm.sym_names.borrow().len(), vm.enc_objs.borrow().len());
        let mut s = Scope; let b = heap(&mut s).backend();
        #[cfg(feature = "gc-copy-gen")]
        let held = format!("{held} minor={} major={} promoted={} young={} remembered={}", b.minors, b.majors, b.promoted, b.young_bytes(), b.remembered());
        return format!(" fixed_pages={} pinned_pages={} purge={}{held}", b.fixed_pages(), b.pinned_pages, b.purge());
    }
    #[cfg(not(feature = "gc-copy"))]
    String::new()
}

#[cfg(feature = "gc-copy")]
fn backend_name_of() -> &'static str { <Backend as rt::GcBackend<Saruby>>::NAME }

/// Allocate in the non-moving space (docs/gc_moving.md 4): the address is held outside visited slots.
pub fn alloc_fixed(c: &mut Ctx, klass: Value, body: Body) -> Value {
    let p = heap(&mut Scope).alloc_fixed(c, move || RObj { klass, flags: 0, gc: GcHeader::new(), body });
    <Saruby as GcLang>::from_object(p)
}

/// `v`, just made and referred to only by the caller, in the non-moving space: a node or a cache is to hold
/// it by address (docs/gc_moving.md 13.4).  Under a moving backend it is copied there once; otherwise `v`.
/// Not for kinds whose payload holds the object's own address (a Proc's block).
/// The caller guarantees `v` is fresh: made by an allocation in the same function (str_new_enc, range_new,
/// big_to_value, regexp_alloc, alloc), nothing but flag setting in between, not yet stored in a slot, frame,
/// table or handed to Ruby code (rt.rs srb_fstr / srb_regex_lit / srb_dregex_once / lit_fill (srb_lit_load) / srb_range_lit /
/// defined_str, String#-@, marshal interned_str, Symbol#name, Encoding init).  Under gc_check the husk left
/// behind is poisoned like a dead slot: a stale use faults on its class.
#[inline(always)]
pub fn fixed(c: &mut Ctx, v: Value) -> Value {
    #[cfg(feature = "gc-copy")]
    { to_fixed(c, v) }
    #[cfg(not(feature = "gc-copy"))]
    { let _ = c; v }
}

#[cfg(feature = "gc-copy")]
#[cold]
#[inline(never)]
fn to_fixed(c: &mut Ctx, v: Value) -> Value {
    let Some(p) = <Saruby as GcLang>::as_object(v) else { return v };
    if heap(&mut Scope).backend().is_fixed(p) { return v; }
    debug_assert!(!matches!(c.body_of(v), Body::Proc(_) | Body::Env(..) | Body::Class(_)));
    // the husk left behind owns nothing, has no class (ObjectSpace skips it) and no side-table flag
    let (klass, flags) = (obj_klass(v), obj_flags(v));
    let body = std::mem::replace(c.body_mut_of(v), Body::Free(std::ptr::null_mut()));
    crate::heap::obj_set_klass(v, husk_klass());
    crate::heap::obj_clear_flags(v, flags);
    let n = heap(&mut Scope).alloc_fixed(c, move || RObj { klass, flags, gc: GcHeader::new(), body });
    if flags & (FL_EXIVAR | FL_TRACED | FL_HAS_ID) != 0 { rekey(p.as_ptr() as usize, n.as_ptr() as usize, flags); }
    <Saruby as GcLang>::from_object(n)
}

// A husk's class: nil, or under gc_check the PROT_NONE poison (scan_edges and each_object skip it).
#[cfg(feature = "gc-copy")]
#[inline(always)]
fn husk_klass() -> Value {
    #[cfg(feature = "gc_check")] { poison_klass() }
    #[cfg(not(feature = "gc_check"))] { NIL }
}

/// `v` is in the non-moving space (always true unless the backend moves objects).
#[inline(always)]
pub fn is_fixed(v: Value) -> bool {
    #[cfg(feature = "gc-copy")]
    { <Saruby as GcLang>::as_object(v).is_none_or(|p| heap(&mut Scope).backend().is_fixed(p)) }
    #[cfg(not(feature = "gc-copy"))]
    { let _ = v; true }
}

#[inline]
fn alloc_by(c: &mut Ctx, klass: Value, body: Body) -> Value {
    // classes do not move: caches and baked code hold their addresses
    #[cfg(feature = "gc-copy")]
    if matches!(body, Body::Class(_)) { return alloc_fixed(c, klass, body); }
    let p = heap(&mut Scope).alloc(c, move || RObj { klass, flags: 0, gc: GcHeader::new(), body });
    // SAFETY: the object just allocated
    unsafe { Value::from_ptr(p.as_ptr()) }
}

/// alloc, with the body built by `make` once the slot is known: a body built first and passed
/// in sits on the stack and is copied with wide loads its narrow stores cannot forward to.
/// The closure is inlined on the cold path too: called out of line there, its captures were stored
/// to the stack ahead of the free-list test on the hot path (str +1.4 %, trial 2026-11-25 session 3).
#[inline(always)]
fn alloc_with_by(c: &mut Ctx, klass: Value, flags: u32, make: impl FnOnce() -> Body) -> Value {
    let p = heap(&mut Scope).alloc(c, #[inline(always)] move || RObj { klass, flags, gc: GcHeader::new(), body: make() });
    // SAFETY: the object just allocated
    unsafe { Value::from_ptr(p.as_ptr()) }
}

/// GC.start: a full collection, GC.disable or not (as CRuby: GC.disable stops only the automatic ones).
pub fn collect(c: &mut Ctx) { heap(&mut Scope).collect(c); }

/// A collection the runtime asks for (as an allocation would), unless GC.disable is in effect.
pub fn collect_auto(c: &mut Ctx) {
    // the condition's Scope ends before the block
    if !heap(&mut Scope).ctl.disabled() { collect(c); }
}

/// Collections so far.
pub fn collections() -> usize { heap(&mut Scope).ctl.collections() }
/// Minor collections so far.
pub fn minor_collections() -> usize { heap(&mut Scope).ctl.minor_collections() }
/// Time spent collecting.
pub fn total_time() -> std::time::Duration { heap(&mut Scope).ctl.time() }
/// Slot counts (GC.stat, ObjectSpace.count_objects).
pub fn stats() -> rt::HeapStats { heap(&mut Scope).stats() }
pub fn backend_name() -> &'static str { heap(&mut Scope).backend_name() }
/// GC.disable / GC.enable: the previous state.
pub fn set_disabled(d: bool) -> bool { heap(&mut Scope).set_disabled(d) }

/// GC.stress=: collect at every allocation (0: off; SARUBY_GC_STRESS's n is replaced).
pub fn set_stress(n: usize) { heap(&mut Scope).set_stress(n); }
/// GC::Profiler.enable / .disable (records are dropped when disabled).
pub fn set_profile(on: bool) {
    let mut s = Scope;
    let h = heap(&mut s);
    if on != h.ctl.profile.is_some() { h.ctl.profile = if on { Some(vec![]) } else { None }; }
}
/// GC::Profiler records: None while disabled.
pub fn profile_records() -> Option<Vec<rt::GcRecord>> { heap(&mut Scope).ctl.profile.clone() }
pub fn profile_clear() { if let Some(r) = &mut heap(&mut Scope).ctl.profile { r.clear(); } }

/// GC.start(full_mark: false), GC.disable or not.
pub fn collect_minor(c: &mut Ctx) { heap(&mut Scope).collect_minor(c); }

/// Store `v` into `slot`, a reference slot of heap object `holder`, with the write barrier.
/// Unused: saruby's stores go through heap.rs's accessors, which call `wb` (docs/gc_moving.md 14.6).
#[inline(always)]
pub fn store(holder: Value, slot: &mut Value, v: Value) {
    debug_assert!(holder.is_heap());
    live_store(holder, v, "gc::store: the holder or the new value");
    // SAFETY: a heap Value is a non-null object pointer
    heap(&mut Scope).store(unsafe { NonNull::new_unchecked(holder.ptr()) }, slot, v);
}

/// Write barrier: `holder`'s payload is about to be written (docs/gc_moving.md 14.6).  Empty unless the backend is
/// generational.
#[inline(always)]
pub fn wb(holder: Value) {
    live(holder, "write barrier: the holder");
    #[cfg(feature = "gc-copy-gen")]
    if let Some(p) = <Saruby as GcLang>::as_object(holder) { if Heap::barrier_wanted(p) { wb_slow(p) } }
    #[cfg(not(feature = "gc-copy-gen"))]
    let _ = holder;
}

/// `wb` for a store of `x` only: an immediate adds no old-to-young edge.  One branch (a `&`, not `&&`): two
/// branches mispredicted twice as often in fannkuch (B5 trial).
#[inline(always)]
pub fn wb_for(holder: Value, x: Value) {
    live(holder, "write barrier: the holder");
    #[cfg(feature = "gc-copy-gen")]
    if let Some(p) = <Saruby as GcLang>::as_object(holder) { if x.is_heap() & Heap::barrier_wanted(p) { wb_slow(p) } }
    #[cfg(not(feature = "gc-copy-gen"))]
    let _ = (holder, x);
}

/// `wb` for a holder known to be a heap object.
#[inline(always)]
pub fn wb_obj(holder: NonNull<RObj>) {
    #[cfg(feature = "gc-copy-gen")]
    if Heap::barrier_wanted(holder) { wb_slow(holder) }
    #[cfg(not(feature = "gc-copy-gen"))]
    let _ = holder;
}

// Inside a collection (the finalizer queue) the heap is borrowed by the collector: sweep_weak applies the barrier.
#[cfg(feature = "gc-copy-gen")]
static IN_GC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[cfg(feature = "gc-copy-gen")]
thread_local! { static WB_DEFERRED: std::cell::RefCell<Vec<NonNull<RObj>>> = const { std::cell::RefCell::new(Vec::new()) }; }

#[cfg(feature = "gc-copy-gen")]
#[cold]
#[inline(never)]
fn wb_slow(p: NonNull<RObj>) {
    if IN_GC.load(Relaxed) { WB_DEFERRED.with_borrow_mut(|d| d.push(p)); return; }
    heap(&mut Scope).barrier_holder(p);
}

/// Call `GcLang::allocated` (objspace's allocation tracer) for every allocation, or stop.
pub fn set_alloc_hook(on: bool) { heap(&mut Scope).set_alloc_hook(on); }

// Heap references in visiting order, once each; ambiguous words are left out.
struct Collect(Vec<Value>);
impl EdgeVisitor<Saruby> for Collect {
    fn visit(&mut self, s: &mut Value) { if s.is_heap() && !self.0.contains(s) { self.0.push(*s); } }
}
impl RootVisitor<Saruby> for Collect { fn visit_ambiguous(&mut self, _: &[usize]) {} }

/// The exact roots (ObjectSpace.reachable_objects_from_root, dump_all): machine stacks are not resolved.
pub fn exact_roots(c: &mut Ctx) -> Vec<Value> {
    let mut col = Collect(vec![]);
    crate::vm::visit_roots(&mut col, c);
    col.0
}

/// The objects `v` refers to (ObjectSpace.reachable_objects_from): what marking would visit, once each.
pub fn reachable_from(c: &mut Ctx, v: Value) -> Vec<Value> {
    let mut col = Collect(vec![]);
    let (mut k, fl) = (obj_klass(v), obj_flags(v));
    col.visit(&mut k);
    if fl & FL_EXIVAR != 0 { visit_gen_ivars(v.raw() as usize, &mut col); }
    // a weak table's entries are not references
    if fl & (FL_WEAK_KEYS | FL_WEAK_VALS) == 0 { scan_body(c.body_mut_of(v), &mut col); }
    col.0
}

/// Iterate live objects (ObjectSpace.each_object).  `f` must not allocate objects.
pub fn each_object(mut f: impl FnMut(Value)) {
    // the backend enumerates allocated objects (GcLang::from_object's contract)
    #[cfg(not(all(feature = "gc-copy", feature = "gc_check")))]
    heap(&mut Scope).each_object(|p| f(<Saruby as GcLang>::from_object(p)));
    // gc::fixed's husks (their class is the poison) are left out
    #[cfg(all(feature = "gc-copy", feature = "gc_check"))]
    heap(&mut Scope).each_object(|p| { let v = <Saruby as GcLang>::from_object(p); if obj_klass(v) != poison_klass() { f(v) } });
}

/// Values held by thread_locals (docs/gc_moving.md 3).  Out of line and in this file, not vm.rs: placed
/// there, it changed register allocation in vm.rs's `make_env` (closures +0.47 %, trial session 3).
#[inline(never)]
pub(crate) fn visit_tls_roots(m: &mut Visitor) {
    crate::vm::visit_zsuper(m);
    crate::visit_orig_err(m);
    crate::builtins::kernel::visit_roots(m);
    crate::builtins::object::visit_roots(m);
    crate::builtins::zlib::visit_roots(m);
}

// Generic ivars (objects without an ivar table of their own) live in a side table keyed by
// address.  Rare, so kept out of the mark and sweep loops.
#[cold]
#[inline(never)]
fn visit_gen_ivars<V: EdgeVisitor<Saruby>>(addr: usize, v: &mut V) {
    if let Some(iv) = crate::vm::vm().gen_ivars.borrow_mut().get_mut(&addr) {
        for (_, x) in iv.iter_mut() { v.visit(x); }
    }
}

thread_local! {
    // the weak tables marked by the collection running (scan_edges), pruned by sweep_weak
    static WEAK_SEEN: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
}

// The edges behind rare flags: generic ivars, a weak table (true: the body is not to be scanned).
#[cold]
#[inline(never)]
fn rare_edges<V: RootVisitor<Saruby>>(o: &mut RObj, v: &mut V) -> bool {
    if o.flags & FL_EXIVAR != 0 { visit_gen_ivars(o as *mut RObj as usize, v); }
    if o.flags & (FL_WEAK_KEYS | FL_WEAK_VALS) == 0 { return false; }
    let Body::Hash(h) = &mut o.body else { return false };
    // a generational backend keeps the table remembered: its weak slots are not shown to it
    v.keep_remembered();
    v.visit(&mut h.default); v.visit(&mut h.default_proc);
    if o.flags & FL_WEAK_VALS == 0 { for e in &mut h.entries { v.visit(&mut e.val); } }
    let t = <Saruby as GcLang>::from_object(NonNull::from(o));
    WEAK_SEEN.with_borrow_mut(|w| w.push(t));
    true
}

// A moved object's entries in the address-keyed side tables follow it (GcLang::moved).
#[cold]
#[inline(never)]
fn rekey(from: usize, to: usize, flags: u32) {
    let vm = crate::vm::vm();
    if flags & FL_EXIVAR != 0 { let mut g = vm.gen_ivars.borrow_mut(); if let Some(iv) = g.remove(&from) { g.insert(to, iv); } }
    if flags & FL_TRACED != 0 { crate::builtins::objspace::rekey(from, to); }
    if flags & FL_HAS_ID != 0 { let mut t = vm.object_ids.borrow_mut(); if let Some(id) = t.remove(&(from as u64)) { t.insert(to as u64, id); } }
}

// The ambiguous words of an RData payload only (GcLang::scan_ambiguous).
#[cfg(not(feature = "no_stack_scan"))]
struct AmbiguousOnly<'a, V>(&'a mut V);
#[cfg(not(feature = "no_stack_scan"))]
impl<V: RootVisitor<Saruby>> EdgeVisitor<Saruby> for AmbiguousOnly<'_, V> { #[inline(always)] fn visit(&mut self, _: &mut Value) {} }
#[cfg(not(feature = "no_stack_scan"))]
impl<V: RootVisitor<Saruby>> RootVisitor<Saruby> for AmbiguousOnly<'_, V> { fn visit_ambiguous(&mut self, w: &[usize]) { self.0.visit_ambiguous(w) } }

// What a dead object leaves in side tables (generic ivars, the allocation tracer, object ids).
#[cold]
#[inline(never)]
fn forget(p: NonNull<RObj>) {
    // the flags are read here, not passed: finalize then tests them in memory (one instruction)
    #[cfg(all(feature = "gc-copy", feature = "gc_check"))] FORGETTING.set(true);
    let (addr, flags) = (p.as_ptr() as usize, obj_flags(<Saruby as GcLang>::from_object(p)));
    #[cfg(all(feature = "gc-copy", feature = "gc_check"))] FORGETTING.set(false);
    let vm = crate::vm::vm();
    if flags & FL_EXIVAR != 0 { vm.gen_ivars.borrow_mut().remove(&addr); }
    if flags & FL_TRACED != 0 { crate::builtins::objspace::forget(addr); }
    if flags & FL_HAS_ID != 0 { vm.object_ids.borrow_mut().remove(&(addr as u64)); }
}

// The finalizer table: an entry whose object died goes to the queue (its callables stay marked).
#[cold]
#[inline(never)]
fn sweep_finalizers<W: WeakVisitor<Saruby>>(c: &mut Ctx, t: Value, w: &mut W) {
    let mut dead = vec![];
    c.hash_mut(t).prune(|e| w.alive(&mut e.key) || { dead.push(e.val); false });
    if !dead.is_empty() { crate::builtins::misc::fin_enqueue(c, dead); }
}

/// The edges of a body (scan_edges without the class and the rare flags).
#[inline(always)]
fn scan_body<V: RootVisitor<Saruby>>(b: &mut Body, v: &mut V) {
    match b {
        Body::Object(ivs) => for x in ivs.iter_mut() { v.visit(x) },
        Body::Array(a) => for x in a { v.visit(x) },
        Body::Hash(h) => {
            for e in &mut h.entries { v.visit(&mut e.key); v.visit(&mut e.val); }
            v.visit(&mut h.default); v.visit(&mut h.default_proc);
        }
        Body::Range(a, b, _) => { v.visit(a); v.visit(b); }
        Body::Proc(pd) => { crate::vm::visit_block(v, &mut pd.blk); v.visit(&mut pd.from_method); }
        Body::Env(vals, parent) => { for x in vals.iter_mut() { v.visit(x) } v.visit(parent); }
        Body::Method(m) => { v.visit(&mut m.recv); v.visit(&mut m.owner); crate::vm::visit_me(v, m.me); }
        Body::Class(cd) => crate::vm::visit_class(v, cd),
        Body::Data(d) => d.visit(v),
        Body::String(_) | Body::Float(_) | Body::Bignum(_) | Body::Free(_) => {}
    }
}

// The kinds that die most often own nothing when small; drop_in_place would dispatch through a jump table.
// Guards that branch to `drop`: a bool merged from the arms was materialized (sete) and tested again.
#[inline(always)]
fn drop_unless_small(b: &Body, drop: impl FnOnce()) {
    match b {
        Body::Array(a) if !a.is_heap() => {}
        Body::String(s) if !s.b.is_heap() => {}
        Body::Object(iv) if iv.is_inline() => {}
        Body::Env(e, _) if !e.is_heap() => {}
        Body::Float(_) | Body::Range(..) | Body::Free(_) => {}
        _ => drop(),
    }
}

// SAFETY (caller): p is a dead, initialized object, finalized exactly once
#[inline(never)]
unsafe fn drop_body(p: *mut RObj) {
    use std::ptr::drop_in_place as d;
    unsafe {
        if let Body::Data(_) = &(*p).body { crate::vm::on_free_data(p); }
        // per variant: Body's drop glue was left out of line by some builds (nesteddata +0.6 % at 3ae9503)
        match &mut (*p).body {
            Body::Free(_) | Body::Float(_) | Body::Range(..) => {}
            Body::Object(x) => d(x),
            Body::Class(x) => { crate::vm::class_freed(x); d(x) }
            Body::String(x) => d(x),
            Body::Array(x) => d(x),
            // in place (entries, index: its only fields with drop glue): Box<RHash>'s glue was left out of line by some partitions
            Body::Hash(x) => {
                let h: *mut RHash = &mut **x;
                d(&mut (*h).entries); d(&mut (*h).index);
                std::alloc::dealloc(h.cast(), std::alloc::Layout::new::<RHash>());
            }
            Body::Bignum(x) => d(x),
            Body::Proc(x) => d(x),
            Body::Env(x, _) => d(x),
            Body::Method(x) => d(x),
            Body::Data(x) => d(x),
        }
    }
}


// SAFETY: RObj carries its GcHeader in `gc` and is 8-aligned; heap Values are made only by `alloc`.
unsafe impl GcLang for Saruby {
    type Ref = Value;
    type Obj = RObj;
    const HEADER_OFFSET: usize = std::mem::offset_of!(RObj, gc);
    const AMBIGUOUS_ROOTS: bool = !cfg!(feature = "no_stack_scan");
    // every store of a reference into a heap object runs the barrier (heap.rs accessors, Member / Wb; B3 audit)
    const WRITE_BARRIERS: bool = true;

    #[inline(always)]
    fn as_object(v: Value) -> Option<NonNull<RObj>> {
        // SAFETY: no Value is zero
        if v.is_heap() { Some(unsafe { NonNull::new_unchecked(v.ptr()) }) } else { None }
    }
    #[inline(always)]
    fn from_object(p: NonNull<RObj>) -> Value { unsafe { Value::from_ptr(p.as_ptr()) } }   // SAFETY: an object of this heap (GcLang contract)

    fn visit_roots<V: RootVisitor<Self>>(&mut self, v: &mut V) {
        COLLECTING.set(true);
        #[cfg(feature = "gc_check")] who::reset();
        #[cfg(feature = "gc-copy-gen")]
        IN_GC.store(true, Relaxed);
        crate::slots::slots_epoch_bump();
        // SAFETY: current_stack_top() is the end of the stack this code runs on
        #[cfg(not(feature = "no_stack_scan"))]
        {
            let top = crate::fiber::current_stack_top();
            unsafe { rt::stack::with_current_stack(top, |w| scan_running_stack(v, w, top)); }
        }
        crate::vm::visit_roots(v, self);
    }

    #[inline(always)]
    fn scan_edges<V: RootVisitor<Self>>(&mut self, o: &mut RObj, v: &mut V) {
        // a gc::fixed husk a stack word still points at: nothing to visit
        #[cfg(all(feature = "gc-copy", feature = "gc_check"))]
        if o.klass == poison_klass() { return; }
        #[cfg(feature = "gc_check")] who::at(who::OBJECT, o as *mut RObj as usize, who::body_kind(&o.body));
        v.visit(&mut o.klass);
        if o.flags & (FL_EXIVAR | FL_WEAK_KEYS | FL_WEAK_VALS) != 0 && rare_edges(o, v) { return; }
        scan_body(&mut o.body, v);
    }

    /// Weak tables (WeakMap, WeakKeyMap) lose the entries whose weak key or value died.
    fn sweep_weak<W: WeakVisitor<Self>>(&mut self, w: &mut W) {
        COLLECTING.set(false);
        // ConstCache.val holds any object by address: every constant cache refills after a move
        #[cfg(feature = "gc-copy")]
        { let vm = crate::vm::vm(); vm.const_serial.set(vm.const_serial.get() + 1); }
        let seen = WEAK_SEEN.take();
        for t in seen {
            if t == crate::builtins::misc::fin_table_value(self) { sweep_finalizers(self, t, w); continue; }
            let vals = obj_flags(t) & FL_WEAK_VALS != 0;
            self.hash_mut(t).prune(|e| w.alive(&mut e.key) && (!vals || w.alive(&mut e.val)));
        }
        #[cfg(feature = "gc-copy-gen")]
        for p in WB_DEFERRED.take() { w.barrier_holder(p); }
    }

    // a value stack released by this collection's finalization holds Values the collection freed or moved:
    // it must not pass for one released since (slots::slots_new compares epochs)
    fn collected(&mut self) {
        crate::slots::slots_epoch_bump();
        #[cfg(feature = "gc-copy-gen")]
        {
            IN_GC.store(false, Relaxed);
            debug_assert!(WB_DEFERRED.with_borrow(|d| d.is_empty()), "gc: a barrier deferred after sweep_weak");
        }
    }

    #[cfg(feature = "gc-copy-gen")]
    fn describe_edge(&mut self, o: &mut RObj, young: Value) -> String { wb_report::describe(self, o, young) }

    #[inline(always)]
    fn wants_moved(o: &RObj) -> bool { o.flags & (FL_EXIVAR | FL_TRACED | FL_HAS_ID) != 0 }
    fn moved(&mut self, from: NonNull<RObj>, to: &mut RObj) { rekey(from.as_ptr() as usize, to as *mut RObj as usize, to.flags); }
    // suspended fibers' machine stacks (their value stacks are exact)
    #[cfg(not(feature = "no_stack_scan"))]
    fn owns_ambiguous(&self) -> bool { crate::fiber::stacks() != 0 && !precise_all() }
    #[cfg(not(feature = "no_stack_scan"))]
    fn scan_ambiguous<V: RootVisitor<Self>>(&mut self, o: &mut RObj, v: &mut V) {
        if let Body::Data(d) = &mut o.body { crate::fiber::visit_machine_stack(&mut **d, &mut AmbiguousOnly(v)); }
    }

    #[inline(never)]
    fn allocated(&mut self, p: NonNull<RObj>, ctl: &rt::Control) {
        crate::builtins::objspace::allocated(self, Self::from_object(p), ctl.collections());
    }

    #[inline(always)]
    unsafe fn finalize(&mut self, obj: NonNull<RObj>) {
        let p = obj.as_ptr();
        // SAFETY: the collector hands us a dead, initialized object exactly once
        unsafe {
            if (*p).flags & (FL_EXIVAR | FL_TRACED | FL_HAS_ID) != 0 { forget(obj); }
            drop_unless_small(&(*p).body, || drop_body(p));
            // poison: a stale reference finds a Free body, not a dropped payload
            std::ptr::write(&mut (*p).body, Body::Free(std::ptr::null_mut()));
        }
    }

    #[cfg(feature = "gc_check")]
    unsafe fn poison(&mut self, obj: NonNull<RObj>) {
        // SAFETY: a dead slot the backend keeps off the free list; its klass is ours to overwrite
        unsafe { (*obj.as_ptr()).klass = poison_klass(); }
    }
}

/// gc_check or GC=copy, SARUBY_GC_PRECISE_ALL=1: no machine stack is scanned (running or suspended), as a moving collector
/// would have it; with SARUBY_GC_STRESS what breaks is what still relies on that scan (docs/gc_moving.md 12.6).
#[cfg(all(any(feature = "gc_check", feature = "gc-copy"), not(feature = "no_stack_scan")))]
pub fn precise_all() -> bool {
    static P: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *P.get_or_init(|| std::env::var_os("SARUBY_GC_PRECISE_ALL").is_some_and(|v| v == "1"))
}
#[cfg(not(any(feature = "gc_check", feature = "gc-copy")))]
#[inline(always)]
pub fn precise_all() -> bool { false }
// no_stack_scan: no machine stack is scanned in any case (SARUBY_GC_PRECISE_ALL means nothing)
#[cfg(feature = "no_stack_scan")]
#[inline(always)]
pub fn precise_all() -> bool { true }

// ---- value stacks (docs/gc_moving.md 12.2) ----------------------------------------------------

thread_local! { static COLLECTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
// gc_check: `forget` reads a dead object's flags (the use-time check is off there)
#[cfg(all(feature = "gc-copy", feature = "gc_check"))]
thread_local! { static FORGETTING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

/// A collection is marking (not an ObjectSpace walk of the roots): RData visits may clear stacks.
pub fn collecting() -> bool { COLLECTING.get() }

/// What a collection leaves in the slots above sp: nil, or under gc_check a Value that faults when used.
pub fn stack_fill() -> Value {
    #[cfg(feature = "gc_check")] { poison_klass() }
    #[cfg(not(feature = "gc_check"))] { NIL }
}

/// The slots below a context's sp, exactly: each holds a valid Value (12.2), the gc_check fill excepted.
pub fn visit_slots<V: RootVisitor<Saruby> + ?Sized>(m: &mut V, live: &[crate::slots::Slot]) {
    #[cfg(feature = "gc_check")] let mut i = 0usize;
    for s in live {
        #[cfg(feature = "gc_check")] { who::at(who::SLOT, i, live.len()); i += 1; }
        let v = s.get();
        if !v.is_heap() { continue; }
        #[cfg(feature = "gc_check")] if v == poison_klass() { continue; }
        let mut w = v;
        m.visit(&mut w);
        if w != v { s.set(w); }
    }
}

/// gc_check under GC=copy: `v`, about to be written somewhere the collector scans, must be an object of the heap
/// as it is now.  A pre-GC copy is caught here, at its writer, with a Rust backtrace, instead of at the next
/// collection's stale-reference abort (docs/gc_moving_1c.md: finding the writer).  Nothing in other builds.
#[cfg(all(feature = "gc-copy", feature = "gc_check"))]
#[inline]
pub fn live(v: Value, what: &'static str) {
    if !v.is_heap() || v == poison_klass() || COLLECTING.get() || FORGETTING.get() { return; }
    if heap(&mut Scope).backend().is_stale(v.ptr()) { not_live(v, what); }
}
/// Mark-sweep gc_check (quarantine + poison): a dead slot's class word is the poison page.  Same contract as above.
#[cfg(all(feature = "gc_check", not(feature = "gc-copy"), not(feature = "gc-bitmap")))]
#[inline]
pub fn live(v: Value, what: &'static str) {
    if !v.is_heap() || v == poison_klass() || COLLECTING.get() { return; }
    // SAFETY: a heap Value points at a slot that stays mapped (quarantine keeps dead slots off the free list)
    if unsafe { (*v.ptr()).klass } == poison_klass() { not_live(v, what); }
}
#[cfg(all(feature = "gc_check", not(feature = "gc-bitmap")))]
#[cold]
#[inline(never)]
fn not_live(v: Value, what: &'static str) -> ! {
    eprintln!("saruby gc_check: a stale Value {:#x} is used or written: {what}\n{}", v.raw(), std::backtrace::Backtrace::force_capture());
    rt::sched::bundle("stale");
    std::process::abort()
}
#[cfg(not(all(feature = "gc_check", not(feature = "gc-bitmap"))))]
#[inline(always)]
pub fn live(_v: Value, _what: &'static str) {}

/// gc_check: a store of `v` into the heap object `holder` (or into memory it owns): both are live, checked before the
/// write and before its barrier.  Nothing in other builds.
#[inline(always)]
pub fn live_store(holder: Value, v: Value, what: &'static str) { live(holder, what); live(v, what); }

/// gc_check: what the collector is visiting, for its stale-reference abort (docs/gc_moving_1c.md: finding the writer
/// of a stale copy).  `at` is a store per visited slot / object; the frame table is built per visited context.
#[cfg(feature = "gc_check")]
pub mod who {
    use super::*;
    use std::cell::Cell;
    pub const OTHER: u8 = 0;
    pub const SLOT: u8 = 1;
    pub const OBJECT: u8 = 2;
    thread_local! {
        static AT: Cell<(u8, usize, usize)> = const { Cell::new((0, 0, 0)) };
        // the context whose slots are visited
        static CTX: Cell<*const Ctx> = const { Cell::new(std::ptr::null()) };
        static PHASE: Cell<&'static str> = const { Cell::new("") };
    }
    #[inline(always)] pub fn at(kind: u8, a: usize, b: usize) { AT.set((kind, a, b)); }
    pub fn phase(p: &'static str) { PHASE.set(p); AT.set((OTHER, 0, 0)); }
    pub fn body_kind(b: &Body) -> usize {
        match b { Body::Object(_) => 1, Body::Array(_) => 2, Body::Hash(_) => 3, Body::Range(..) => 4, Body::Proc(_) => 5, Body::Env(..) => 6,
                  Body::Method(_) => 7, Body::Class(_) => 8, Body::Data(_) => 9, Body::String(_) => 10, _ => 0 }
    }
    const KINDS: [&str; 11] = ["?", "Object", "Array", "Hash", "Range", "Proc", "Env", "Method", "Class", "Data", "String"];
    /// A new collection: no context recorded yet (`note` must not read one from an earlier collection).
    pub fn reset() { CTX.set(std::ptr::null()); }
    /// The context whose slots are visited next.  O(1): the frame text is built in `note`, on the abort path.
    pub fn frames(c: &Ctx) {
        CTX.set(c as *const Ctx);
        PHASE.set("a context's value stack and frames");
    }
    /// The frames of the visited context, innermost first, with the slot index of each frame's base.
    fn frame_list() -> Vec<(usize, String)> {
        let p = CTX.get();
        if p.is_null() { return Vec::new(); }
        // SAFETY: set by `frames` in this collection, whose context is alive (and its frames with it) until the abort
        let c = unsafe { &*p };
        let base = c.stack_id();
        let mut v = Vec::new();
        let mut f = c.cur_frame();
        while let Some(fr) = f {
            let idx = (fr.fp.as_ptr() as usize).wrapping_sub(base) / std::mem::size_of::<crate::slots::Slot>();
            let name = c.me_ref(fr.me).map_or("-".to_string(), |m| crate::symbol::sym_str(m.name).to_string());
            let kind = ["method", "block", "lambda", "top", "class", "cfunc", "eval"].get(fr.kind as usize).copied().unwrap_or("?");
            v.push((idx, format!("{kind} {name} at {}:{}", crate::vm::frame_file(fr), fr.line())));
            f = c.prev_frame(fr);
        }
        v
    }
    pub fn note() -> String {
        let (k, a, b) = AT.get();
        match k {
            SLOT => {
                let fr = { let f = frame_list();
                    // the innermost frame whose base is at or below the slot, and the frame above it (whose staged call the slot may be)
                    let own = f.iter().filter(|(i, _)| *i <= a && *i < 1 << 40).max_by_key(|(i, _)| *i).map(|(i, d)| format!("slot {} of frame [{d}] (base {i})", a - i));
                    let above = f.iter().filter(|(i, _)| *i > a && *i < 1 << 40).min_by_key(|(i, _)| *i).map(|(i, d)| format!("; the next frame up is [{d}] (base {i})"));
                    format!("{}{}", own.unwrap_or_else(|| "no frame below it".into()), above.unwrap_or_default())
                };
                format!("value-stack slot {a} of {b} live: {fr}")
            }
            OBJECT => format!("an edge of the {} object at {a:#x}", KINDS.get(b).copied().unwrap_or("?")),
            _ => format!("{} (not a value-stack slot, not an object's edge)", PHASE.get()),
        }
    }
}

// A class word that faults when used: one PROT_NONE page (gc_check builds only).
#[cfg(feature = "gc_check")]
fn poison_klass() -> Value {
    static P: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    extern "C" { fn mmap(a: *mut u8, l: usize, p: i32, f: i32, fd: i32, o: i64) -> *mut u8; }
    // SAFETY: an anonymous PROT_NONE mapping, never unmapped; its address is only compared or faulted on.  Page-aligned,
    // so it has a heap Value's tag; dereferencing it faults, which is the point
    unsafe { Value::from_ptr(*P.get_or_init(|| mmap(std::ptr::null_mut(), 65536, 0, 0x22, -1, 0) as usize) as *mut RObj) }
}

/// GC.__check_rooting(mode), gc_check builds: the harness self-test (docs/gc_moving.md 2.5).
/// 0: a String parked across allocations (survives); 1: held in a Rust local inside a precise zone
/// (must fault under SARUBY_GC_STRESS=1); 2: in a local outside any zone (the stack scan keeps it);
/// 3: sp moved below a live park (must abort, docs/gc_moving.md 12.3); 4 (GC=copy): gc::fixed's husk (a use must fault).
#[cfg(feature = "gc_check")]
pub fn check_rooting(c: &mut Ctx, _s: &crate::slots::Slot, a: &[crate::slots::Slot], _b: crate::vm::Blk) -> crate::vm::RV {
    fn churn(c: &mut Ctx) { for _ in 0..64 { std::hint::black_box(c.str_new(b"churn churn churn churn churn churn")); } }
    fn reread(c: &mut Ctx, s: Value) -> Value { let b = c.str_bytes(s).to_vec(); c.str_new(&b) }
    let mode = a.first().map_or(0, |v| v.get().as_fix());
    match mode {
        0 => c.park(1, |c, p| precise(c, |c| { let s = c.str_new(b"parked"); p.set(0, s); churn(c); Ok(reread(c, p.get(0))) })),
        1 => precise(c, |c| { let s = c.str_new(b"local"); churn(c); Ok(reread(c, std::hint::black_box(s))) }),
        // koruby's P1: sp reset to a mark taken before a live park (must abort: check_park)
        3 => { let m = c.sp_mark(); c.park(1, |c, _p| { c.sp_reset(m); Ok(NIL) }) }
        // the husk gc::fixed leaves, returned as if still referred to: any use must fault (GC=copy)
        #[cfg(feature = "gc-copy")]
        4 => { let s = c.str_new(b"husk"); let _ = fixed(c, s); Ok(s) }
        _ => { let s = c.str_new(b"conservative"); churn(c); Ok(reread(c, std::hint::black_box(s))) }
    }
}

// ---- precise zones (docs/gc_moving.md section 11) ---------------------------------------------
// The running stack is scanned conservatively only outside precise zones: converted code keeps no
// root in Rust locals, so its frames (and those it calls, until a `gc::eval` zone) are skipped.

#[cfg(all(feature = "gc_check", not(feature = "no_stack_scan")))]
thread_local! {
    // (stack top, fence, precise), in entry order: on one stack the fences descend
    static ZONES: std::cell::RefCell<Vec<(usize, usize, bool)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Run `f` as a precise zone: values it keeps in Rust locals across a GC point are not roots.
/// Without `gc_check` this is `f(c)`.
#[inline(always)]
pub fn precise<R>(c: &mut Ctx, f: impl FnOnce(&mut Ctx) -> R) -> R {
    #[cfg(all(feature = "gc_check", not(feature = "no_stack_scan")))] { zone(c, true, f) }
    #[cfg(not(all(feature = "gc_check", not(feature = "no_stack_scan"))))] { f(c) }
}

/// Inside a precise zone, a call that may run Ruby code (a block, #<=>, #to_ary, #hash ...).  The evaluator keeps
/// values in Rust locals unless built with `precise`, so under gc_check without it those frames are scanned.
#[inline(always)]
pub fn eval<R>(c: &mut Ctx, f: impl FnOnce(&mut Ctx) -> R) -> R {
    #[cfg(all(feature = "gc_check", not(feature = "precise"), not(feature = "no_stack_scan")))] { zone(c, false, f) }
    #[cfg(not(all(feature = "gc_check", not(feature = "precise"), not(feature = "no_stack_scan"))))] { f(c) }
}

#[cfg(all(feature = "gc_check", not(feature = "no_stack_scan")))]
fn zone<R>(c: &mut Ctx, precise: bool, f: impl FnOnce(&mut Ctx) -> R) -> R {
    // removes its own entry: fibers interleave entries of different stacks
    struct Guard(usize, usize);
    impl Drop for Guard {
        fn drop(&mut self) {
            ZONES.with_borrow_mut(|z| if let Some(i) = z.iter().rposition(|e| e.0 == self.0 && e.1 == self.1) { z.remove(i); });
        }
    }
    rt::stack::with_fence(move |fence| {
        let top = crate::fiber::current_stack_top();
        ZONES.with_borrow_mut(|z| z.push((top, fence, precise)));
        let _g = Guard(top, fence);
        f(c)
    })
}

// The ambiguous words of the running stack (`w` runs from the collector's frame up to `top`).
#[cfg(not(feature = "no_stack_scan"))]
#[inline(always)]
fn scan_running_stack<V: RootVisitor<Saruby>>(v: &mut V, w: &[usize], top: usize) {
    #[cfg(not(feature = "gc_check"))] { let _ = top; if !precise_all() { v.visit_ambiguous(w); } }
    #[cfg(feature = "gc_check")] {
        if precise_all() { return; }
        let lo = w.as_ptr() as usize;
        let part = |a: usize, b: usize| &w[((a - lo) / 8).min(w.len())..((b.max(a) - lo) / 8).min(w.len())];
        ZONES.with_borrow(|z| {
            let (mut hi, mut cons) = (top, true);
            for &(_, fence, prec) in z.iter().filter(|e| e.0 == top) {
                if fence < lo || fence >= hi { continue; }
                if cons && prec { v.visit_ambiguous(part(fence, hi)); cons = false; }
                else if !cons && !prec { hi = fence; cons = true; }
            }
            if cons { v.visit_ambiguous(part(lo, hi)); }
        });
    }
}

// gc_check: (stack, end of the park's slots) of each live park, innermost last (docs/gc_moving.md 12.3)
#[cfg(feature = "gc_check")]
thread_local! { static PARKS: std::cell::RefCell<Vec<(usize, usize)>> = const { std::cell::RefCell::new(Vec::new()) }; }

/// gc_check: sp may not move below a live park of its stack (koruby's P1: a yield that drops a park).
#[cfg(feature = "gc_check")]
pub fn check_park(c: &Ctx) {
    let (id, top) = (c.stack_id(), c.top_addr());
    PARKS.with_borrow(|p| if let Some(&(_, end)) = p.iter().rev().find(|e| e.0 == id) {
        assert!(top >= end, "gc_check: sp moved below a live park (docs/gc_moving.md 12.3)");
    });
}

/// gc_check: a released stack's parks (an abandoned fiber's) are gone.
#[cfg(feature = "gc_check")]
pub fn parks_forget(stack: usize) { PARKS.with_borrow_mut(|p| p.retain(|e| e.0 != stack)); }

/// Value-stack slots reserved for one scope (docs/gc_moving.md 2.2, idiom C): roots while the
/// scope runs.  The brand keeps a `Park` from outliving it.
pub struct Park<'s> { st: crate::stack::Stk, _brand: std::marker::PhantomData<fn(&'s ()) -> &'s ()> }
impl<'s> Park<'s> {
    #[inline(always)] pub fn get(&self, i: usize) -> Value { self.st[i].get() }
    #[inline(always)] pub fn set(&self, i: usize, v: Value) { live(v, "a park slot"); self.st[i].set(v) }
    /// Slot i, for a helper that re-reads it (idiom B).
    #[inline(always)] pub fn slot(&self, i: usize) -> &crate::slots::Slot { &self.st[i] }
    /// The first n slots (the park's own), as a run of roots.
    #[inline(always)] pub fn slots(&self, n: usize) -> &[crate::slots::Slot] { &self.st[0..n] }
}

/// Feature `precise`: generated node code keeps no Value only in a Rust local (docs/gc_moving.md 12.7).
pub const PRECISE: bool = cfg!(feature = "precise");

/// `v`, which is also in `slot` (its root): read back from the slot only where objects move (feature
/// `precise`); elsewhere the copy in a register stays valid, as the slot keeps the object alive.
#[inline(always)]
pub fn kept(slot: &crate::slots::Slot, v: Value) -> Value { if PRECISE { slot.get() } else { v } }

/// `f` with a slot for a loop's result (`kept` reads it back): parked under feature `precise`, else a local
/// that nothing reads (a park there cost mapreduce --plain 0.4 % instructions).
#[inline(always)]
pub fn result_slot<R>(c: &mut Ctx, f: impl FnOnce(&mut Ctx, &crate::slots::Slot) -> Result<R, crate::vm::Esc>) -> Result<R, crate::vm::Esc> {
    if PRECISE { c.park(1, |c, p| f(c, p.slot(0))) } else { let s = crate::slots::Slot::new(NIL); f(c, &s) }
}

/// A value of node code held across GC points: in a staged slot under feature `precise`, else nothing (the
/// machine-stack scan finds the caller's copy, so the default build's code is the plain value's).
#[cfg(feature = "precise")]
pub struct Held(crate::stack::Stk);
#[cfg(not(feature = "precise"))]
pub struct Held;
impl Held {
    #[inline(always)]
    pub fn new(c: &mut Ctx, v: Value) -> Result<Held, crate::vm::Esc> {
        #[cfg(feature = "precise")] { let st = crate::stack::stage(c, 1)?; st[0].set(v); Ok(Held(st)) }
        #[cfg(not(feature = "precise"))] { let _ = (c, v); Ok(Held) }
    }
    /// The held value now; `v` is the caller's copy (what it is without `precise`).
    #[inline(always)]
    pub fn get(&self, v: Value) -> Value {
        #[cfg(feature = "precise")] { let _ = v; self.0[0].get() }
        #[cfg(not(feature = "precise"))] { v }
    }
    /// sp back below the slot.
    #[inline(always)]
    pub fn release(self, c: &mut Ctx) {
        #[cfg(feature = "precise")] c.set_sp(self.0, 0);
        #[cfg(not(feature = "precise"))] let _ = c;
    }
}

/// Feature `precise`: an @eval value of generated node code, kept while later children and the node's body run, in
/// its own slot of the frame: index `u.kslot + i` (the node's first kept slot + the child's number), assigned by
/// the compiler (compile.rs assign_kslots) from the node's depth in the tree, and counted in the frame's size.  The
/// frame is a `[Slot; FRAME]`, so the index needs no check; no sp traffic, nothing to release.
#[cfg(feature = "precise")]
#[inline(always)]
pub fn kept_set(c: &Ctx, fp: crate::stack::Fp, idx: u32, v: Value) -> Value {
    let s = crate::stack::slot(fp, idx);
    #[cfg(feature = "gc_check")] check_kept(c, s);
    let _ = c;
    s.set(v);
    v
}
#[cfg(feature = "precise")]
#[inline(always)]
pub fn kept_get(fp: crate::stack::Fp, idx: u32) -> Value { crate::stack::slot(fp, idx).get() }
/// gc_check: a kept slot is below sp, where the collector scans (the frame was made with room for it).
#[cfg(all(feature = "precise", feature = "gc_check"))]
fn check_kept(c: &Ctx, s: &crate::slots::Slot) {
    let a = s as *const crate::slots::Slot as usize;
    assert!(a < c.top_addr(), "gc_check: a kept child's slot is above sp (the frame is smaller than its tree's kept depth)");
}
/// An @eval evaluated by generated code: kept in its slot (feature `precise`), else the value as it was.
/// Macros, so that the default build's code is the plain `let` (baked code expands them with libsaruby's features).
#[cfg(feature = "precise")]
#[macro_export]
macro_rules! child_keep { ($c:ident, $fp:ident, $ks:expr, $i:literal, $v:expr) => {{ let v = $v; $crate::gc::kept_set($c, $fp, ($ks) + $i, v) }} }
#[cfg(not(feature = "precise"))]
#[macro_export]
macro_rules! child_keep { ($c:ident, $fp:ident, $ks:expr, $i:literal, $v:expr) => { $v } }
/// After the last @eval: the earlier ones read back from their slots.
#[cfg(feature = "precise")]
#[macro_export]
macro_rules! child_reread { ($fp:ident, $ks:expr $(, $i:literal => $x:ident)*) => { $(let $x = $crate::gc::kept_get($fp, ($ks) + $i);)* } }
#[cfg(not(feature = "precise"))]
#[macro_export]
macro_rules! child_reread { ($fp:ident, $ks:expr $(, $i:literal => $x:ident)*) => {} }

#[cold]
#[inline(never)]
fn no_low_room() -> ! { panic!("value stack: no room for a park even in the frame reserve") }

impl Ctx {
    /// Reserve `n` nil slots above sp for `f`; sp is restored when `f` returns.
    pub fn park<R>(&mut self, n: usize, f: impl for<'s> FnOnce(&mut Ctx, Park<'s>) -> Result<R, crate::vm::Esc>) -> Result<R, crate::vm::Esc> {
        let m = self.sp_mark();
        let st = crate::stack::stage(self, n)?;
        for i in 0..n { st[i].set(NIL); }
        #[cfg(feature = "gc_check")] let id = self.stack_id();
        #[cfg(feature = "gc_check")] PARKS.with_borrow_mut(|p| p.push((id, self.top_addr())));
        let r = f(self, Park { st, _brand: std::marker::PhantomData });
        // this stack's innermost park: fibers / threads on this OS thread interleave their parks in PARKS
        #[cfg(feature = "gc_check")] PARKS.with_borrow_mut(|p| if let Some(i) = p.iter().rposition(|e| e.0 == id) { p.remove(i); });
        self.sp_reset(m);
        r
    }

    /// park() in the room kept for frames (stage_low), for helpers that return no Result.  Bound: a frame starts
    /// only with FRAME (65536) slots ahead; Ruby code run inside the closure cannot take them (its stage needs
    /// n + FRAME, SystemStackError), so only Rust chains of park_low nest: at most 2 deep today (e.g. name_and_set >
    /// name_class; name_class's recursion over nested modules parks once), a few slots besides the frame's locals.  raw_stack: stage_low never fails (enter keeps 16 + 64 slack slots past the frame top).
    /// Inline: out of line cost startup +0.08 % (sp4, trial README "Phase 1f, PA agent").
    #[inline]
    pub fn park_low<R>(&mut self, n: usize, f: impl for<'s> FnOnce(&mut Ctx, Park<'s>) -> R) -> R {
        let m = self.sp_mark();
        let Some(st) = crate::stack::stage_low(self, n) else { no_low_room() };
        for i in 0..n { st[i].set(NIL); }
        #[cfg(feature = "gc_check")] let id = self.stack_id();
        #[cfg(feature = "gc_check")] PARKS.with_borrow_mut(|p| p.push((id, self.top_addr())));
        let r = f(self, Park { st, _brand: std::marker::PhantomData });
        #[cfg(feature = "gc_check")] PARKS.with_borrow_mut(|p| if let Some(i) = p.iter().rposition(|e| e.0 == id) { p.remove(i); });
        self.sp_reset(m);
        r
    }

    /// An Array of new Strings: each is in the parked Array before the next allocation (a Vec of
    /// them is no root: docs/gc_moving.md 2.4).
    pub fn ary_of_new_strs<B: AsRef<[u8]>>(&mut self, items: impl IntoIterator<Item = B>) -> crate::vm::RV {
        self.park(1, |c, p| {
            let a = c.ary_new();
            p.set(0, a);
            for b in items { let s = c.str_new(b.as_ref()); c.ary_push(p.get(0), s); }
            Ok(p.get(0))
        })
    }

    /// A converted cfunc's entry (docs/gc_moving.md 11): recv and args parked in slots 0..=argc,
    /// the body run as a precise zone.  The body re-reads them from the park after each GC point.
    pub fn precise_cfunc<R>(&mut self, recv: Value, args: &[Value], f: impl for<'s> FnOnce(&mut Ctx, Park<'s>) -> Result<R, crate::vm::Esc>) -> Result<R, crate::vm::Esc> {
        self.park(1 + args.len(), |c, p| {
            p.set(0, recv);
            for (i, &a) in args.iter().enumerate() { p.set(1 + i, a); }
            precise(c, |c| f(c, p))
        })
    }
}

// ARO_GC_VERIFY_WB=report: holder, field and where the mutator is (under SARUBY_GC_STRESS=1 the store was made since
// the previous allocation).  SARUBY_WB_BT=n: a Rust backtrace for the first n reports.
#[cfg(feature = "gc-copy-gen")]
mod wb_report {
    use super::*;
    use crate::vm::{frame_file, FK_CFUNC};

    fn cname(c: &Ctx, k: Value) -> String {
        if !k.is_heap() || !crate::heap::is_class_or_module(k) { return format!("{k:?}"); }
        let cd = c.class(k);
        if cd.is_singleton {
            let a = cd.attached;
            return if a.is_heap() && crate::heap::is_class_or_module(a) { format!("singleton({})", cname(c, a)) } else { "singleton(object)".into() };
        }
        match cd.name { Some(n) if crate::heap::is_string(n) => String::from_utf8_lossy(c.str_bytes(n)).into_owned(), _ => "anonymous".into() }
    }

    fn kind(c: &Ctx, v: Value) -> String {
        if !v.is_heap() { return format!("{v:?}"); }
        let k = match c.body_of(v) {
            Body::Object(_) => "Object", Body::Class(_) => "Class", Body::String(_) => "String", Body::Array(_) => "Array",
            Body::Hash(_) => "Hash", Body::Float(_) => "Float", Body::Bignum(_) => "Bignum", Body::Range(..) => "Range",
            Body::Proc(_) => "Proc", Body::Env(..) => "Env", Body::Method(_) => "Method", Body::Data(_) => "Data", Body::Free(_) => "Free",
        };
        format!("{k}<{}>", cname(c, obj_klass(v)))
    }

    fn block_field(c: &Ctx, b: &crate::vm::Block, y: Value) -> &'static str {
        for (f, n) in [(&b.self_, "self"), (&b.env, "env"), (&b.proc_val, "proc_val"), (&b.defined_class, "defined_class"), (&b.data, "data")] {
            if f.get() == y { return n; }
        }
        if c.me_ref(b.me).is_some_and(|m| m.body.get() == y) { return "me.body"; }
        "outer_blk.proc_val"
    }

    fn field(c: &Ctx, o: &mut RObj, holder: Value, y: Value) -> String {
        if o.klass == y { return "klass".into(); }
        if o.flags & FL_EXIVAR != 0 {
            if let Some(iv) = c.vm().gen_ivars.borrow().get(&(holder.raw() as usize)) {
                if let Some((n, _)) = iv.iter().find(|e| e.1 == y) { return format!("gen_ivar {}", crate::symbol::sym_str(*n)); }
            }
        }
        match &mut o.body {
            Body::Object(ivs) => {
                let i = ivs.iter().position(|x| x == y).unwrap_or(usize::MAX);
                let names = &c.class(crate::vm::real_class_of(c, holder)).ivar_names;
                format!("ivar {}", names.get(i).map_or_else(|| format!("#{i}"), |&n| crate::symbol::sym_str(n)))
            }
            Body::Array(a) => format!("element {} of {}", a.iter().position(|&x| x == y).map_or(-1, |i| i as i64), a.len()),
            Body::Hash(h) => {
                let w = if o.flags & (FL_WEAK_KEYS | FL_WEAK_VALS) != 0 { " (weak table)" } else { "" };
                if h.default == y { return format!("default{w}"); }
                if h.default_proc == y { return format!("default_proc{w}"); }
                match h.entries.iter().position(|e| e.key == y || e.val == y) {
                    Some(i) => format!("{} of entry {i} of {}{w}", if h.entries[i].key == y { "key" } else { "value" }, h.entries.len()),
                    None => format!("?{w}"),
                }
            }
            Body::Range(b, _, _) => (if *b == y { "begin" } else { "end" }).into(),
            Body::Proc(pd) => if pd.from_method == y { "from_method".into() } else { format!("blk.{}", block_field(c, &pd.blk, y)) },
            Body::Env(vals, parent) => {
                if *parent == y { return "parent".into(); }
                format!("slot {}", vals.iter_mut().position(|x| *x == y).map_or(-1, |i| i as i64))
            }
            Body::Method(m) => (if m.recv == y { "recv" } else if m.owner == y { "owner" } else { "me.body" }).into(),
            Body::Class(cd) => {
                let s = crate::symbol::sym_str;
                if cd.name == Some(y) { return "name".into(); }
                for (f, n) in [(cd.superclass, "superclass"), (cd.attached, "attached"), (cd.lexical_parent, "lexical_parent")] { if f == y { return n.into(); } }
                if let Some((k, _)) = cd.consts.iter().find(|e| *e.1 == y) { return format!("const {}", s(*k)); }
                if let Some((k, _)) = cd.autoload.iter().find(|e| *e.1 == y) { return format!("autoload {}", s(*k)); }
                if let Some(k) = cd.cvars.keys().find(|k| cd.cvars.get(k) == Some(&y)) { return format!("cvar {}", s(*k)); }
                if let Some((k, _)) = cd.mtbl.iter().find(|e| c.me_ref(*e.1).is_some_and(|m| m.body.get() == y)) { return format!("method body {}", s(*k)); }
                for (l, n) in [(&cd.includes, "includes"), (&cd.prepends, "prepends"), (&cd.subclasses, "subclasses"), (&cd.extended_by, "extended_by")] {
                    if l.contains(&y) { return n.into(); }
                }
                "other (autoloading, ancestors)".into()
            }
            Body::Data(_) => "payload".into(),
            Body::String(_) | Body::Float(_) | Body::Bignum(_) | Body::Free(_) => "?".into(),
        }
    }

    // the innermost Ruby frame, and the builtin running above it if any
    fn site(c: &Ctx) -> String {
        let m = c.cur_method_name().map(crate::symbol::sym_str);
        let mut f = c.cur_frame();
        while let Some(fr) = f { if fr.kind != FK_CFUNC && frame_file(fr) != "-" { break; } f = c.prev_frame(fr); }
        let at = f.map_or_else(|| "-".to_string(), |fr| format!("{}:{}", frame_file(fr), fr.line()));
        format!("at {at} in {}", m.unwrap_or_else(|| "-".into()))
    }

    pub fn describe(c: &mut Ctx, o: &mut RObj, y: Value) -> String {
        static BT: AtomicUsize = AtomicUsize::new(usize::MAX);
        let holder = <Saruby as GcLang>::from_object(NonNull::from(&mut *o));
        let s = format!("holder={} field={} young={} {}", kind(c, holder), field(c, o, holder, y), kind(c, y), site(c));
        if BT.load(Relaxed) == usize::MAX { BT.store(std::env::var("SARUBY_WB_BT").ok().and_then(|v| v.parse().ok()).unwrap_or(0), Relaxed); }
        let n = BT.load(Relaxed);
        if n == 0 { return s; }
        BT.store(n - 1, Relaxed);
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let fns: Vec<&str> = bt.lines().filter(|l| l.trim_start().split(':').next().is_some_and(|x| x.trim().parse::<u32>().is_ok()))
            .filter_map(|l| l.split_once(": ").map(|x| x.1)).filter(|f| f.starts_with("saruby::") && !f.contains("gc::") && !f.contains("astrust_gc"))
            .take(12).collect();
        format!("{s}\n  bt: {}", fns.join(" < "))
    }
}
