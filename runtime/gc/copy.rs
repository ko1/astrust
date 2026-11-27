// Backend "copy": Cheney copying over 64 KiB pages of fixed-size slots, plus a non-moving space
// (docs/gc_moving.md 4, 6).  Policy and environment variables follow ASTro's
// runtime/precise_gc/gc_copy.c so the two can be compared.
//
// Heap: one arena of reserved address space cut into pages; a byte per page says what the page is (free, moving
// space of this or the previous collection, non-moving).  Allocation bumps through the pages of
// the moving space.  A collection copies what the roots reach into fresh pages, marks what they
// reach in the non-moving space, finalizes the rest of both, and releases the old pages.
//
// Non-moving space: `alloc_fixed` (objects whose address is held outside visited slots), `pin`,
// and the pages designated by ambiguous roots.  A page an ambiguous word points into becomes
// non-moving as a whole before anything is copied; its objects stay only if reached (no page-wide
// retention), and the page returns to the pool when its last object dies.  Per page it counts its objects
// and the marks of the collection running: the sweep walks only the pages where an object died.  Slots
// past a non-moving page's extent are untouched; alloc_fixed bumps into them once the free list is empty.
//
// PURGE (ASTRO_GC_PURGE, or the CHECK variant): released pages are made PROT_NONE and are reused
// only after every never-used page of the arena, so a stale reference faults.
use super::pages::PAGE_BYTES;
use super::{header, Control, EdgeVisitor, GcBackend, GcLang, HeapStats, RootVisitor, WeakVisitor};
use std::collections::VecDeque;
use std::marker::PhantomData;
use std::ptr::NonNull;

const FWD: u32 = 1;                  // moving space, during a collection: copied; the link word has the new address
const MARK_A: u32 = 2;               // non-moving space: reached by a collection of epoch A (B: the other one)
const FREE: u32 = 4;                 // non-moving space: no object
const QUAR: u32 = 8;                 // CHECK: free and poisoned, not on the free list yet
const MARK_B: u32 = 16;
const QUARANTINE: usize = 1 << 16;

const P_FREE: u8 = 0;                // never used, pooled or quarantined
const P_FIXED: u8 = 3;               // non-moving; 1 and 2 are the moving space of alternate collections
const NONE: usize = usize::MAX;
const PAGE_SHIFT: u32 = PAGE_BYTES.trailing_zeros();

/// ASTro's GC_THRESHOLD_MIN / GC_THRESHOLD_FACTOR (gc_copy.c).
pub const THRESHOLD_MIN: usize = 16 << 20;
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

mod sys {
    extern "C" {
        pub fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, off: i64) -> *mut u8;
        pub fn munmap(addr: *mut u8, len: usize) -> i32;
        pub fn mprotect(addr: *mut u8, len: usize, prot: i32) -> i32;
        pub fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
    }
    pub const PROT_NONE: i32 = 0;
    pub const PROT_RW: i32 = 3;
    // MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE
    #[cfg(target_os = "linux")]
    pub const MAP_RESERVE: i32 = 0x02 | 0x20 | 0x4000;
    #[cfg(target_os = "macos")]
    pub const MAP_RESERVE: i32 = 0x02 | 0x1000 | 0x40;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    compile_error!("runtime/gc/copy.rs: no mmap flags for this target");
    pub const MADV_DONTNEED: i32 = 4;
}

fn die(what: &str) -> ! {
    eprintln!("astrust gc=copy: {what}");
    std::process::abort()
}

// The arena and what each of its pages is.  The tables live outside the pages: asking about an
// address never touches heap memory (an ambiguous word may point at a PROT_NONE page).
struct Arena {
    base: usize,
    npages: usize,
    state: Vec<u8>,
    used: Vec<u16>,            // slots in use from the page's start (moving pages: the bump extent)
    fresh: usize,              // the first page never handed out
    pool: Vec<u32>,
    quar: VecDeque<u32>,       // PURGE: released pages, PROT_NONE, oldest first
    purge: bool,
    release: bool,
    map: usize,
    map_len: usize,
}

impl Arena {
    fn new(cfg: &Config) -> Arena {
        let npages = (cfg.arena_bytes / PAGE_BYTES).max(16);
        let map_len = (npages + 1) * PAGE_BYTES;
        // readable from the start (MAP_NORESERVE: memory is taken when a page is first touched), as ASTro's
        // semispaces: an mprotect per commit showed in profiles (gc_wb 0.8 %)
        // SAFETY: a fresh anonymous reservation; nothing else knows the range
        let map = unsafe { sys::mmap(std::ptr::null_mut(), map_len, sys::PROT_RW, sys::MAP_RESERVE, -1, 0) } as usize;
        if map == usize::MAX || map == 0 { die("cannot reserve the heap arena"); }
        let base = (map + PAGE_BYTES - 1) & !(PAGE_BYTES - 1);
        Arena { base, npages, state: vec![P_FREE; npages], used: vec![0; npages], fresh: 0, pool: vec![], quar: VecDeque::new(),
                purge: cfg.purge, release: cfg.release_from, map, map_len }
    }

    #[inline(always)] fn addr(&self, page: usize) -> usize { self.base + (page << PAGE_SHIFT) }
    /// The page `addr` is in, if it is in the arena.
    #[inline(always)]
    fn page_of(&self, addr: usize) -> Option<usize> {
        let i = addr.wrapping_sub(self.base) >> PAGE_SHIFT;
        if i < self.npages { Some(i) } else { None }
    }

    fn protect(&self, page: usize, n: usize, prot: i32) {
        // SAFETY: n pages of our reservation; no object is used through a page being made PROT_NONE
        if unsafe { sys::mprotect(self.addr(page) as *mut u8, n * PAGE_BYTES, prot) } != 0 { die("mprotect failed (vm.max_map_count?)"); }
    }

    /// A readable page whose contents are garbage; its state is the caller's to set.
    fn take(&mut self) -> usize {
        if !self.purge { if let Some(p) = self.pool.pop() { return p as usize; } }
        if self.fresh < self.npages {
            self.fresh += 1;
            return self.fresh - 1;
        }
        // PURGE went round the arena: the page released longest ago
        let Some(p) = self.quar.pop_front() else { die("out of memory (arena exhausted)") };
        self.protect(p as usize, 1, sys::PROT_RW);
        p as usize
    }

    /// The page holds no object any more.
    fn release(&mut self, page: usize) { self.release_run(page, 1); }

    /// Pages `page..page + n` hold no object any more: one mprotect and one madvise for the run.
    fn release_run(&mut self, page: usize, n: usize) {
        for pg in page..page + n {
            self.state[pg] = P_FREE;
            self.used[pg] = 0;
            if self.purge { self.quar.push_back(pg as u32); } else { self.pool.push(pg as u32); }
        }
        if self.purge { self.protect(page, n, sys::PROT_NONE); }
        if self.purge || self.release {
            // SAFETY: pages of ours that hold no object; their contents are not read again
            unsafe { sys::madvise(self.addr(page) as *mut u8, n * PAGE_BYTES, sys::MADV_DONTNEED); }
        }
    }

    /// Release `pages` (sorted here), by runs of consecutive pages.
    fn release_all(&mut self, pages: &mut [u32]) {
        pages.sort_unstable();
        let mut i = 0;
        while i < pages.len() {
            let mut j = i + 1;
            while j < pages.len() && pages[j] == pages[j - 1] + 1 { j += 1; }
            self.release_run(pages[i] as usize, j - i);
            i = j;
        }
    }
}

impl Drop for Arena {
    fn drop(&mut self) {
        // SAFETY: the mapping made by new(); the heap that used it is gone
        unsafe { sys::munmap(self.map as *mut u8, self.map_len); }
    }
}

// Per page of the non-moving space, indexed by page number (zero for every other page): the sweep
// walks only the pages where an object died, and each page keeps its own free list so that an empty
// page can be released without unlinking its slots from a shared list.
struct FixedPages {
    objs: Vec<u16>,            // slots holding an object (dead ones not finalized yet included)
    marks: Vec<u16>,           // objects marked by the collection running; 0 outside a trace
    flen: Vec<u16>,            // slots on the page's free list
    head: Vec<usize>,          // the page's free list (0: empty)
    avail: Vec<u32>,           // pages whose free list may be non-empty; alloc_fixed takes from the last
}

impl FixedPages {
    fn new(npages: usize) -> FixedPages {
        // zeroed: calloc'd, a table's memory is taken only where pages are used
        FixedPages { objs: vec![0; npages], marks: vec![0; npages], flen: vec![0; npages], head: vec![0; npages], avail: vec![] }
    }
}

pub struct Copy<L: GcLang, const CHECK: bool = false> {
    top: *mut L::Obj,          // bump range: top..end in page `page`
    end: *mut L::Obj,
    page: usize,
    counted: *mut L::Obj,      // the bump page's objects below this are counted (or are copies)
    a: Arena,
    cur: u8,                   // state of the moving space's pages (1 or 2)
    space: Vec<u32>,           // moving pages in allocation order; the bump page is the last
    fixed: Vec<u32>,
    fx: FixedPages,
    mark: u32,                 // the mark bit of this collection (MARK_A / MARK_B alternate: no pass clears them)
    since_gc: usize,           // objects allocated since the last collection (bump page: up to `counted`)
    external_since_gc: usize,
    threshold: usize,          // bytes
    threshold_min: usize,
    live_after_gc: usize,      // objects
    fixed_slots_free: usize,
    allocated: u64,
    freed: u64,
    pub pinned_pages: u64,     // pages made non-moving by ambiguous roots or pin(), since start
    quarantine: VecDeque<*mut L::Obj>,
    _l: PhantomData<fn(L)>,
}

impl<L: GcLang, const CHECK: bool> Copy<L, CHECK> {
    const SLOT: usize = std::mem::size_of::<L::Obj>();
    const PER_PAGE: usize = {
        assert!(std::mem::size_of::<L::Obj>() >= 16 && std::mem::size_of::<L::Obj>() % 8 == 0 && std::mem::align_of::<L::Obj>() <= 4096);
        PAGE_BYTES / std::mem::size_of::<L::Obj>()
    };
    // the forwarding / free-list word: the first word of a slot that does not overlap the header
    const LINK: usize = if L::HEADER_OFFSET >= 8 { 0 } else { 8 };

    pub fn with_config(cfg: Config) -> Self {
        let null = std::ptr::null_mut();
        let a = Arena::new(&cfg);
        Copy { top: null, end: null, page: NONE, counted: null, fx: FixedPages::new(a.npages), a, cur: 1, space: vec![], fixed: vec![], mark: MARK_A,
               since_gc: 0, external_since_gc: 0, threshold: cfg.threshold_min, threshold_min: cfg.threshold_min, live_after_gc: 0,
               fixed_slots_free: 0, allocated: 0, freed: 0, pinned_pages: 0, quarantine: VecDeque::new(), _l: PhantomData }
    }

    pub fn purge(&self) -> bool { self.a.purge }
    pub fn threshold(&self) -> usize { self.threshold }
    /// Pages of the non-moving space now.
    pub fn fixed_pages(&self) -> usize { self.fixed.len() }
    /// Does `obj` keep its address (the non-moving space, or not in the arena)?
    pub fn is_fixed(&self, obj: NonNull<L::Obj>) -> bool { self.a.page_of(obj.as_ptr() as usize).is_none_or(|pg| self.a.state[pg] == P_FIXED) }

    #[inline(always)]
    fn slot(&self, page: usize, i: usize) -> *mut L::Obj { (self.a.addr(page) + i * Self::SLOT) as *mut L::Obj }

    /// The link word of slot `p`.
    ///
    /// # Safety
    /// `p` is a slot of a readable page of ours.
    #[inline(always)]
    unsafe fn link(p: *mut L::Obj) -> *mut *mut L::Obj {
        // SAFETY: LINK is inside the slot and 8-aligned
        unsafe { (p as *mut u8).add(Self::LINK) as *mut *mut L::Obj }
    }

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

    /// Put free slot `p` of non-moving page `pg` on the page's free list.
    #[inline(always)]
    fn push_free(&mut self, pg: usize, p: *mut L::Obj) {
        // SAFETY: a free slot of a non-moving page: its link word is ours
        unsafe { Self::link(p).write(self.fx.head[pg] as *mut L::Obj); }
        self.fx.head[pg] = p as usize;
        self.fx.flen[pg] += 1;
        self.fixed_slots_free += 1;
    }

    /// Does non-moving page `pg` have room (its free list, or its untouched tail)?
    #[inline(always)]
    fn has_room(&self, pg: usize) -> bool { self.fx.head[pg] != 0 || (self.a.used[pg] as usize) < Self::PER_PAGE }

    // A new non-moving page with `used` objects from its start; the slots past them are not touched
    // (a pinned page's tail is often most of it) until alloc_fixed bumps into them.
    fn add_to_fixed(&mut self, pg: usize, used: usize) {
        self.a.state[pg] = P_FIXED;
        self.a.used[pg] = used as u16;
        self.fx.objs[pg] = used as u16;
        self.fixed_slots_free += Self::PER_PAGE - used;
        if used < Self::PER_PAGE { self.fx.avail.push(pg as u32); }
    }

    /// Make moving page `pg` non-moving where it stands: its objects keep their addresses.
    fn fix_page(&mut self, pg: usize) {
        if pg == self.page { self.count(); self.close(); }
        self.add_to_fixed(pg, self.a.used[pg] as usize);
        self.pinned_pages += 1;
    }

    fn add_fixed_page(&mut self) {
        let pg = self.a.take();
        self.add_to_fixed(pg, 0);
        self.fixed.push(pg as u32);
    }

    /// A non-moving page with no object left goes back to the arena.
    fn release_fixed(&mut self, pg: usize) {
        self.fixed_slots_free -= self.fx.flen[pg] as usize + (Self::PER_PAGE - self.a.used[pg] as usize);
        (self.fx.objs[pg], self.fx.flen[pg], self.fx.head[pg]) = (0, 0, 0);
        self.a.release(pg);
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

    /// Sweep the non-moving space; returns (live, died).  A page is walked only if some object on it
    /// died (fewer marks than objects), and only until its dead are found.
    fn sweep_fixed(&mut self, lang: &mut L) -> (usize, u64) {
        let (mut live, mut dead) = (0, 0u64);
        let mut fixed = std::mem::take(&mut self.fixed);
        fixed.retain(|&pg| {
            let pg = pg as usize;
            let (objs, marks) = (self.fx.objs[pg] as usize, self.fx.marks[pg] as usize);
            assert!(marks <= objs, "more marks than objects on a non-moving page");
            self.fx.marks[pg] = 0;
            live += marks;
            let mut todo = objs - marks;
            dead += todo as u64;
            let mut i = 0;
            while todo > 0 {
                assert!(i < self.a.used[pg] as usize, "a non-moving page has fewer dead objects than its counts say");
                let p = self.slot(pg, i);
                i += 1;
                // SAFETY: below the extent of a non-moving page (its objects are all below it): an initialized header
                let h = unsafe { header::<L>(p) };
                let f = h.get();
                if f & (FREE | self.mark) != 0 { continue; }
                todo -= 1;
                // SAFETY: allocated and unmarked: an initialized object nothing refers to; then the slot is ours
                unsafe {
                    lang.finalize(NonNull::new_unchecked(p));
                    if CHECK { lang.poison(NonNull::new_unchecked(p)); }
                }
                if CHECK { h.set(FREE | QUAR); self.quarantine.push_back(p); } else { h.set(FREE); self.push_free(pg, p); }
            }
            self.fx.objs[pg] = marks as u16;
            if marks == 0 { self.release_fixed(pg); return false; }
            true
        });
        if CHECK {
            while self.quarantine.len() > QUARANTINE {
                let p = self.quarantine.pop_front().unwrap();
                // its page may have been released (and reused) since
                let Some(pg) = self.a.page_of(p as usize).filter(|&pg| self.a.state[pg] == P_FIXED) else { continue };
                if (p as usize - self.a.addr(pg)) / Self::SLOT >= self.a.used[pg] as usize { continue; }
                // SAFETY: a slot below the extent of a non-moving page (checked): its header is initialized
                unsafe { if header::<L>(p).get() == FREE | QUAR { header::<L>(p).set(FREE); self.push_free(pg, p); } }
            }
        }
        // the pages with free slots, once each, none released
        self.fx.avail.clear();
        for &pg in &fixed { if self.has_room(pg as usize) { self.fx.avail.push(pg); } }
        self.fixed = fixed;
        self.mark ^= MARK_A | MARK_B;
        (live, dead)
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
        self.space.iter().chain(&self.fixed).map(ext).collect()
    }
}

// The pass before anything moves: pages designated by ambiguous words become non-moving.
struct Pinner<'a, L: GcLang, const CHECK: bool> {
    b: &'a mut Copy<L, CHECK>,
    from: u8,
    roots: Option<Vec<usize>>,     // the words kept as roots (those of visit_roots)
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
        let m = self.b.mark;
        if f & (m | FREE) != 0 { return; }
        h.set(f & !(MARK_A | MARK_B) | m);
        self.b.fx.marks[pg] += 1;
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
        if st == P_FIXED { return f & self.b.mark != 0; }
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
        let pg = loop {
            match self.fx.avail.last() {
                None => self.add_fixed_page(),
                Some(&pg) if !self.has_room(pg as usize) => { self.fx.avail.pop(); }
                Some(&pg) => break pg as usize,
            }
        };
        let p = if self.fx.head[pg] != 0 {
            let p = self.fx.head[pg] as *mut L::Obj;
            // SAFETY: a free slot of the non-moving page `pg`: it holds a link
            self.fx.head[pg] = unsafe { Self::link(p).read() } as usize;
            self.fx.flen[pg] -= 1;
            p
        } else {
            self.a.used[pg] += 1;
            self.slot(pg, self.a.used[pg] as usize - 1)
        };
        // SAFETY: a free slot of page `pg` (on its free list, or the first past its extent): room for an Obj
        unsafe { p.write(obj); }
        self.fx.objs[pg] += 1;
        self.fixed_slots_free -= 1;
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

        let mut roots = vec![];
        if L::AMBIGUOUS_ROOTS {
            let mut pin = Pinner { b: self, from: from_state, roots: Some(vec![]) };
            lang.visit_roots(&mut pin);
            roots = pin.roots.take().unwrap();
            if lang.owns_ambiguous() {
                // (page, extent, objects on it): a non-moving page is walked until its last object
                let pages: Vec<(usize, usize, usize)> = from.iter().map(|&pg| (pg as usize, pin.b.a.used[pg as usize] as usize, usize::MAX))
                    .chain(pin.b.fixed.iter().map(|&pg| (pg as usize, pin.b.a.used[pg as usize] as usize, pin.b.fx.objs[pg as usize] as usize))).collect();
                for (pg, n, mut objs) in pages {
                    for i in 0..n {
                        if objs == 0 { break; }
                        let p = pin.b.slot(pg, i);
                        // SAFETY: below its page's extent: an object (dead ones are not finalized yet) or a free slot with a header
                        unsafe { if header::<L>(p).get() & FREE == 0 { objs -= 1; lang.scan_ambiguous(&mut *p, &mut pin); } }
                    }
                }
            }
            let (a, fixed) = (&self.a, &mut self.fixed);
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
        let (fixed_live, fixed_dead) = self.sweep_fixed(lang);

        self.counted = self.top;
        self.freed += dead + fixed_dead;
        self.live_after_gc = survivors + fixed_live;
        self.since_gc = 0;
        self.external_since_gc = 0;
        self.threshold = (self.live_after_gc * Self::SLOT * THRESHOLD_FACTOR).max(self.threshold_min);
    }

    fn pin(&mut self, obj: NonNull<L::Obj>) {
        let Some(pg) = self.a.page_of(obj.as_ptr() as usize) else { return };
        if self.a.state[pg] != self.cur { return; }
        self.fix_page(pg);
        self.space.retain(|&p| p as usize != pg);
        self.fixed.push(pg as u32);
    }

    #[inline(always)]
    fn account_external(&mut self, bytes: usize) {
        self.external_since_gc += bytes;
        // the next allocation takes the slow path, which decides
        if self.external_since_gc > self.threshold { self.end = self.top; }
    }

    fn each_object<F: FnMut(NonNull<L::Obj>)>(&mut self, mut f: F) { self.page_objects(&self.extents(), &mut f); }

    fn stats(&self) -> HeapStats {
        let pages = self.space.len() + self.fixed.len() + self.a.pool.len();
        let uncounted = (self.top as usize - self.counted as usize) / Self::SLOT;
        let allocated = self.allocated + uncounted as u64;
        let used: usize = self.space.iter().map(|&pg| if pg as usize == self.page { self.progress() } else { self.a.used[pg as usize] as usize }).sum::<usize>()
            + self.fixed.len() * Self::PER_PAGE - self.fixed_slots_free;
        HeapStats { slots: pages * Self::PER_PAGE, free: pages * Self::PER_PAGE - used, allocated, freed: self.freed }
    }
}
