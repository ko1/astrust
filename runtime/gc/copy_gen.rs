// Backend "copy_gen": generational copying over the page arena of `copy` (docs/gc_moving.md 14).
// Policy and environment variables follow ASTro's runtime/precise_gc/gc_copy_gen.c, with the values
// koruby_precise is built with, so the two can be compared.
//
// Heap: young pages (allocation, and the survivors of a minor below the promotion age), old pages
// (promoted objects and everything a major keeps) and the non-moving space, which is old.  A header
// carries OLD, DIRTY (in the remembered set) and the age of a young object.
//
// Minor: roots and the remembered set; a young object is copied to the young space (age + 1) or, at the
// promotion age, to the old space.  A promoted object that still refers to a young one is remembered.
// A young page an ambiguous word points into stays where it is: its survivors turn old in place.
// Major: `copy`'s collection over the young and old pages; everything it keeps lands in the old space.
// An object whose scan calls `RootVisitor::keep_remembered` (weak slots, a stack) is in the remembered set
// whenever it is old.
//
// Barrier: `barrier(holder, _)` remembers an old holder that is not DIRTY.  A language without
// `GcLang::WRITE_BARRIERS` gets every old object scanned at each minor instead (Config::remember_all).
use super::arena::{self, Arena, Fixed, FREE, FWD, NONE, PAGE_SHIFT, P_FIXED};
use super::pages::PAGE_BYTES;
use super::{header, Control, EdgeVisitor, GcBackend, GcLang, HeapStats, RootVisitor, WeakVisitor};
use std::marker::PhantomData;
use std::ptr::NonNull;

const OLD: u32 = 32;
const DIRTY: u32 = 64;               // old: in the remembered set
const MARK_MINOR: u32 = 128;         // a page pinned by this minor: reached (stale on old objects, never read there)
const AGE_SHIFT: u32 = 8;
const AGE_MASK: u32 = 3 << AGE_SHIFT;

const P_YOUNG: u8 = 1;
const P_OLD: u8 = 4;
const P_PIN: u8 = 6;                 // during a minor: a young page pinned where it stands
const P_FROM: u8 = 7;                // during a collection: the pages being evacuated

/// gc_copy_gen.c's PROMOTE_AGE, MAJOR_THRESHOLD_MIN / _FACTOR, MAX_REMSET_ENTRIES.
pub const PROMOTE_AGE: u32 = 3;
pub const MAJOR_THRESHOLD_MIN: usize = 16 << 20;
pub const MAJOR_THRESHOLD_FACTOR: usize = 2;
pub const MAX_REMSET: usize = 1 << 17;
/// The initial young size: koruby_precise's Makefile GC_YOUNG_MB (gc.h's ARO_GC_YOUNG_MB default is 16).
pub const YOUNG_BYTES: usize = 8 << 20;
pub const ARENA_BYTES: usize = 64 << 30;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// A collection when the young space reaches this size (it is resized after each minor).
    pub young_bytes: usize,
    /// A major when the bytes promoted (or external bytes reported) since the last one pass max(this, FACTOR x live).
    pub major_threshold_min: usize,
    pub promote_age: u32,
    /// Every n-th collection is a major (0: off).
    pub major_every: u32,
    pub young_fixed: bool,
    pub grow_div: usize,
    pub shrink_div: usize,
    pub shrink_n: usize,
    pub young_log: bool,
    /// Before each minor, abort on an old object that is not remembered and refers to a young one (with
    /// `remember_all` too: the barriers are checked while nothing relies on them).
    pub verify_wb: bool,
    /// VERIFY_WB reports each such edge (`GcLang::describe_edge`) and remembers the holder instead of aborting
    /// (`ARO_GC_VERIFY_WB=report`): the inventory of the stores left without a barrier.
    pub verify_wb_report: bool,
    /// No remembered set is trusted: every old object is a root of each minor.
    pub remember_all: bool,
    pub purge: bool,
    pub release_from: bool,
    pub arena_bytes: usize,
}

impl Config {
    /// The defaults; `barriers`: the language's stores go through the barrier.
    pub fn new(check: bool, barriers: bool) -> Config {
        Config { young_bytes: YOUNG_BYTES, major_threshold_min: MAJOR_THRESHOLD_MIN, promote_age: PROMOTE_AGE, major_every: 0, young_fixed: false,
                 grow_div: 4, shrink_div: 16, shrink_n: 8, young_log: false, verify_wb: check && barriers, verify_wb_report: false, remember_all: !barriers,
                 purge: check, release_from: false, arena_bytes: ARENA_BYTES }
    }

    /// ARO_GC_YOUNG_INIT_MB, ARO_GC_MAJOR_EVERY, ARO_GC_YOUNG_FIXED / _GROW / _SHRINK / _SHRINK_N / _LOG, ARO_GC_VERIFY_WB
    /// as gc_copy_gen.c reads them; ASTRO_GC_PURGE / ASTRO_GC_RELEASE_FROM / ASTRO_GC_THRESHOLD_MIN (the major
    /// threshold's minimum) as gc_copy.c; ARO_GC_REMEMBER_ALL is ours.
    pub fn from_env(check: bool, barriers: bool) -> Config {
        let set = |n: &str| std::env::var_os(n).is_some();
        let num = |n: &str| std::env::var(n).ok().and_then(|s| s.parse::<usize>().ok());
        let knob = |n: &str, dflt: usize, min: usize| num(n).filter(|&v| v >= min).unwrap_or(dflt);
        let d = Config::new(check, barriers);
        Config {
            young_bytes: num("ARO_GC_YOUNG_INIT_MB").filter(|&n| n > 0).map_or(d.young_bytes, |n| n << 20),
            major_threshold_min: num("ASTRO_GC_THRESHOLD_MIN").filter(|&n| n > 0).unwrap_or(d.major_threshold_min),
            major_every: num("ARO_GC_MAJOR_EVERY").unwrap_or(0) as u32,
            young_fixed: set("ARO_GC_YOUNG_FIXED"),
            grow_div: knob("ARO_GC_YOUNG_GROW", 4, 1),
            shrink_div: knob("ARO_GC_YOUNG_SHRINK", 16, 1),
            shrink_n: knob("ARO_GC_YOUNG_SHRINK_N", 8, 0),
            young_log: set("ARO_GC_YOUNG_LOG"),
            verify_wb: d.verify_wb || set("ARO_GC_VERIFY_WB"),
            verify_wb_report: std::env::var_os("ARO_GC_VERIFY_WB").is_some_and(|v| v == "report"),
            remember_all: d.remember_all || set("ARO_GC_REMEMBER_ALL"),
            purge: check || set("ASTRO_GC_PURGE"),
            release_from: set("ASTRO_GC_RELEASE_FROM"),
            ..d
        }
    }
}

fn die(what: &str) -> ! { arena::die("copy_gen", what) }

pub struct CopyGen<L: GcLang, const CHECK: bool = false> {
    top: *mut L::Obj,          // young bump range: top..end in page `page`
    end: *mut L::Obj,
    page: usize,
    counted: *mut L::Obj,      // the bump page's objects below this are counted (or are copies)
    otop: *mut L::Obj,         // old bump range, in page `opage` (the last of `old`)
    oend: *mut L::Obj,
    opage: usize,
    a: Arena,
    young: Vec<u32>,           // in allocation order; the bump page is the last
    old: Vec<u32>,
    f: Fixed<L, CHECK>,        // the non-moving space (old)
    remset: Vec<*mut L::Obj>,  // DIRTY objects
    remset_overflow: bool,     // some DIRTY objects are not in `remset`: the next minor walks the old space
    cfg: Config,
    young_bytes: usize,
    young_sparse: usize,       // minors in a row that kept little
    promote_age: u32,          // adaptive: 0..=cfg.promote_age
    old_since_major: usize,    // bytes
    external_since_major: usize,
    major_threshold: usize,
    major_tick: u32,
    allocated: u64,
    freed: u64,
    pub minors: u64,
    pub majors: u64,
    pub promoted: u64,         // objects made old by minors, since start
    pub pinned_pages: u64,     // pages made non-moving by ambiguous roots or pin(), since start
    _l: PhantomData<fn(L)>,
}

impl<L: GcLang, const CHECK: bool> CopyGen<L, CHECK> {
    const SLOT: usize = Fixed::<L, CHECK>::SLOT;
    const PER_PAGE: usize = Fixed::<L, CHECK>::PER_PAGE;

    pub fn with_config(cfg: Config) -> Self {
        let null = std::ptr::null_mut();
        let a = Arena::new("copy_gen", cfg.arena_bytes, cfg.purge, cfg.release_from);
        CopyGen { top: null, end: null, page: NONE, counted: null, otop: null, oend: null, opage: NONE, f: Fixed::new(a.npages), a,
                  young: vec![], old: vec![], remset: vec![], remset_overflow: false, cfg, young_bytes: cfg.young_bytes, young_sparse: 0,
                  promote_age: cfg.promote_age, old_since_major: 0, external_since_major: 0, major_threshold: cfg.major_threshold_min,
                  major_tick: 0, allocated: 0, freed: 0, minors: 0, majors: 0, promoted: 0, pinned_pages: 0, _l: PhantomData }
    }

    pub fn purge(&self) -> bool { self.a.purge }
    /// The major threshold now (bytes).
    pub fn threshold(&self) -> usize { self.major_threshold }
    pub fn young_bytes(&self) -> usize { self.young_bytes }
    pub fn promote_age(&self) -> u32 { self.promote_age }
    pub fn remember_all(&self) -> bool { self.cfg.remember_all }
    /// Entries of the remembered set now.
    pub fn remembered(&self) -> usize { self.remset.len() }
    pub fn fixed_pages(&self) -> usize { self.f.pages.len() }
    /// Is `p` not an object of the heap as it is now (a released or never-used page, or outside the arena)?
    /// Same contract as `Copy::is_stale`; only between collections.
    pub fn is_stale(&self, p: *const L::Obj) -> bool {
        let pg = (p as usize).wrapping_sub(self.a.base) >> PAGE_SHIFT;
        !matches!(self.a.state.get(pg), Some(&st) if st == P_YOUNG || st == P_OLD || st == P_FIXED)
    }
    /// Does `obj` keep its address (the non-moving space, or not in the arena)?
    pub fn is_fixed(&self, obj: NonNull<L::Obj>) -> bool { self.a.page_of(obj.as_ptr() as usize).is_none_or(|pg| self.a.state[pg] == P_FIXED) }
    /// Is the object at `p` old (false: young)?
    pub fn is_old(&self, p: NonNull<L::Obj>) -> bool {
        // SAFETY: an object of this heap (the caller's): its header is initialized
        unsafe { header::<L>(p.as_ptr()) }.get() & OLD != 0
    }

    #[inline(always)]
    fn slot(&self, page: usize, i: usize) -> *mut L::Obj { Fixed::<L, CHECK>::slot(&self.a, page, i) }

    /// The link word of slot `p`.
    ///
    /// # Safety
    /// `p` is a slot of a readable page of ours.
    #[inline(always)]
    unsafe fn link(p: *mut L::Obj) -> *mut *mut L::Obj { unsafe { Fixed::<L, CHECK>::link(p) } }   // SAFETY: the caller's

    /// Slots of a moving page handed out.
    #[inline(always)]
    fn extent(&self, pg: usize) -> usize {
        if pg == self.page { (self.top as usize - self.a.addr(pg)) / Self::SLOT }
        else if pg == self.opage { (self.otop as usize - self.a.addr(pg)) / Self::SLOT }
        else { self.a.used[pg] as usize }
    }

    /// Count the young bump page's allocations so far.
    fn count(&mut self) {
        self.allocated += ((self.top as usize - self.counted as usize) / Self::SLOT) as u64;
        self.counted = self.top;
    }

    /// The young bump page takes no more objects.
    fn close(&mut self) {
        if self.page == NONE { return; }
        self.a.used[self.page] = self.extent(self.page) as u16;
        let null = std::ptr::null_mut();
        (self.page, self.top, self.end, self.counted) = (NONE, null, null, null);
    }

    fn oclose(&mut self) {
        if self.opage == NONE { return; }
        self.a.used[self.opage] = self.extent(self.opage) as u16;
        let null = std::ptr::null_mut();
        (self.opage, self.otop, self.oend) = (NONE, null, null);
    }

    fn next_young(&mut self) {
        self.close();
        let pg = self.a.take();
        self.a.state[pg] = P_YOUNG;
        self.young.push(pg as u32);
        self.page = pg;
        self.top = self.slot(pg, 0);
        self.end = self.slot(pg, Self::PER_PAGE);
        self.counted = self.top;
    }

    fn next_old(&mut self) {
        self.oclose();
        let pg = self.a.take();
        self.a.state[pg] = P_OLD;
        self.old.push(pg as u32);
        self.opage = pg;
        self.otop = self.slot(pg, 0);
        self.oend = self.slot(pg, Self::PER_PAGE);
    }

    /// An unused slot of the young space, for a copy.
    #[inline(always)]
    fn young_slot(&mut self) -> *mut L::Obj {
        if self.top == self.end { self.next_young(); }
        let n = self.top;
        // SAFETY: top < end: inside the bump page
        self.top = unsafe { n.add(1) };
        n
    }

    /// An unused slot of the old space, for a copy.
    #[inline(always)]
    fn old_slot(&mut self) -> *mut L::Obj {
        if self.otop == self.oend { self.next_old(); }
        let n = self.otop;
        // SAFETY: otop < oend: inside the old bump page
        self.otop = unsafe { n.add(1) };
        n
    }

    /// Full young pages reach the young size.
    fn young_full(&self) -> bool {
        let open = self.page != NONE && self.extent(self.page) < Self::PER_PAGE;
        (self.young.len() - open as usize) * PAGE_BYTES >= self.young_bytes
    }

    #[inline(always)]
    fn due(&self) -> bool { self.external_since_major > self.major_threshold || self.young_full() }

    #[cold]
    #[inline(never)]
    fn alloc_cold(&mut self, lang: &mut L, ctl: &mut Control, mut obj: L::Obj) -> NonNull<L::Obj> {
        self.count();
        if !ctl.disabled() && self.due() {
            ctl.collect_due(self, lang, Some(&mut obj));
            // a minor that kept a young space's worth (the young size is fixed): everything to the old space
            if self.young_full() { ctl.collect(self, lang, Some(&mut obj)); }
        }
        // account_external may have closed the range of a page that has room
        if self.page != NONE { self.end = self.slot(self.page, Self::PER_PAGE); }
        if self.top == self.end { self.next_young(); }
        let p = self.top;
        // SAFETY: top < end: an unused slot of the bump page
        unsafe {
            p.write(obj);
            self.top = p.add(1);
            NonNull::new_unchecked(p)
        }
    }

    fn push_rem(&mut self, p: *mut L::Obj) {
        if self.remset_overflow { return; }
        if self.remset.len() >= MAX_REMSET { self.remset_overflow = true; return; }
        self.remset.push(p);
    }

    // the barrier's slow path: an old object that is not DIRTY
    #[cold]
    #[inline(never)]
    fn remember(&mut self, p: *mut L::Obj) {
        // SAFETY: the barrier's holder: an object of this heap
        let h = unsafe { header::<L>(p) };
        h.set(h.get() | DIRTY);
        self.push_rem(p);
    }

    /// (page, extent) of the old space's pages, moving then non-moving.
    fn old_extents(&self) -> Vec<(usize, usize)> {
        self.old.iter().chain(&self.f.pages).map(|&pg| (pg as usize, self.extent(pg as usize))).collect()
    }

    /// Call `f` on the objects of the pages (a non-moving page's free slots are skipped).
    fn page_objects<F: FnMut(*mut L::Obj)>(&self, pages: &[(usize, usize)], f: &mut F) {
        for &(pg, n) in pages {
            let fixed = self.a.state[pg] == P_FIXED;
            for i in 0..n {
                let p = self.slot(pg, i);
                // SAFETY: a slot below its page's extent: an object, or (non-moving) a free slot with a header
                unsafe { if !fixed || header::<L>(p).get() & FREE == 0 { f(p); } }
            }
        }
    }

    /// Finalize what the collection did not reach in the evacuated pages, and release them.
    fn finalize_from(&mut self, lang: &mut L, from: &mut [u32]) -> u64 {
        let mut dead = 0;
        for &pg in from.iter() {
            let pg = pg as usize;
            for i in 0..self.a.used[pg] as usize {
                let p = self.slot(pg, i);
                // SAFETY: below the bump extent every slot holds an object or a forwarded husk; an
                // object without FWD was not reached, so nothing refers to it
                unsafe { if header::<L>(p).get() & FWD == 0 { lang.finalize(NonNull::new_unchecked(p)); dead += 1; } }
            }
        }
        self.a.release_all(from);
        dead
    }

    /// ARO_GC_VERIFY_WB: an old object that is not remembered must not refer to a young one.
    fn verify(&mut self, lang: &mut L) {
        let pages = self.old_extents();
        let report = self.cfg.verify_wb_report;
        let mut v = Verify { b: self, holder: std::ptr::null_mut(), report, found: vec![] };
        for (pg, n) in pages {
            let fixed = v.b.a.state[pg] == P_FIXED;
            for i in 0..n {
                let p = v.b.slot(pg, i);
                // SAFETY: a slot below its page's extent: an object or a free slot with a header
                let fl = unsafe { header::<L>(p) }.get();
                if fl & DIRTY != 0 || (fixed && fl & FREE != 0) { continue; }
                v.holder = p;
                // SAFETY: an initialized old object; the mutator is stopped
                lang.scan_edges(unsafe { &mut *p }, &mut v);
            }
        }
        let found = std::mem::take(&mut v.found);
        let mut last = std::ptr::null_mut();
        for (p, young) in found {
            if p == last { continue; }
            last = p;
            // SAFETY: as above
            let what = lang.describe_edge(unsafe { &mut *p }, young);
            eprintln!("VERIFY_WB: old object {p:p}, not remembered, refers to young: {what}");
            self.remember(p);
        }
    }

    // gc_copy_gen.c young_resize: double while a minor keeps more than young / grow_div; halve after shrink_n minors
    // in a row that kept less than young / shrink_div, not below the initial size
    fn resize(&mut self, kept: usize) {
        let before = self.young_bytes;
        if self.cfg.young_fixed {
        } else if kept > before / self.cfg.grow_div {
            while kept > self.young_bytes / self.cfg.grow_div { self.young_bytes *= 2; }
            self.young_sparse = 0;
        } else if self.cfg.shrink_n != 0 && kept < before / self.cfg.shrink_div && before > self.cfg.young_bytes {
            self.young_sparse += 1;
            if self.young_sparse >= self.cfg.shrink_n {
                self.young_bytes = before / 2;
                self.young_sparse = 0;
            }
        } else {
            self.young_sparse = 0;
        }
    }

    /// The moving pages become the evacuated space.
    fn retire(&mut self, pages: &[u32]) { for &pg in pages { self.a.state[pg as usize] = P_FROM; } }

    fn minor(&mut self, lang: &mut L, pending: Option<&mut L::Obj>) {
        let t0 = if self.cfg.young_log { Some(std::time::Instant::now()) } else { None };
        self.count();
        self.close();
        if self.cfg.verify_wb { self.verify(lang); }
        let mut from = std::mem::take(&mut self.young);
        self.retire(&from);
        let used: usize = from.iter().map(|&pg| self.a.used[pg as usize] as usize).sum();
        let old_pages = self.old_extents();
        // the promoted objects start here
        let cursor = (if self.opage == NONE { self.old.len() } else { self.old.len() - 1 }, if self.opage == NONE { 0 } else { self.extent(self.opage) });

        let (mut roots, mut pinned) = (vec![], vec![]);
        if L::AMBIGUOUS_ROOTS {
            let mut pin = Pinner { b: self, major: false, roots: Some(vec![]), pinned: vec![] };
            lang.visit_roots(&mut pin);
            if lang.owns_ambiguous() {
                // an old owner is not scanned by this minor: its words are roots; a young one's are marked when it is scanned
                pin.ask(lang, &old_pages);
                let r = pin.roots.take();
                let young: Vec<(usize, usize)> = from.iter().map(|&pg| (pg as usize, pin.b.a.used[pg as usize] as usize)).collect();
                pin.ask(lang, &young);
                pin.roots = r;
            }
            roots = pin.roots.take().unwrap();
            pinned = pin.pinned;
            let a = &self.a;
            from.retain(|&pg| a.state[pg as usize] == P_FROM);
        }

        let mut f = Fwd::<L, CHECK, false> { b: self, grey: Vec::with_capacity(256), moved: vec![], in_roots: true, saw_young: false, promoted: 0, cursor: (0, 0) };
        for w in roots { if let Some(pg) = f.b.a.page_of(w) { if f.b.a.state[pg] == P_PIN { f.mark_word(w, pg); } } }
        lang.visit_roots(&mut f);
        if let Some(o) = pending { f.pending(lang, o); }
        f.in_roots = false;
        // the remembered set (or every old object): an object that still reaches the young space is remembered again
        let rem = std::mem::take(&mut f.b.remset);
        if f.b.cfg.remember_all || f.b.remset_overflow {
            let all = f.b.cfg.remember_all;
            f.b.remset_overflow = false;
            for &(pg, n) in &old_pages {
                let fixed = f.b.a.state[pg] == P_FIXED;
                for i in 0..n {
                    let p = f.b.slot(pg, i);
                    // SAFETY: a slot below its page's extent: an object or a free slot with a header
                    let h = unsafe { header::<L>(p) };
                    let fl = h.get();
                    if (fixed && fl & FREE != 0) || !(all || fl & DIRTY != 0) { continue; }
                    h.set(fl & !DIRTY);
                    f.scan_old(lang, p);
                }
            }
        } else {
            for p in rem {
                // SAFETY: a remembered object: old, so not moved or freed since it was pushed
                let h = unsafe { header::<L>(p) };
                let fl = h.get();
                if fl & DIRTY == 0 { continue; }
                h.set(fl & !DIRTY);
                f.scan_old(lang, p);
            }
        }
        f.cursor = cursor;
        f.drain(lang);
        let mut promoted = f.promoted;

        lang.sweep_weak(&mut Survivors::<L, CHECK, false> { b: self });
        let mut dead = self.finalize_from(lang, &mut from);
        for pg in pinned {
            let (live, d, keep) = self.f.sweep_page(&mut self.a, lang, pg, MARK_MINOR);
            promoted += live;
            dead += d;
            if keep {
                self.a.state[pg] = P_FIXED;
                self.f.pages.push(pg as u32);
                self.f.offer(&self.a, pg);
            }
        }

        self.counted = self.top;
        self.freed += dead;
        self.minors += 1;
        self.promoted += promoted as u64;
        self.old_since_major += promoted * Self::SLOT;
        let kept_young: usize = self.young.iter().map(|&pg| self.extent(pg as usize)).sum::<usize>() * Self::SLOT;
        let (used, kept) = (used * Self::SLOT, kept_young + promoted * Self::SLOT);
        // ADAPTAGE: while minors keep most of what they find, promote one survival sooner; s > 0.6 / s < 0.4
        let a = self.promote_age as usize;
        if used >= self.young_bytes / 2 {
            if kept * (10 + 6 * a) > 6 * (a + 1) * used { self.promote_age = self.promote_age.saturating_sub(1); }
            else if kept * (10 + 4 * a) < 4 * (a + 1) * used { self.promote_age = self.cfg.promote_age; }
        }
        let before = self.young_bytes;
        self.resize(kept_young);
        if let Some(t0) = t0 {
            eprintln!("ygc minor={} used={}K kept={}K promoted={}K us={} young={}M->{}M", self.minors, used >> 10, kept_young >> 10,
                      (promoted * Self::SLOT) >> 10, t0.elapsed().as_micros(), before >> 20, self.young_bytes >> 20);
        }
    }

    fn major(&mut self, lang: &mut L, pending: Option<&mut L::Obj>) {
        self.count();
        self.close();
        self.oclose();
        let mut from = std::mem::take(&mut self.young);
        from.append(&mut self.old);
        self.retire(&from);
        self.remset.clear();
        self.remset_overflow = false;

        let mut roots = vec![];
        if L::AMBIGUOUS_ROOTS {
            let mut pin = Pinner { b: self, major: true, roots: Some(vec![]), pinned: vec![] };
            lang.visit_roots(&mut pin);
            roots = pin.roots.take().unwrap();
            if lang.owns_ambiguous() {
                let pages: Vec<(usize, usize)> = from.iter().chain(&pin.b.f.pages).map(|&pg| (pg as usize, pin.b.a.used[pg as usize] as usize)).collect();
                pin.ask(lang, &pages);
            }
            let (a, fixed) = (&self.a, &mut self.f.pages);
            from.retain(|&pg| a.state[pg as usize] == P_FROM || { fixed.push(pg); false });
        }

        let mut f = Fwd::<L, CHECK, true> { b: self, grey: Vec::with_capacity(256), moved: vec![], in_roots: true, saw_young: false, promoted: 0, cursor: (0, 0) };
        for w in roots { if let Some(pg) = f.b.a.page_of(w) { f.mark_word(w, pg); } }
        lang.visit_roots(&mut f);
        if let Some(o) = pending { f.pending(lang, o); }
        f.in_roots = false;
        f.drain(lang);

        lang.sweep_weak(&mut Survivors::<L, CHECK, true> { b: self });
        let dead = self.finalize_from(lang, &mut from);
        let (fixed_live, fixed_dead) = self.f.sweep(&mut self.a, lang);

        self.freed += dead + fixed_dead;
        self.majors += 1;
        let live = self.old.iter().map(|&pg| self.extent(pg as usize)).sum::<usize>() + fixed_live;
        self.old_since_major = 0;
        self.external_since_major = 0;
        self.major_threshold = (live * Self::SLOT * MAJOR_THRESHOLD_FACTOR).max(self.cfg.major_threshold_min);
        if self.cfg.young_log { eprintln!("ygc major={} live={}K", self.majors, (live * Self::SLOT) >> 10); }
    }
}

// The pass before anything moves: pages designated by ambiguous words become non-moving.
struct Pinner<'a, L: GcLang, const CHECK: bool> {
    b: &'a mut CopyGen<L, CHECK>,
    major: bool,
    roots: Option<Vec<usize>>,     // the words kept as roots
    pinned: Vec<usize>,            // minor: the young pages pinned
}

impl<L: GcLang, const CHECK: bool> Pinner<'_, L, CHECK> {
    /// Ask the objects of `pages` (page, extent) for the ambiguous words they own.
    fn ask(&mut self, lang: &mut L, pages: &[(usize, usize)]) {
        for &(pg, n) in pages {
            for i in 0..n {
                let p = self.b.slot(pg, i);
                // SAFETY: below its page's extent: an object (dead ones are not finalized yet) or a free slot with a header
                unsafe { if header::<L>(p).get() & FREE == 0 { lang.scan_ambiguous(&mut *p, self); } }
            }
        }
    }
}

impl<L: GcLang, const CHECK: bool> EdgeVisitor<L> for Pinner<'_, L, CHECK> {
    #[inline(always)]
    fn visit(&mut self, _: &mut L::Ref) {}
}

impl<L: GcLang, const CHECK: bool> RootVisitor<L> for Pinner<'_, L, CHECK> {
    fn visit_ambiguous(&mut self, words: &[usize]) {
        for &w in words {
            let Some(pg) = self.b.a.page_of(w) else { continue };
            let st = self.b.a.state[pg];
            if st == P_FROM {
                let used = self.b.a.used[pg] as usize;
                if (w - self.b.a.addr(pg)) / CopyGen::<L, CHECK>::SLOT >= used { continue; }
                if self.major {
                    self.b.f.add(&mut self.b.a, pg, used);
                } else {
                    // not offered to alloc_fixed before its sweep
                    self.b.f.adopt(&mut self.b.a, pg, used);
                    self.b.a.state[pg] = P_PIN;
                    self.pinned.push(pg);
                }
                self.b.pinned_pages += 1;
            } else if st != if self.major { P_FIXED } else { P_PIN } {
                continue;
            }
            if let Some(r) = &mut self.roots { r.push(w); }
        }
    }
}

// The tracing visitor of a minor (MAJOR = false) or a major collection.
struct Fwd<'a, L: GcLang, const CHECK: bool, const MAJOR: bool> {
    b: &'a mut CopyGen<L, CHECK>,
    grey: Vec<*mut L::Obj>,                    // marked non-moving objects not scanned yet
    moved: Vec<(*mut L::Obj, *mut L::Obj)>,    // copies GcLang::moved is to hear about
    in_roots: bool,
    saw_young: bool,                           // the object being scanned refers to the young space (a major: asked to stay remembered)
    promoted: usize,                           // minor: objects copied to the old space
    cursor: (usize, usize),                    // minor: the next promoted object to scan (index in `old`, slot)
}

impl<L: GcLang, const CHECK: bool, const MAJOR: bool> Fwd<'_, L, CHECK, MAJOR> {
    /// `p` is a slot of non-moving page `pg` (a minor: of a page it pinned).
    #[inline(always)]
    fn mark(&mut self, p: *mut L::Obj, pg: usize) {
        // SAFETY: a slot of a non-moving page: its header is initialized
        let h = unsafe { header::<L>(p) };
        let f = h.get();
        let m = if MAJOR { self.b.f.mark } else { MARK_MINOR };
        if f & (m | FREE) != 0 { return; }
        // old from here on, not remembered, no age
        h.set(m | OLD);
        self.b.f.marks[pg] += 1;
        self.grey.push(p);
    }

    #[cold]
    #[inline(never)]
    fn stale(&self, p: *mut L::Obj, st: Option<u8>) -> ! {
        die(&format!("a visited slot holds {p:p}, which is {} (a stale reference: a root the collector was not shown)",
                     if st.is_some() { "in a released page" } else { "outside the heap" }))
    }

    // the object an ambiguous word designates in a non-moving page
    fn mark_word(&mut self, w: usize, pg: usize) {
        let i = (w - self.b.a.addr(pg)) / CopyGen::<L, CHECK>::SLOT;
        if i < self.b.a.used[pg] as usize { self.mark(self.b.slot(pg, i), pg); }
    }

    // out of line: scan_edges is inlined into drain only
    #[inline(never)]
    fn pending(&mut self, lang: &mut L, obj: &mut L::Obj) { lang.scan_edges(obj, self); }

    /// Scan old object `p`: remembered if it refers to the young space or asks for it (keep_remembered).
    #[inline(never)]
    fn scan_old(&mut self, lang: &mut L, p: *mut L::Obj) {
        self.saw_young = false;
        // SAFETY: an initialized old object (a minor: a dead one is not finalized before a major); the mutator is stopped
        lang.scan_edges(unsafe { &mut *p }, self);
        if self.saw_young {
            // SAFETY: as above
            let h = unsafe { header::<L>(p) };
            if h.get() & DIRTY == 0 { h.set(h.get() | DIRTY); self.b.push_rem(p); }
        }
    }

    /// The next object of `pages` at the cursor, if one has been copied there.
    #[inline(always)]
    fn next(b: &CopyGen<L, CHECK>, pages: &[u32], bump: usize, cur: &mut (usize, usize)) -> Option<*mut L::Obj> {
        loop {
            let pg = *pages.get(cur.0)? as usize;
            if cur.1 < b.extent(pg) {
                cur.1 += 1;
                return Some(b.slot(pg, cur.1 - 1));
            }
            if pg == bump { return None; }
            *cur = (cur.0 + 1, 0);
        }
    }

    fn drain(&mut self, lang: &mut L) {
        let mut ycur = (0, 0);
        loop {
            // side tables are rekeyed before the copy is scanned
            // SAFETY: (from, to) of a copy made by visit: a husk's address and the live copy, which nothing else borrows
            while let Some((a, b)) = self.moved.pop() { unsafe { lang.moved(NonNull::new_unchecked(a), &mut *b); } }
            if let Some(p) = self.grey.pop() {
                self.scan_old(lang, p);
                continue;
            }
            let mut c = self.cursor;
            if let Some(p) = Self::next(self.b, &self.b.old, self.b.opage, &mut c) {
                self.cursor = c;
                self.scan_old(lang, p);
                continue;
            }
            self.cursor = c;
            if MAJOR { break; }
            let Some(p) = Self::next(self.b, &self.b.young, self.b.page, &mut ycur) else { break };
            // SAFETY: a copy made by this minor, below its page's extent
            lang.scan_edges(unsafe { &mut *p }, self);
        }
    }
}

impl<L: GcLang, const CHECK: bool, const MAJOR: bool> EdgeVisitor<L> for Fwd<'_, L, CHECK, MAJOR> {
    #[inline]
    fn visit(&mut self, slot: &mut L::Ref) {
        let Some(p) = L::as_object(*slot) else { return };
        let p = p.as_ptr();
        let pg = (p as usize).wrapping_sub(self.b.a.base) >> PAGE_SHIFT;
        let st = self.b.a.state.get(pg).copied();
        if st == Some(P_FROM) {
            // SAFETY: an object or a husk of an evacuated page (GcLang::as_object contract); the copy goes to an
            // unused slot of a bump page
            unsafe {
                let h = header::<L>(p);
                let f = h.get();
                if f & FWD != 0 {
                    *slot = L::from_object(NonNull::new_unchecked(CopyGen::<L, CHECK>::link(p).read()));
                    if f & OLD == 0 { self.saw_young = true; }
                    return;
                }
                let age = (f & AGE_MASK) >> AGE_SHIFT;
                let n = if MAJOR || age >= self.b.promote_age {
                    let n = self.b.old_slot();
                    std::ptr::copy_nonoverlapping(p, n, 1);
                    header::<L>(n).set(OLD);
                    // the husk says where its copy went
                    h.set(FWD | OLD);
                    self.promoted += 1;
                    n
                } else {
                    let n = self.b.young_slot();
                    std::ptr::copy_nonoverlapping(p, n, 1);
                    header::<L>(n).set((age + 1) << AGE_SHIFT);
                    h.set(FWD);
                    self.saw_young = true;
                    n
                };
                CopyGen::<L, CHECK>::link(p).write(n);
                *slot = L::from_object(NonNull::new_unchecked(n));
                if L::wants_moved(&*n) { self.moved.push((p, n)); }
            }
        } else if st == Some(if MAJOR { P_FIXED } else { P_PIN }) {
            self.mark(p, pg);
        } else if st == Some(P_YOUNG) && !MAJOR {
            self.saw_young = true;
        } else if st != Some(P_OLD) && (MAJOR || st != Some(P_FIXED)) {
            self.stale(p, st);
        }
    }
}

impl<L: GcLang, const CHECK: bool, const MAJOR: bool> RootVisitor<L> for Fwd<'_, L, CHECK, MAJOR> {
    fn visit_ambiguous(&mut self, words: &[usize]) {
        // those of visit_roots were recorded by the pin pass (this call scans other frames of the running stack)
        if self.in_roots { return; }
        for &w in words {
            let Some(pg) = self.b.a.page_of(w) else { continue };
            let st = self.b.a.state[pg];
            if st == if MAJOR { P_FIXED } else { P_PIN } { self.mark_word(w, pg); }
            else if st == P_FROM && (w - self.b.a.addr(pg)) / CopyGen::<L, CHECK>::SLOT < self.b.a.used[pg] as usize {
                die("an object's ambiguous word was not seen by the pin pass (GcLang::owns_ambiguous / scan_ambiguous)");
            }
        }
    }

    // what the barrier does not cover may refer to the young space
    #[inline(always)]
    fn keep_remembered(&mut self) { self.saw_young = true; }
}

// after tracing: copied or marked means alive; a minor does not judge the old space
struct Survivors<'a, L: GcLang, const CHECK: bool, const MAJOR: bool> { b: &'a mut CopyGen<L, CHECK> }
impl<L: GcLang, const CHECK: bool, const MAJOR: bool> WeakVisitor<L> for Survivors<'_, L, CHECK, MAJOR> {
    fn barrier_holder(&mut self, holder: NonNull<L::Obj>) { GcBackend::barrier_holder(self.b, holder) }
    fn alive(&mut self, slot: &mut L::Ref) -> bool {
        let Some(p) = L::as_object(*slot) else { return true };
        let p = p.as_ptr();
        let Some(pg) = self.b.a.page_of(p as usize) else { return false };
        let st = self.b.a.state[pg];
        if st == P_OLD || (!MAJOR && (st == P_YOUNG || st == P_FIXED)) { return true; }
        if st != P_FROM && st != if MAJOR { P_FIXED } else { P_PIN } { return false; }
        // SAFETY: a slot of a readable page of ours with an object or a husk
        let f = unsafe { header::<L>(p) }.get();
        if st != P_FROM { return f & FREE == 0 && f & if MAJOR { self.b.f.mark } else { MARK_MINOR } != 0; }
        if f & FWD == 0 { return false; }
        // SAFETY: a husk: its link word holds the copy's address
        *slot = L::from_object(unsafe { NonNull::new_unchecked(CopyGen::<L, CHECK>::link(p).read()) });
        true
    }
}

// VERIFY_WB: the edges of an old object that is not remembered
struct Verify<'a, L: GcLang, const CHECK: bool> { b: &'a CopyGen<L, CHECK>, holder: *mut L::Obj, report: bool, found: Vec<(*mut L::Obj, L::Ref)> }
impl<L: GcLang, const CHECK: bool> EdgeVisitor<L> for Verify<'_, L, CHECK> {
    fn visit(&mut self, slot: &mut L::Ref) {
        let Some(p) = L::as_object(*slot) else { return };
        if self.b.a.page_of(p.as_ptr() as usize).is_some_and(|pg| self.b.a.state[pg] == P_YOUNG) {
            if self.report { self.found.push((self.holder, *slot)); return; }
            die(&format!("VERIFY_WB: old object {:p}, not remembered, refers to young {:p} (a store without the write barrier)", self.holder, p.as_ptr()));
        }
    }
}
impl<L: GcLang, const CHECK: bool> RootVisitor<L> for Verify<'_, L, CHECK> { fn visit_ambiguous(&mut self, _: &[usize]) {} }

impl<L: GcLang, const CHECK: bool> GcBackend<L> for CopyGen<L, CHECK> {
    const NAME: &'static str = if CHECK { "copy_gen-check" } else { "copy_gen" };
    const MOVING: bool = true;
    const AMBIGUOUS_ROOTS: bool = true;
    const GENERATIONAL: bool = true;

    fn new() -> Self { Self::with_config(Config::from_env(CHECK, L::WRITE_BARRIERS)) }

    #[inline(always)]
    fn alloc<F: FnOnce() -> L::Obj>(&mut self, lang: &mut L, ctl: &mut Control, make: F) -> NonNull<L::Obj> {
        if self.top == self.end { return self.alloc_cold(lang, ctl, make()); }
        let p = self.top;
        // SAFETY: top < end: an unused slot of the bump page
        unsafe {
            p.write(make());
            self.top = p.add(1);
            NonNull::new_unchecked(p)
        }
    }

    fn alloc_fixed<F: FnOnce() -> L::Obj>(&mut self, lang: &mut L, ctl: &mut Control, make: F) -> NonNull<L::Obj> {
        let mut obj = make();
        self.count();
        if !ctl.disabled() && self.due() { ctl.collect_due(self, lang, Some(&mut obj)); }
        let p = self.f.take(&mut self.a);
        // SAFETY: a free slot of a non-moving page (on its free list, or the first past its extent): room for an Obj
        unsafe {
            p.write(obj);
            // old at birth, and it may refer to young objects
            header::<L>(p).set(OLD | DIRTY);
        }
        self.push_rem(p);
        self.old_since_major += Self::SLOT;
        self.allocated += 1;
        // SAFETY: slots are never null
        unsafe { NonNull::new_unchecked(p) }
    }

    fn collect(&mut self, lang: &mut L, pending: Option<&mut L::Obj>) { self.major(lang, pending) }
    fn collect_minor(&mut self, lang: &mut L, pending: Option<&mut L::Obj>) { self.minor(lang, pending) }

    // gc_copy_gen.c nursery_collect_cold: a major or a minor, never both
    fn major_due(&mut self) -> bool {
        if self.cfg.major_every != 0 {
            self.major_tick += 1;
            if self.major_tick % self.cfg.major_every == 0 { return true; }
        }
        self.old_since_major > self.major_threshold || self.external_since_major > self.major_threshold
    }

    #[inline(always)]
    fn barrier(&mut self, holder: NonNull<L::Obj>, _v: L::Ref) { self.barrier_holder(holder) }

    #[inline(always)]
    fn barrier_holder(&mut self, holder: NonNull<L::Obj>) {
        if Self::barrier_wanted(holder) { self.remember(holder.as_ptr()); }
    }

    #[inline(always)]
    fn barrier_wanted(holder: NonNull<L::Obj>) -> bool {
        // SAFETY: an object of this heap (the caller's): its header is initialized
        unsafe { header::<L>(holder.as_ptr()) }.get() & (OLD | DIRTY) == OLD
    }

    fn pin(&mut self, obj: NonNull<L::Obj>) {
        let Some(pg) = self.a.page_of(obj.as_ptr() as usize) else { return };
        let st = self.a.state[pg];
        if st != P_YOUNG && st != P_OLD { return; }
        if pg == self.page { self.count(); self.close(); }
        if pg == self.opage { self.oclose(); }
        let used = self.a.used[pg] as usize;
        self.f.add(&mut self.a, pg, used);
        self.f.pages.push(pg as u32);
        self.pinned_pages += 1;
        if st == P_OLD { self.old.retain(|&p| p as usize != pg); return; }
        // a young page: its objects are old from now on, and may refer to young ones
        self.young.retain(|&p| p as usize != pg);
        for i in 0..used {
            let p = self.slot(pg, i);
            // SAFETY: below the extent of a page that was young: an object
            unsafe { header::<L>(p).set(OLD | DIRTY); }
            self.push_rem(p);
        }
        self.old_since_major += used * Self::SLOT;
    }

    #[inline(always)]
    fn account_external(&mut self, bytes: usize) {
        self.external_since_major += bytes;
        // the next allocation takes the slow path, which decides
        if self.external_since_major > self.major_threshold { self.end = self.top; }
    }

    fn each_object<F: FnMut(NonNull<L::Obj>)>(&mut self, mut f: F) {
        let pages: Vec<(usize, usize)> = self.young.iter().chain(&self.old).chain(&self.f.pages).map(|&pg| (pg as usize, self.extent(pg as usize))).collect();
        // SAFETY: slots are never null
        self.page_objects(&pages, &mut |p| f(unsafe { NonNull::new_unchecked(p) }));
    }

    fn stats(&self) -> HeapStats {
        let pages = self.young.len() + self.old.len() + self.f.pages.len() + self.a.pool.len();
        let uncounted = (self.top as usize - self.counted as usize) / Self::SLOT;
        let used: usize = self.young.iter().chain(&self.old).map(|&pg| self.extent(pg as usize)).sum::<usize>()
            + self.f.pages.len() * Self::PER_PAGE - self.f.slots_free;
        HeapStats { slots: pages * Self::PER_PAGE, free: pages * Self::PER_PAGE - used, allocated: self.allocated + uncounted as u64, freed: self.freed }
    }
}
