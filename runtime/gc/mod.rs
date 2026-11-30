// ASTrust GC framework: the language-independent half of a tracing collector.
// The language implements `GcLang` (roots, edges, finalization, "is this word a
// reference"); a backend implements `GcBackend` (heap layout and algorithm); `Gc`
// ties one of each together at compile time and owns what every backend shares
// (stress mode, GC.disable, collection count and time).  See docs/gc.md.
//
// An embedder includes this directory as a module:
//   #[path = ".../runtime/gc/mod.rs"] pub mod astrust_gc;
#![allow(dead_code)]                 // one backend is instantiated per build
#![deny(unsafe_op_in_unsafe_fn)]
use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::time::{Duration, Instant};

pub mod pages;
pub mod stack;
pub mod mark_sweep;
pub mod mark_bitmap;
pub mod arena;
pub mod copy;
pub mod copy_gen;
#[cfg(feature = "gc_check")]
pub mod sched;

/// One word in every object, owned by the backend (mark / free bits today,
/// forwarding state for a moving backend).  Only `new()` makes one, so an object
/// handed to `alloc` always carries a fresh header.
#[repr(transparent)]
pub struct GcHeader(Cell<u32>);

impl GcHeader {
    #[inline(always)] pub const fn new() -> GcHeader { GcHeader(Cell::new(0)) }
    #[inline(always)] fn get(&self) -> u32 { self.0.get() }
    #[inline(always)] fn set(&self, v: u32) { self.0.set(v) }
}

/// What a language tells the collector.
///
/// # Safety
/// Backends dereference what the binding hands them, so the implementation must guarantee:
/// * `Obj` has a `GcHeader` field at byte offset `HEADER_OFFSET`, and its alignment is at least 8;
/// * `as_object(r)` is `None` or a pointer returned earlier by `Gc::alloc` of the same heap
///   (a pointer to an object that has died since is tolerated by the non-moving backends);
/// * `visit_roots` and `scan_edges` visit only slots the caller may write.
pub unsafe trait GcLang: Sized {
    /// A reference word as stored in objects and roots (tagged pointer, NaN box, ...).
    type Ref: Copy;
    /// The heap object.  Every object is one `Obj`; larger payloads are owned by it.
    type Obj;
    const HEADER_OFFSET: usize;
    /// `visit_roots` calls `RootVisitor::visit_ambiguous`.  A backend that cannot pin
    /// refuses such a binding at compile time.
    const AMBIGUOUS_ROOTS: bool;
    /// Every store of a reference into a heap object (or what it owns) goes through `Gc::store` or is followed by
    /// `Gc::barrier` / `Gc::barrier_holder`.  `false`: a generational backend takes every old object for a root.
    const WRITE_BARRIERS: bool = false;

    /// "Is this word a heap reference": the object it designates, `None` for an immediate.
    fn as_object(r: Self::Ref) -> Option<NonNull<Self::Obj>>;
    /// The reference word designating `p` (how a moving backend rewrites a slot).
    fn from_object(p: NonNull<Self::Obj>) -> Self::Ref;
    /// Visit every root slot.
    fn visit_roots<V: RootVisitor<Self>>(&mut self, v: &mut V);
    /// Visit every reference slot of one object.  With `AMBIGUOUS_ROOTS`, also the ambiguous
    /// words the object owns (a suspended machine stack: a fiber), through `visit_ambiguous`.
    fn scan_edges<V: RootVisitor<Self>>(&mut self, obj: &mut Self::Obj, v: &mut V);
    /// Release what a dead object owns.  Must not allocate or touch other heap objects.
    ///
    /// # Safety
    /// `obj` is an initialized object that no visited slot referred to; it is not used again.
    unsafe fn finalize(&mut self, obj: NonNull<Self::Obj>);
    /// A checking backend's dead slot, after `finalize`: make a later use of a stale reference fault.
    ///
    /// # Safety
    /// As `finalize`; the slot is not reused while it stays poisoned.
    #[inline(always)]
    unsafe fn poison(&mut self, _obj: NonNull<Self::Obj>) {}
    /// After marking, before any object is finalized: clear the weak references to objects that
    /// died (`w.alive(slot)`).  Must not allocate from the heap.
    #[inline(always)]
    fn sweep_weak<W: WeakVisitor<Self>>(&mut self, _w: &mut W) {}
    /// `obj` was just allocated, while `Gc::set_alloc_hook(true)`.  Must not allocate from the heap.
    #[inline(always)]
    fn allocated(&mut self, _obj: NonNull<Self::Obj>, _ctl: &Control) {}
    /// A collection has ended (everything dead is finalized).
    #[inline(always)]
    fn collected(&mut self) {}
    /// Does a moving backend report this object's copy to `moved` (it has entries in address-keyed side tables)?
    #[inline(always)]
    fn wants_moved(_obj: &Self::Obj) -> bool { false }
    /// The object that was at `from` (now only an address) lives at `to`: rekey its side-table entries.
    /// Called before `to` is scanned and before any object is finalized.  Must not allocate or touch
    /// other heap objects.
    #[inline(always)]
    fn moved(&mut self, _from: NonNull<Self::Obj>, _to: &mut Self::Obj) {}
    /// With `AMBIGUOUS_ROOTS`: may some object's `scan_edges` call `visit_ambiguous` now?  `false` spares
    /// a moving backend its walk of the heap before it copies.
    #[inline(always)]
    #[cfg(not(feature = "no_stack_scan"))]
    fn owns_ambiguous(&self) -> bool { Self::AMBIGUOUS_ROOTS }
    /// With `AMBIGUOUS_ROOTS`: pass the ambiguous words `obj` owns (what its `scan_edges` would) to
    /// `visit_ambiguous`.  A moving backend asks every object, dead ones not yet finalized included,
    /// before it moves anything; exact slots need not be visited.
    #[inline(always)]
    #[cfg(not(feature = "no_stack_scan"))]
    fn scan_ambiguous<V: RootVisitor<Self>>(&mut self, _obj: &mut Self::Obj, _v: &mut V) {}
    /// For a VERIFY_WB report: which field of `obj` refers to `young`, and where the mutator is.  Must not allocate
    /// from the heap.
    fn describe_edge(&mut self, _obj: &mut Self::Obj, _young: Self::Ref) -> String { String::new() }
}

/// What `GcLang::sweep_weak` asks the backend.
pub trait WeakVisitor<L: GcLang> {
    /// Does the slot's referent survive this collection (immediates do)?  A moving backend
    /// also writes the new reference into the slot.
    fn alive(&mut self, slot: &mut L::Ref) -> bool;
    /// The write barrier for a store `sweep_weak` made into `holder` (the mutator's barrier cannot run inside a
    /// collection).
    #[inline(always)]
    fn barrier_holder(&mut self, _holder: NonNull<L::Obj>) {}
}

/// Receives reference slots.  The same enumeration serves marking, forwarding and
/// pointer update: a moving backend writes the new reference back through `slot`.
pub trait EdgeVisitor<L: GcLang> {
    fn visit(&mut self, slot: &mut L::Ref);
}

/// Receives roots: exact slots (`visit`) and, optionally, ambiguous words.
pub trait RootVisitor<L: GcLang>: EdgeVisitor<L> {
    /// Words that may or may not be references (interior pointers included), such as a
    /// machine stack.  What they designate stays alive and is never moved; the words
    /// themselves are never rewritten.
    fn visit_ambiguous(&mut self, words: &[usize]);
    /// The object being scanned has references the write barrier does not cover (weak slots it does not visit,
    /// memory written without the barrier such as a stack): a generational backend scans it at every minor.
    #[inline(always)]
    fn keep_remembered(&mut self) {}
}

/// A heap layout and collection algorithm for the objects of `L`.
pub trait GcBackend<L: GcLang>: Sized {
    const NAME: &'static str;
    /// Objects can change address in a collection.
    const MOVING: bool;
    /// `RootVisitor::visit_ambiguous` is honoured (referents are pinned).
    const AMBIGUOUS_ROOTS: bool;
    /// Has generations: `collect_minor` is a real minor collection and `barrier` / `barrier_holder` do something.
    const GENERATIONAL: bool = false;

    fn new() -> Self;
    /// Put `obj` in the heap.  A collection, if one is due, goes through `ctl.collect`
    /// with `obj` as the pending object.  The common case must be inlinable.
    /// `make` builds the object: called after the fast-path check so it is written straight into the
    /// slot (an object built first sits on the stack and is copied with loads its stores cannot forward to).
    fn alloc<F: FnOnce() -> L::Obj>(&mut self, lang: &mut L, ctl: &mut Control, make: F) -> NonNull<L::Obj>;
    /// As `alloc`, for an object whose address must never change (a moving backend's non-moving space).
    #[inline(always)]
    fn alloc_fixed<F: FnOnce() -> L::Obj>(&mut self, lang: &mut L, ctl: &mut Control, make: F) -> NonNull<L::Obj> { self.alloc(lang, ctl, make) }
    /// One full collection (called through `Control::collect` only).  `pending` is an
    /// object being allocated and not in the heap yet: its slots are roots.
    fn collect(&mut self, lang: &mut L, pending: Option<&mut L::Obj>);
    /// One minor collection (through `Control::collect_minor` only).
    fn collect_minor(&mut self, lang: &mut L, pending: Option<&mut L::Obj>) { self.collect(lang, pending) }
    /// Should the collection now due be a full one (a generational backend's policy)?
    fn major_due(&mut self) -> bool { true }
    /// Write barrier: `holder` now refers to `v`.
    #[inline(always)]
    fn barrier(&mut self, _holder: NonNull<L::Obj>, _v: L::Ref) {}
    /// Write barrier without the value: some slots of `holder` were overwritten.
    #[inline(always)]
    fn barrier_holder(&mut self, _holder: NonNull<L::Obj>) {}
    /// The barrier's test alone, without the heap: does a store into `holder` need `barrier_holder`?
    #[inline(always)]
    fn barrier_wanted(_holder: NonNull<L::Obj>) -> bool { false }
    /// Objects grew by `bytes` of memory outside the heap (a collection trigger).
    #[inline(always)]
    fn account_external(&mut self, _bytes: usize) {}
    /// Call `f` on every object that is allocated and not yet swept.
    fn each_object<F: FnMut(NonNull<L::Obj>)>(&mut self, f: F);
    fn stats(&self) -> HeapStats;
}

#[derive(Clone, Copy, Default, Debug)]
pub struct HeapStats {
    pub slots: usize,          // capacity in objects
    pub free: usize,
    pub allocated: u64,        // since start
    pub freed: u64,
}

/// What every backend shares: stress mode, GC.disable, collection count and time.
pub struct Control {
    slow: bool,                // stress or the allocation hook: Gc::alloc goes out of line
    hook: bool,                // GcLang::allocated is called (Gc::set_alloc_hook)
    stress: usize,             // collect at every `stress`-th allocation; 0 = off
    stress_count: usize,
    disabled: bool,
    collections: usize,
    minors: usize,             // minor collections (without generations: those that found nothing young)
    allocated_at_gc: u64,      // HeapStats::allocated when the last collection ended
    time: Duration,
    /// GC::Profiler: one record per collection while Some
    pub profile: Option<Vec<GcRecord>>,
}

/// A collection as GC::Profiler reports it: when it started, how long it took, the heap after it.
#[derive(Clone, Copy, Debug)]
pub struct GcRecord { pub at: Instant, pub time: Duration, pub stats: HeapStats }

impl Control {
    /// GC.disable: allocation-driven triggers must not collect (backends check this).
    #[inline(always)] pub fn disabled(&self) -> bool { self.disabled }
    pub fn collections(&self) -> usize { self.collections }
    pub fn minor_collections(&self) -> usize { self.minors }
    pub fn time(&self) -> Duration { self.time }

    /// Run one collection of `b` and account for it.
    pub fn collect<L: GcLang, B: GcBackend<L>>(&mut self, b: &mut B, lang: &mut L, pending: Option<&mut L::Obj>) {
        let t0 = Instant::now();
        b.collect(lang, pending);
        lang.collected();
        self.collections += 1;
        #[cfg(feature = "gc_check")] sched::collected();
        self.allocated_at_gc = b.stats().allocated;
        let t = t0.elapsed();
        self.time += t;
        if let Some(r) = &mut self.profile { r.push(GcRecord { at: t0, time: t, stats: b.stats() }); }
    }

    /// Run one minor collection of a generational `b` and account for it.
    pub fn collect_minor<L: GcLang, B: GcBackend<L>>(&mut self, b: &mut B, lang: &mut L, pending: Option<&mut L::Obj>) {
        let t0 = Instant::now();
        b.collect_minor(lang, pending);
        lang.collected();
        self.collections += 1;
        #[cfg(feature = "gc_check")] sched::collected();
        self.minors += 1;
        self.allocated_at_gc = b.stats().allocated;
        let t = t0.elapsed();
        self.time += t;
        if let Some(r) = &mut self.profile { r.push(GcRecord { at: t0, time: t, stats: b.stats() }); }
    }

    /// The collection an allocation asks for: the backend says whether it is a minor or a full one.
    #[inline(always)]
    pub fn collect_due<L: GcLang, B: GcBackend<L>>(&mut self, b: &mut B, lang: &mut L, pending: Option<&mut L::Obj>) {
        #[cfg(feature = "gc_check")]
        if sched::major() { return self.collect(b, lang, pending); }
        if B::GENERATIONAL && !b.major_due() { self.collect_minor(b, lang, pending) } else { self.collect(b, lang, pending) }
    }
}

/// A heap: backend `B` collecting the objects of language `L`.
pub struct Gc<L: GcLang, B: GcBackend<L>> {
    pub ctl: Control,
    backend: B,
    _lang: PhantomData<fn(L)>,
}

impl<L: GcLang, B: GcBackend<L>> Gc<L, B> {
    const CHECK: () = assert!(!L::AMBIGUOUS_ROOTS || B::AMBIGUOUS_ROOTS, "this backend cannot pin the referents of ambiguous roots");

    pub fn new() -> Self { Self::with_backend(B::new()) }

    /// A heap over a backend built by hand (its own configuration instead of the environment's).
    pub fn with_backend(backend: B) -> Self {
        let () = Self::CHECK;
        Gc { ctl: Control { slow: false, hook: false, stress: 0, stress_count: 0, disabled: false, collections: 0, minors: 0, allocated_at_gc: 0, time: Duration::ZERO, profile: None }, backend, _lang: PhantomData }
    }

    /// Put `obj` in the heap.  May collect: everything the caller still needs must be
    /// reachable from the roots or from `obj` itself (its slots are roots during this call).
    /// The returned pointer is valid until a collection finds the object unreachable.
    #[inline(always)]
    pub fn alloc<F: FnOnce() -> L::Obj>(&mut self, lang: &mut L, make: F) -> NonNull<L::Obj> {
        if self.ctl.slow { return self.alloc_slow(lang, make()); }
        self.backend.alloc(lang, &mut self.ctl, make)
    }

    /// As `alloc`, for an object whose address is kept outside visited slots: it never moves.
    #[inline]
    pub fn alloc_fixed<F: FnOnce() -> L::Obj>(&mut self, lang: &mut L, make: F) -> NonNull<L::Obj> {
        if !B::MOVING { return self.alloc(lang, make); }
        let obj = make();
        #[cfg(not(feature = "gc_check"))]
        let obj = if self.ctl.stress != 0 { self.stress_alloc(lang, obj) } else { obj };
        #[cfg(feature = "gc_check")]
        let obj = if self.ctl.stress != 0 || sched::active() { self.stress_alloc(lang, obj) } else { obj };
        let p = self.backend.alloc_fixed(lang, &mut self.ctl, move || obj);
        if self.ctl.hook { lang.allocated(p, &self.ctl); }
        p
    }

    // stress mode and the allocation hook share the one test on the fast path
    #[cold]
    #[inline(never)]
    fn alloc_slow(&mut self, lang: &mut L, obj: L::Obj) -> NonNull<L::Obj> {
        #[cfg(not(feature = "gc_check"))]
        let obj = if self.ctl.stress != 0 { self.stress_alloc(lang, obj) } else { obj };
        #[cfg(feature = "gc_check")]
        let obj = if self.ctl.stress != 0 || sched::active() { self.stress_alloc(lang, obj) } else { obj };
        let p = self.backend.alloc(lang, &mut self.ctl, move || obj);
        if self.ctl.hook { lang.allocated(p, &self.ctl); }
        p
    }

    #[cfg(not(feature = "gc_check"))]
    #[cold]
    #[inline(never)]
    fn stress_alloc(&mut self, lang: &mut L, mut obj: L::Obj) -> L::Obj {
        if !self.ctl.disabled {
            self.ctl.stress_count += 1;
            if self.ctl.stress_count >= self.ctl.stress {
                self.ctl.stress_count = 0;
                self.ctl.collect_due(&mut self.backend, lang, Some(&mut obj));
            }
        }
        obj
    }

    // gc_check: every allocation takes an ordinal; SARUBY_GC_AT / SARUBY_GC_RANDOM pick the ones that collect (sched.rs)
    #[cfg(feature = "gc_check")]
    #[cold]
    #[inline(never)]
    fn stress_alloc(&mut self, lang: &mut L, mut obj: L::Obj) -> L::Obj {
        let scheduled = sched::tick();
        if !self.ctl.disabled {
            let mut go = scheduled;
            if self.ctl.stress != 0 {
                self.ctl.stress_count += 1;
                if self.ctl.stress_count >= self.ctl.stress { self.ctl.stress_count = 0; go = true; }
            }
            if go { self.ctl.collect_due(&mut self.backend, lang, Some(&mut obj)); }
        }
        obj
    }

    /// Collect now, GC.disable or not.
    pub fn collect(&mut self, lang: &mut L) { self.ctl.collect(&mut self.backend, lang, None) }

    /// A minor collection (young = allocated since the last collection).  Without generations
    /// it is a full one, except when nothing is young: then there is nothing to free.
    pub fn collect_minor(&mut self, lang: &mut L) {
        if B::GENERATIONAL { return self.ctl.collect_minor(&mut self.backend, lang, None); }
        if self.backend.stats().allocated == self.ctl.allocated_at_gc {
            self.ctl.collections += 1;
            self.ctl.minors += 1;
        } else {
            self.collect(lang);
        }
    }

    /// Stress mode: collect at every `n`-th allocation (0 = off).  The test for the rooting discipline.
    #[cfg(not(feature = "gc_check"))]
    pub fn set_stress(&mut self, n: usize) { self.ctl.stress = n; self.ctl.stress_count = 0; self.ctl.slow = n != 0 || self.ctl.hook; }
    #[cfg(feature = "gc_check")]
    pub fn set_stress(&mut self, n: usize) { self.ctl.stress = n; self.ctl.stress_count = 0; self.ctl.slow = n != 0 || self.ctl.hook || sched::active(); }
    /// Call `GcLang::allocated` for every allocation from now on (or stop).  Costs nothing when off.
    #[cfg(not(feature = "gc_check"))]
    pub fn set_alloc_hook(&mut self, on: bool) { self.ctl.hook = on; self.ctl.slow = on || self.ctl.stress != 0; }
    #[cfg(feature = "gc_check")]
    pub fn set_alloc_hook(&mut self, on: bool) { self.ctl.hook = on; self.ctl.slow = on || self.ctl.stress != 0 || sched::active(); }
    pub fn stress(&self) -> usize { self.ctl.stress }
    /// GC.disable / GC.enable; returns the previous state.
    pub fn set_disabled(&mut self, d: bool) -> bool { std::mem::replace(&mut self.ctl.disabled, d) }

    /// Store a reference into a slot of `holder`, with the backend's write barrier.
    /// Mandatory for every such store under a generational backend whose language declares
    /// `GcLang::WRITE_BARRIERS`; the other backends have an empty barrier.
    #[inline(always)]
    pub fn store(&mut self, holder: NonNull<L::Obj>, slot: &mut L::Ref, v: L::Ref) {
        *slot = v;
        self.backend.barrier(holder, v);
    }
    /// The barrier alone, for a slot of `holder` already written with `v`.
    #[inline(always)]
    pub fn barrier(&mut self, holder: NonNull<L::Obj>, v: L::Ref) { self.backend.barrier(holder, v) }
    /// The barrier alone, for slots of `holder` already written (a bulk copy, a side table).
    #[inline(always)]
    pub fn barrier_holder(&mut self, holder: NonNull<L::Obj>) { self.backend.barrier_holder(holder) }
    /// The barrier's test without a borrow of the heap: true when a store into `holder` must call `barrier_holder`.
    #[inline(always)]
    pub fn barrier_wanted(holder: NonNull<L::Obj>) -> bool { B::barrier_wanted(holder) }
    #[inline(always)]
    pub fn account_external(&mut self, bytes: usize) { self.backend.account_external(bytes) }
    /// `f` must not allocate from this heap or collect.
    pub fn each_object<F: FnMut(NonNull<L::Obj>)>(&mut self, f: F) { self.backend.each_object(f) }
    pub fn stats(&self) -> HeapStats { self.backend.stats() }
    pub fn backend_name(&self) -> &'static str { B::NAME }
    pub fn backend(&self) -> &B { &self.backend }
}

/// The header of the object in slot `p`.
///
/// # Safety
/// `p` is a slot of a heap of `L` whose header word is initialized.
#[inline(always)]
unsafe fn header<'a, L: GcLang>(p: *mut L::Obj) -> &'a GcHeader {
    // SAFETY: GcLang puts a GcHeader at this offset; slot memory is never unmapped
    unsafe { &*((p as *const u8).add(L::HEADER_OFFSET) as *const GcHeader) }
}
