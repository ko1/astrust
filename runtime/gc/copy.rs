// Backend "copy": Cheney copying over 64 KiB pages of fixed-size slots, plus a non-moving space
// (docs/gc_moving.md 4, 6).  Policy and environment variables follow ASTro's
// runtime/precise_gc/gc_copy.c so the two can be compared.
//
// Heap: one arena of reserved address space cut into pages; a byte per page says what the page is (free, moving
// space of this or the previous collection, non-moving).  Allocation bumps through the pages of
// the moving space.  A collection copies what the roots reach into fresh pages, marks what they
// reach in the non-moving space, finalizes the rest of both, and releases the old pages.
//
// Non-moving space: `alloc_fixed` (objects whose address is held outside visited slots),
// and the pages designated by ambiguous roots.  A page an ambiguous word points into becomes
// non-moving as a whole before anything is copied; its objects stay only if reached (no page-wide
// retention), and the page returns to the pool when its last object dies.  Per page it counts its objects
// and the marks of the collection running: the sweep walks only the pages where an object died.  Slots
// past a non-moving page's extent are untouched; alloc_fixed bumps into them once the free list is empty.
//
// PURGE (ASTRO_GC_PURGE, or the CHECK variant): released pages are made PROT_NONE and are reused
// only after every never-used page of the arena, so a stale reference faults.
use super::arena::{self, Arena, Fixed, FREE, FWD, MARK_A, MARK_B, NONE, PAGE_SHIFT, P_FIXED};
use super::{header, Control, EdgeVisitor, GcBackend, GcLang, HeapStats, RootVisitor, WeakVisitor};
use std::marker::PhantomData;
use std::ptr::NonNull;

/// ASTro's GC_THRESHOLD_MIN / GC_THRESHOLD_FACTOR.  The minimum is what koruby_precise is built with (its Makefile:
/// -DGC_THRESHOLD_MIN 4 MiB), not gc_copy.c's #ifndef default of 16 MiB (user 2026-11-27).
pub const THRESHOLD_MIN: usize = 4 << 20;
pub const THRESHOLD_FACTOR: usize = 2;
/// ASTro's ARO_GC_REGION_VIRT_BYTES.
pub const ARENA_BYTES: usize = 64 << 30;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Collect when the bytes allocated since the last collection pass max(this, FACTOR x live).
    pub threshold_min: usize,
    pub purge: bool,
    /// Give the memory of released pages back to the system (madvise) even without PURGE.
    pub release_from: bool,
    pub arena_bytes: usize,
}

impl Config {
    /// ASTRO_GC_THRESHOLD_MIN (bytes), ASTRO_GC_PURGE, ASTRO_GC_RELEASE_FROM: as gc_copy.c reads them.
    pub fn from_env(check: bool) -> Config {
        let set = |n: &str| std::env::var_os(n).is_some();
        let min = std::env::var("ASTRO_GC_THRESHOLD_MIN").ok().and_then(|s| s.parse::<usize>().ok()).filter(|&n| n > 0);
        Config { threshold_min: min.unwrap_or(THRESHOLD_MIN), purge: check || set("ASTRO_GC_PURGE"), release_from: set("ASTRO_GC_RELEASE_FROM"), arena_bytes: ARENA_BYTES }
    }
}

fn die(what: &str) -> ! { arena::die("copy", what) }

pub struct Copy<L: GcLang, const CHECK: bool = false> {
    top: *mut L::Obj,          // bump range: top..end in page `page`
    end: *mut L::Obj,
    page: usize,
    counted: *mut L::Obj,      // the bump page's objects below this are counted (or are copies)
    a: Arena,
    cur: u8,                   // state of the moving space's pages (1 or 2)
    space: Vec<u32>,           // moving pages in allocation order; the bump page is the last
    f: Fixed<L, CHECK>,        // the non-moving space
    since_gc: usize,           // objects allocated since the last collection (bump page: up to `counted`)
    external_since_gc: usize,
    threshold: usize,          // bytes
    threshold_min: usize,
    live_after_gc: usize,      // objects
    allocated: u64,
    freed: u64,
    pub pinned_pages: u64,     // pages made non-moving by ambiguous roots, since start
    _l: PhantomData<fn(L)>,
}

impl<L: GcLang, const CHECK: bool> Copy<L, CHECK> {
    const SLOT: usize = Fixed::<L, CHECK>::SLOT;
    const PER_PAGE: usize = Fixed::<L, CHECK>::PER_PAGE;

    pub fn with_config(cfg: Config) -> Self {
        let null = std::ptr::null_mut();
        let a = Arena::new("copy", cfg.arena_bytes, cfg.purge, cfg.release_from);
        Copy { top: null, end: null, page: NONE, counted: null, f: Fixed::new(a.npages), a, cur: 1, space: vec![],
               since_gc: 0, external_since_gc: 0, threshold: cfg.threshold_min, threshold_min: cfg.threshold_min, live_after_gc: 0,
               allocated: 0, freed: 0, pinned_pages: 0, _l: PhantomData }
    }

    pub fn purge(&self) -> bool { self.a.purge }
    /// Is `p` not an object of the heap as it is now (a released or never-used page, or outside the arena)?
    /// For a language's checks of what the mutator writes; only between collections.
    pub fn is_stale(&self, p: *const L::Obj) -> bool {
        let pg = (p as usize).wrapping_sub(self.a.base) >> PAGE_SHIFT;
        !matches!(self.a.state.get(pg), Some(&st) if st == self.cur || st == P_FIXED)
    }
    pub fn threshold(&self) -> usize { self.threshold }
    /// Pages of the non-moving space now.
    pub fn fixed_pages(&self) -> usize { self.f.pages.len() }
    /// Does `obj` keep its address (the non-moving space, or not in the arena)?
    pub fn is_fixed(&self, obj: NonNull<L::Obj>) -> bool { self.a.page_of(obj.as_ptr() as usize).is_none_or(|pg| self.a.state[pg] == P_FIXED) }

    #[inline(always)]
    fn slot(&self, page: usize, i: usize) -> *mut L::Obj { (self.a.addr(page) + i * Self::SLOT) as *mut L::Obj }

    /// The link word of slot `p`.
    ///
    /// # Safety
    /// `p` is a slot of a readable page of ours.
    #[inline(always)]
    unsafe fn link(p: *mut L::Obj) -> *mut *mut L::Obj { unsafe { Fixed::<L, CHECK>::link(p) } }   // SAFETY: the caller's

    /// Slots of the bump page handed out.
    #[inline(always)]
    fn progress(&self) -> usize { if self.page == NONE { 0 } else { (self.top as usize - self.a.addr(self.page)) / Self::SLOT } }

    /// Count the bump page's allocations so far.
    fn count(&mut self) {
        let n = (self.top as usize - self.counted as usize) / Self::SLOT;
        self.since_gc += n;
        self.allocated += n as u64;
        self.counted = self.top;
    }

    /// The bump page takes no more objects.
    fn close(&mut self) {
        if self.page == NONE { return; }
        self.a.used[self.page] = self.progress() as u16;
        let null = std::ptr::null_mut();
        (self.page, self.top, self.end, self.counted) = (NONE, null, null, null);
    }

    /// A new bump page for the moving space.
    fn next_page(&mut self) {
        self.close();
        let pg = self.a.take();
        self.a.state[pg] = self.cur;
        self.space.push(pg as u32);
        self.page = pg;
        self.top = self.slot(pg, 0);
        self.end = self.slot(pg, Self::PER_PAGE);
        self.counted = self.top;
    }

    #[inline(always)]
    fn over_threshold(&self) -> bool { self.since_gc * Self::SLOT + self.external_since_gc > self.threshold }

    #[cold]
    #[inline(never)]
    fn alloc_cold(&mut self, lang: &mut L, ctl: &mut Control, mut obj: L::Obj) -> NonNull<L::Obj> {
        self.count();
        if !ctl.disabled() && self.over_threshold() { ctl.collect(self, lang, Some(&mut obj)); }
        // account_external may have closed the range of a page that has room
        if self.page != NONE { self.end = self.slot(self.page, Self::PER_PAGE); }
        if self.top == self.end { self.next_page(); }
        let p = self.top;
        // SAFETY: top < end: an unused slot of the bump page
        unsafe {
            p.write(obj);
            self.top = p.add(1);
            NonNull::new_unchecked(p)
        }
    }

    /// Make moving page `pg` non-moving where it stands: its objects keep their addresses.
    fn fix_page(&mut self, pg: usize) {
        if pg == self.page { self.count(); self.close(); }
        let used = self.a.used[pg] as usize;
        self.f.add(&mut self.a, pg, used);
        self.pinned_pages += 1;
    }

    /// Finalize what the collection did not reach in the old moving pages, and release them.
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

    /// The objects of a page list, by (page, extent) so `f` may let the heap change.
    fn page_objects<F: FnMut(NonNull<L::Obj>)>(&self, pages: &[(usize, usize)], f: &mut F) {
        for &(pg, n) in pages {
            let fixed = self.a.state[pg] == P_FIXED;
            for i in 0..n {
                let p = self.slot(pg, i);
                // SAFETY: a slot below its page's extent: an object, or (non-moving) a free slot with a header
                unsafe { if !fixed || header::<L>(p).get() & FREE == 0 { f(NonNull::new_unchecked(p)); } }
            }
        }
    }

    fn extents(&self) -> Vec<(usize, usize)> {
        let ext = |&pg: &u32| { let pg = pg as usize; (pg, if pg == self.page { self.progress() } else { self.a.used[pg] as usize }) };
        self.space.iter().chain(&self.f.pages).map(ext).collect()
    }
}

// The pass before anything moves: pages designated by ambiguous words become non-moving.
#[cfg(not(feature = "no_stack_scan"))]
struct Pinner<'a, L: GcLang, const CHECK: bool> {
    b: &'a mut Copy<L, CHECK>,
    from: u8,
    roots: Option<Vec<usize>>,     // the words kept as roots (those of visit_roots)
}

#[cfg(not(feature = "no_stack_scan"))]
impl<L: GcLang, const CHECK: bool> EdgeVisitor<L> for Pinner<'_, L, CHECK> {
    #[inline(always)]
    fn visit(&mut self, _: &mut L::Ref) {}
}

#[cfg(not(feature = "no_stack_scan"))]
impl<L: GcLang, const CHECK: bool> RootVisitor<L> for Pinner<'_, L, CHECK> {
    fn visit_ambiguous(&mut self, words: &[usize]) {
        for &w in words {
            let Some(pg) = self.b.a.page_of(w) else { continue };
            let st = self.b.a.state[pg];
            if st == self.from {
                if (w - self.b.a.addr(pg)) / Copy::<L, CHECK>::SLOT >= self.b.a.used[pg] as usize { continue; }
                self.b.fix_page(pg);
            } else if st != P_FIXED {
                continue;
            }
            if let Some(r) = &mut self.roots { r.push(w); }
        }
    }
}

struct Forwarder<'a, L: GcLang, const CHECK: bool> {
    b: &'a mut Copy<L, CHECK>,
    from: u8,
    grey: Vec<*mut L::Obj>,                    // marked non-moving objects not scanned yet
    moved: Vec<(*mut L::Obj, *mut L::Obj)>,    // copies GcLang::moved is to hear about
    in_roots: bool,
}

impl<L: GcLang, const CHECK: bool> Forwarder<'_, L, CHECK> {
    /// `p` is a slot of non-moving page `pg`.
    #[inline(always)]
    fn mark(&mut self, p: *mut L::Obj, pg: usize) {
        // SAFETY: a slot of a non-moving page: its header is initialized
        let h = unsafe { header::<L>(p) };
        let f = h.get();
        let m = self.b.f.mark;
        if f & (m | FREE) != 0 { return; }
        h.set(f & !(MARK_A | MARK_B) | m);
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
        let i = (w - self.b.a.addr(pg)) / Copy::<L, CHECK>::SLOT;
        if i < self.b.a.used[pg] as usize { self.mark(self.b.slot(pg, i), pg); }
    }

    // out of line: scan_edges is inlined into drain only
    #[inline(never)]
    fn pending(&mut self, lang: &mut L, obj: &mut L::Obj) { lang.scan_edges(obj, self); }

    fn drain(&mut self, lang: &mut L) {
        let (mut pi, mut si) = (0, 0);
        loop {
            // side tables are rekeyed before the copy is scanned
            // SAFETY: (from, to) of a copy made by visit: a husk's address and the live copy, which nothing else borrows
            while let Some((a, b)) = self.moved.pop() { unsafe { lang.moved(NonNull::new_unchecked(a), &mut *b); } }
            if let Some(p) = self.grey.pop() {
                // SAFETY: marked objects are allocated and initialized; the mutator is stopped
                lang.scan_edges(unsafe { &mut *p }, self);
                continue;
            }
            let Some(&pg) = self.b.space.get(pi) else { break };
            let pg = pg as usize;
            let bump = pg == self.b.page;
            if si < if bump { self.b.progress() } else { self.b.a.used[pg] as usize } {
                // SAFETY: a copy made by this collection, below its page's extent
                lang.scan_edges(unsafe { &mut *self.b.slot(pg, si) }, self);
                si += 1;
            } else if bump {
                break;
            } else {
                (pi, si) = (pi + 1, 0);
            }
        }
    }
}

impl<L: GcLang, const CHECK: bool> EdgeVisitor<L> for Forwarder<'_, L, CHECK> {
    #[inline]
    fn visit(&mut self, slot: &mut L::Ref) {
        let Some(p) = L::as_object(*slot) else { return };
        let p = p.as_ptr();
        let pg = (p as usize).wrapping_sub(self.b.a.base) >> PAGE_SHIFT;
        let st = self.b.a.state.get(pg).copied();
        if st == Some(self.from) {
            // SAFETY: an object or a husk of the old moving space (GcLang::as_object contract); the
            // copy goes to an unused slot of the bump page
            unsafe {
                let h = header::<L>(p);
                if h.get() & FWD != 0 { *slot = L::from_object(NonNull::new_unchecked(Copy::<L, CHECK>::link(p).read())); return; }
                if self.b.top == self.b.end { self.b.next_page(); }
                let n = self.b.top;
                self.b.top = n.add(1);
                std::ptr::copy_nonoverlapping(p, n, 1);
                h.set(FWD);
                Copy::<L, CHECK>::link(p).write(n);
                *slot = L::from_object(NonNull::new_unchecked(n));
                if L::wants_moved(&*n) { self.moved.push((p, n)); }
            }
        } else if st == Some(P_FIXED) {
            self.mark(p, pg);
        } else if st != Some(self.b.cur) {
            self.stale(p, st);
        }
    }
}

impl<L: GcLang, const CHECK: bool> RootVisitor<L> for Forwarder<'_, L, CHECK> {
    #[cfg(feature = "no_stack_scan")]
    fn visit_ambiguous(&mut self, _: &[usize]) { die("an ambiguous word under no_stack_scan"); }
    #[cfg(not(feature = "no_stack_scan"))]
    fn visit_ambiguous(&mut self, words: &[usize]) {
        // those of visit_roots were recorded by the pin pass (this call scans other frames of the running stack)
        if self.in_roots { return; }
        for &w in words {
            let Some(pg) = self.b.a.page_of(w) else { continue };
            let st = self.b.a.state[pg];
            if st == P_FIXED { self.mark_word(w, pg); }
            else if st == self.from && (w - self.b.a.addr(pg)) / Copy::<L, CHECK>::SLOT < self.b.a.used[pg] as usize {
                die("an object's ambiguous word was not seen by the pin pass (GcLang::owns_ambiguous / scan_ambiguous)");
            }
        }
    }
}

// after tracing: copied or marked means alive
struct Survivors<'a, L: GcLang, const CHECK: bool> { b: &'a Copy<L, CHECK>, from: u8 }
impl<L: GcLang, const CHECK: bool> WeakVisitor<L> for Survivors<'_, L, CHECK> {
    fn alive(&mut self, slot: &mut L::Ref) -> bool {
        let Some(p) = L::as_object(*slot) else { return true };
        let p = p.as_ptr();
        let Some(pg) = self.b.a.page_of(p as usize) else { return false };
        let st = self.b.a.state[pg];
        if st == self.b.cur { return true; }
        if st != self.from && st != P_FIXED { return false; }
        // SAFETY: a slot of a readable page of ours with an object or a husk
        let f = unsafe { header::<L>(p) }.get();
        if st == P_FIXED { return f & self.b.f.mark != 0; }
        if f & FWD == 0 { return false; }
        // SAFETY: a husk: its link word holds the copy's address
        *slot = L::from_object(unsafe { NonNull::new_unchecked(Copy::<L, CHECK>::link(p).read()) });
        true
    }
}

impl<L: GcLang, const CHECK: bool> GcBackend<L> for Copy<L, CHECK> {
    const NAME: &'static str = if CHECK { "copy-check" } else { "copy" };
    const MOVING: bool = true;
    const AMBIGUOUS_ROOTS: bool = true;

    fn new() -> Self { Self::with_config(Config::from_env(CHECK)) }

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
        if !ctl.disabled() && self.over_threshold() { ctl.collect(self, lang, Some(&mut obj)); }
        let p = self.f.take(&mut self.a);
        // SAFETY: a free slot of a non-moving page (on its free list, or the first past its extent): room for an Obj
        unsafe { p.write(obj); }
        self.since_gc += 1;
        self.allocated += 1;
        // SAFETY: slots are never null
        unsafe { NonNull::new_unchecked(p) }
    }

    fn collect(&mut self, lang: &mut L, pending: Option<&mut L::Obj>) {
        self.count();
        self.close();
        let mut from = std::mem::take(&mut self.space);
        let from_state = self.cur;
        self.cur = 3 - self.cur;

        #[cfg_attr(feature = "no_stack_scan", allow(unused_mut))]
        let mut roots = vec![];
        #[cfg(not(feature = "no_stack_scan"))]
        if L::AMBIGUOUS_ROOTS {
            let mut pin = Pinner { b: self, from: from_state, roots: Some(vec![]) };
            lang.visit_roots(&mut pin);
            roots = pin.roots.take().unwrap();
            if lang.owns_ambiguous() {
                // (page, extent, objects on it): a non-moving page is walked until its last object
                let pages: Vec<(usize, usize, usize)> = from.iter().map(|&pg| (pg as usize, pin.b.a.used[pg as usize] as usize, usize::MAX))
                    .chain(pin.b.f.pages.iter().map(|&pg| (pg as usize, pin.b.a.used[pg as usize] as usize, pin.b.f.objs[pg as usize] as usize))).collect();
                for (pg, n, mut objs) in pages {
                    for i in 0..n {
                        if objs == 0 { break; }
                        let p = pin.b.slot(pg, i);
                        // SAFETY: below its page's extent: an object (dead ones are not finalized yet) or a free slot with a header
                        unsafe { if header::<L>(p).get() & FREE == 0 { objs -= 1; lang.scan_ambiguous(&mut *p, &mut pin); } }
                    }
                }
            }
            let (a, fixed) = (&self.a, &mut self.f.pages);
            from.retain(|&pg| a.state[pg as usize] == from_state || { fixed.push(pg); false });
        }

        let mut f = Forwarder { b: self, from: from_state, grey: Vec::with_capacity(256), moved: vec![], in_roots: true };
        for w in roots { if let Some(pg) = f.b.a.page_of(w) { f.mark_word(w, pg); } }
        lang.visit_roots(&mut f);
        if let Some(o) = pending { f.pending(lang, o); }
        f.in_roots = false;
        f.drain(lang);

        lang.sweep_weak(&mut Survivors { b: self, from: from_state });
        let survivors = self.space.len().saturating_sub(1) * Self::PER_PAGE + self.progress();
        let dead = self.finalize_from(lang, &mut from);
        let (fixed_live, fixed_dead) = self.f.sweep(&mut self.a, lang);

        self.counted = self.top;
        self.freed += dead + fixed_dead;
        self.live_after_gc = survivors + fixed_live;
        self.since_gc = 0;
        self.external_since_gc = 0;
        self.threshold = (self.live_after_gc * Self::SLOT * THRESHOLD_FACTOR).max(self.threshold_min);
    }

    #[inline(always)]
    fn account_external(&mut self, bytes: usize) {
        self.external_since_gc += bytes;
        // the next allocation takes the slow path, which decides
        if self.external_since_gc > self.threshold { self.end = self.top; }
    }

    fn each_object<F: FnMut(NonNull<L::Obj>)>(&mut self, mut f: F) { self.page_objects(&self.extents(), &mut f); }

    fn stats(&self) -> HeapStats {
        let pages = self.space.len() + self.f.pages.len() + self.a.pool.len();
        let uncounted = (self.top as usize - self.counted as usize) / Self::SLOT;
        let allocated = self.allocated + uncounted as u64;
        let used: usize = self.space.iter().map(|&pg| if pg as usize == self.page { self.progress() } else { self.a.used[pg as usize] as usize }).sum::<usize>()
            + self.f.pages.len() * Self::PER_PAGE - self.f.slots_free;
        HeapStats { slots: pages * Self::PER_PAGE, free: pages * Self::PER_PAGE - used, allocated, freed: self.freed }
    }
}
