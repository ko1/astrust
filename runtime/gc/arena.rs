// What the copying backends (copy, copy_gen) share: the page arena and the non-moving space.
//
// Arena: one reservation of address space cut into 64 KiB pages of `Obj` slots; a byte per page, in a
// table outside the pages, says what the page is.  Asking about an address never touches heap memory
// (an ambiguous word may point at a PROT_NONE page).
//
// Fixed: the non-moving space.  Each page counts its objects and the marks of the collection running
// and keeps its own free list; slots past a page's extent are untouched until an allocation bumps
// into them.
use super::pages::PAGE_BYTES;
use super::{header, GcLang};
use std::collections::VecDeque;
use std::ptr::NonNull;

pub(super) const FWD: u32 = 1;       // moving space, during a collection: copied; the link word has the new address
pub(super) const MARK_A: u32 = 2;    // non-moving space: reached by a collection of epoch A (B: the other one)
pub(super) const FREE: u32 = 4;      // non-moving space: no object
pub(super) const QUAR: u32 = 8;      // CHECK: free and poisoned, not on the free list yet
pub(super) const MARK_B: u32 = 16;
pub(super) const QUARANTINE: usize = 1 << 16;

pub(super) const P_FREE: u8 = 0;     // never used, pooled or quarantined
pub(super) const P_FIXED: u8 = 3;    // non-moving; the other values are the backend's
pub(super) const NONE: usize = usize::MAX;
pub(super) const PAGE_SHIFT: u32 = PAGE_BYTES.trailing_zeros();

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
    compile_error!("runtime/gc/arena.rs: no mmap flags for this target");
    pub const MADV_DONTNEED: i32 = 4;
    #[cfg(target_os = "linux")]
    pub const MADV_HUGEPAGE: i32 = 14;
}

/// A zero-filled table of `n` entries from its own anonymous mapping: no entry is touched until it is
/// used.  (`vec![0; n]` goes to a global allocator whose alloc_zeroed may memset: 17 MiB of the per-page
/// tables of a 64 GiB arena, 4300 page faults at every start.)
pub(super) struct Zeroed<T: Copy> { p: *mut T, n: usize }

// SAFETY: the table is owned memory, like a Vec's
unsafe impl<T: Copy + Send> Send for Zeroed<T> {}
// SAFETY: as Send; shared access is read-only
unsafe impl<T: Copy + Sync> Sync for Zeroed<T> {}

impl<T: Copy> Zeroed<T> {
    pub fn new(n: usize) -> Self {
        // SAFETY: a fresh anonymous reservation; nothing else knows the range
        let p = unsafe { sys::mmap(std::ptr::null_mut(), (n * std::mem::size_of::<T>()).max(1), sys::PROT_RW, sys::MAP_RESERVE, -1, 0) };
        if p as usize == usize::MAX || p.is_null() { die("arena", "cannot reserve a page table"); }
        Zeroed { p: p as *mut T, n }
    }
}

impl<T: Copy> std::ops::Deref for Zeroed<T> {
    type Target = [T];
    #[inline(always)]
    // SAFETY: n entries of an anonymous mapping, zero (a valid T for the integer types used) until written
    fn deref(&self) -> &[T] { unsafe { std::slice::from_raw_parts(self.p, self.n) } }
}
impl<T: Copy> std::ops::DerefMut for Zeroed<T> {
    #[inline(always)]
    // SAFETY: as deref; the table is owned by `self`
    fn deref_mut(&mut self) -> &mut [T] { unsafe { std::slice::from_raw_parts_mut(self.p, self.n) } }
}
impl<T: Copy> Drop for Zeroed<T> {
    // SAFETY: the mapping made by new()
    fn drop(&mut self) { unsafe { sys::munmap(self.p as *mut u8, (self.n * std::mem::size_of::<T>()).max(1)); } }
}

/// Set by the language: what it was visiting when the collector gives up (printed with the message).
pub static DIE_NOTE: std::sync::OnceLock<fn() -> String> = std::sync::OnceLock::new();

pub(super) fn die(name: &str, what: &str) -> ! {
    eprintln!("astrust gc={name}: {what}");
    if let Some(f) = DIE_NOTE.get() { eprintln!("astrust gc={name}: where: {}", f()); }
    #[cfg(feature = "gc_check")] super::sched::bundle("gc-die");
    std::process::abort()
}

pub(super) struct Arena {
    pub name: &'static str,    // the backend, for messages
    pub base: usize,
    pub npages: usize,
    pub state: Zeroed<u8>,
    pub used: Zeroed<u16>,       // slots in use from the page's start (moving pages: the bump extent)
    fresh: usize,              // the first page never handed out
    pub pool: Vec<u32>,
    quar: VecDeque<u32>,       // PURGE: released pages, PROT_NONE, oldest first
    pub purge: bool,
    release: bool,
    map: usize,
    map_len: usize,
}

impl Arena {
    /// `purge`: released pages are made PROT_NONE and reused last; `release`: their memory is given back anyway.
    pub fn new(name: &'static str, arena_bytes: usize, purge: bool, release: bool) -> Arena {
        let npages = (arena_bytes / PAGE_BYTES).max(16);
        let map_len = (npages + 1) * PAGE_BYTES;
        // readable from the start (MAP_NORESERVE: memory is taken when a page is first touched), as ASTro's
        // semispaces: an mprotect per commit showed in profiles (gc_wb 0.8 %)
        // SAFETY: a fresh anonymous reservation; nothing else knows the range
        let map = unsafe { sys::mmap(std::ptr::null_mut(), map_len, sys::PROT_RW, sys::MAP_RESERVE, -1, 0) } as usize;
        if map == usize::MAX || map == 0 { die(name, "cannot reserve the heap arena"); }
        // transparent huge pages (where the system allows them on request): the heap fills the arena from its start, so a
        // 2 MiB page is soon all used, and a first touch is one fault instead of 512 (gc_wb: 6070 -> 1150).  Not with
        // PURGE / RELEASE_FROM, which unmap in 64 KiB pieces.  ASTRO_GC_THP=0 turns it off.
        #[cfg(target_os = "linux")]
        if !purge && !release && std::env::var_os("ASTRO_GC_THP").is_none_or(|v| v != "0") {
            // SAFETY: advice on our own reservation; a failure leaves ordinary pages
            unsafe { sys::madvise(map as *mut u8, map_len, sys::MADV_HUGEPAGE); }
        }
        let base = (map + PAGE_BYTES - 1) & !(PAGE_BYTES - 1);
        Arena { name, base, npages, state: Zeroed::new(npages), used: Zeroed::new(npages), fresh: 0, pool: vec![], quar: VecDeque::new(),
                purge, release, map, map_len }
    }

    #[inline(always)] pub fn addr(&self, page: usize) -> usize { self.base + (page << PAGE_SHIFT) }
    /// The page `addr` is in, if it is in the arena.
    #[inline(always)]
    pub fn page_of(&self, addr: usize) -> Option<usize> {
        let i = addr.wrapping_sub(self.base) >> PAGE_SHIFT;
        if i < self.npages { Some(i) } else { None }
    }

    fn protect(&self, page: usize, n: usize, prot: i32) {
        // SAFETY: n pages of our reservation; no object is used through a page being made PROT_NONE
        if unsafe { sys::mprotect(self.addr(page) as *mut u8, n * PAGE_BYTES, prot) } != 0 { die(self.name, "mprotect failed (vm.max_map_count?)"); }
    }

    /// A readable page whose contents are garbage; its state is the caller's to set.
    pub fn take(&mut self) -> usize {
        if !self.purge { if let Some(p) = self.pool.pop() { return p as usize; } }
        if self.fresh < self.npages {
            self.fresh += 1;
            return self.fresh - 1;
        }
        // PURGE went round the arena: the page released longest ago
        let Some(p) = self.quar.pop_front() else { die(self.name, "out of memory (arena exhausted)") };
        self.protect(p as usize, 1, sys::PROT_RW);
        p as usize
    }

    /// The page holds no object any more.
    pub fn release(&mut self, page: usize) { self.release_run(page, 1); }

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
    pub fn release_all(&mut self, pages: &mut [u32]) {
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

// The non-moving space.  The per-page tables are indexed by page number (zero for every other page): the
// sweep walks only the pages where an object died, and each page keeps its own free list so that an empty
// page can be released without unlinking its slots from a shared list.
pub(super) struct Fixed<L: GcLang, const CHECK: bool> {
    pub objs: Zeroed<u16>,       // slots holding an object (dead ones not finalized yet included)
    pub marks: Zeroed<u16>,      // objects marked by the collection running; 0 outside a trace
    flen: Zeroed<u16>,           // slots on the page's free list
    head: Zeroed<usize>,         // the page's free list (0: empty)
    avail: Vec<u32>,           // pages whose free list may be non-empty; take() serves from the last
    pub pages: Vec<u32>,
    pub mark: u32,             // the mark bit of this collection (MARK_A / MARK_B alternate: no pass clears them)
    pub slots_free: usize,
    quarantine: VecDeque<*mut L::Obj>,
}

impl<L: GcLang, const CHECK: bool> Fixed<L, CHECK> {
    pub const SLOT: usize = std::mem::size_of::<L::Obj>();
    pub const PER_PAGE: usize = {
        assert!(std::mem::size_of::<L::Obj>() >= 16 && std::mem::size_of::<L::Obj>() % 8 == 0 && std::mem::align_of::<L::Obj>() <= 4096);
        PAGE_BYTES / std::mem::size_of::<L::Obj>()
    };
    // the forwarding / free-list word: the first word of a slot that does not overlap the header
    const LINK: usize = if L::HEADER_OFFSET >= 8 { 0 } else { 8 };

    pub fn new(npages: usize) -> Self {
        // zeroed tables from their own mappings: a table's memory is taken only where pages are used
        Fixed { objs: Zeroed::new(npages), marks: Zeroed::new(npages), flen: Zeroed::new(npages), head: Zeroed::new(npages), avail: vec![], pages: vec![],
                mark: MARK_A, slots_free: 0, quarantine: VecDeque::new() }
    }

    #[inline(always)]
    pub fn slot(a: &Arena, page: usize, i: usize) -> *mut L::Obj { (a.addr(page) + i * Self::SLOT) as *mut L::Obj }

    /// The link word of slot `p`.
    ///
    /// # Safety
    /// `p` is a slot of a readable page of the arena.
    #[inline(always)]
    pub unsafe fn link(p: *mut L::Obj) -> *mut *mut L::Obj {
        // SAFETY: LINK is inside the slot and 8-aligned
        unsafe { (p as *mut u8).add(Self::LINK) as *mut *mut L::Obj }
    }

    /// Put free slot `p` of non-moving page `pg` on the page's free list.
    #[inline(always)]
    fn push_free(&mut self, pg: usize, p: *mut L::Obj) {
        // SAFETY: a free slot of a non-moving page: its link word is ours
        unsafe { Self::link(p).write(self.head[pg] as *mut L::Obj); }
        self.head[pg] = p as usize;
        self.flen[pg] += 1;
        self.slots_free += 1;
    }

    /// Does non-moving page `pg` have room (its free list, or its untouched tail)?
    #[inline(always)]
    pub fn has_room(&self, a: &Arena, pg: usize) -> bool { self.head[pg] != 0 || (a.used[pg] as usize) < Self::PER_PAGE }

    /// Page `pg` is non-moving from now on, with `used` objects from its start; not offered to take() yet.
    pub fn adopt(&mut self, a: &mut Arena, pg: usize, used: usize) {
        a.state[pg] = P_FIXED;
        a.used[pg] = used as u16;
        self.objs[pg] = used as u16;
        self.slots_free += Self::PER_PAGE - used;
    }

    /// Offer page `pg` to take().
    pub fn offer(&mut self, a: &Arena, pg: usize) { if self.has_room(a, pg) { self.avail.push(pg as u32); } }

    // A new non-moving page with `used` objects from its start; the slots past them are not touched
    // (a pinned page's tail is often most of it) until take() bumps into them.
    pub fn add(&mut self, a: &mut Arena, pg: usize, used: usize) {
        self.adopt(a, pg, used);
        if used < Self::PER_PAGE { self.avail.push(pg as u32); }
    }

    fn add_page(&mut self, a: &mut Arena) {
        let pg = a.take();
        self.add(a, pg, 0);
        self.pages.push(pg as u32);
    }

    /// A non-moving page with no object left goes back to the arena.
    fn release(&mut self, a: &mut Arena, pg: usize) {
        self.slots_free -= self.flen[pg] as usize + (Self::PER_PAGE - a.used[pg] as usize);
        (self.objs[pg], self.flen[pg], self.head[pg]) = (0, 0, 0);
        a.release(pg);
    }

    /// A free slot for a new object (the caller writes it), counted as holding one.
    pub fn take(&mut self, a: &mut Arena) -> *mut L::Obj {
        let pg = loop {
            match self.avail.last() {
                None => self.add_page(a),
                Some(&pg) if !self.has_room(a, pg as usize) => { self.avail.pop(); }
                Some(&pg) => break pg as usize,
            }
        };
        let p = if self.head[pg] != 0 {
            let p = self.head[pg] as *mut L::Obj;
            // SAFETY: a free slot of the non-moving page `pg`: it holds a link
            self.head[pg] = unsafe { Self::link(p).read() } as usize;
            self.flen[pg] -= 1;
            p
        } else {
            a.used[pg] += 1;
            Self::slot(a, pg, a.used[pg] as usize - 1)
        };
        self.objs[pg] += 1;
        self.slots_free -= 1;
        p
    }

    /// Finalize the objects of page `pg` that do not carry `mark`; returns (marked, died).  The page is walked
    /// only if some object on it died (fewer marks than objects), and only until its dead are found.  A page
    /// left without an object is released: then `false`.
    pub fn sweep_page(&mut self, a: &mut Arena, lang: &mut L, pg: usize, mark: u32) -> (usize, u64, bool) {
        let (objs, marks) = (self.objs[pg] as usize, self.marks[pg] as usize);
        assert!(marks <= objs, "more marks than objects on a non-moving page");
        self.marks[pg] = 0;
        let mut todo = objs - marks;
        let dead = todo as u64;
        let mut i = 0;
        while todo > 0 {
            assert!(i < a.used[pg] as usize, "a non-moving page has fewer dead objects than its counts say");
            let p = Self::slot(a, pg, i);
            i += 1;
            // SAFETY: below the extent of a non-moving page (its objects are all below it): an initialized header
            let h = unsafe { header::<L>(p) };
            let f = h.get();
            if f & (FREE | mark) != 0 { continue; }
            todo -= 1;
            // SAFETY: allocated and unmarked: an initialized object nothing refers to; then the slot is ours
            unsafe {
                lang.finalize(NonNull::new_unchecked(p));
                if CHECK { lang.poison(NonNull::new_unchecked(p)); }
            }
            if CHECK { h.set(FREE | QUAR); self.quarantine.push_back(p); } else { h.set(FREE); self.push_free(pg, p); }
        }
        self.objs[pg] = marks as u16;
        if marks == 0 { self.release(a, pg); return (0, dead, false); }
        (marks, dead, true)
    }

    /// Sweep the non-moving space after a trace that marked with `self.mark`; returns (live, died).
    pub fn sweep(&mut self, a: &mut Arena, lang: &mut L) -> (usize, u64) {
        let (mut live, mut dead) = (0, 0u64);
        let mut fixed = std::mem::take(&mut self.pages);
        let mark = self.mark;
        fixed.retain(|&pg| {
            let (l, d, keep) = self.sweep_page(a, lang, pg as usize, mark);
            live += l;
            dead += d;
            keep
        });
        if CHECK {
            while self.quarantine.len() > QUARANTINE {
                let p = self.quarantine.pop_front().unwrap();
                // its page may have been released (and reused) since
                let Some(pg) = a.page_of(p as usize).filter(|&pg| a.state[pg] == P_FIXED) else { continue };
                if (p as usize - a.addr(pg)) / Self::SLOT >= a.used[pg] as usize { continue; }
                // SAFETY: a slot below the extent of a non-moving page (checked): its header is initialized
                unsafe { if header::<L>(p).get() == FREE | QUAR { header::<L>(p).set(FREE); self.push_free(pg, p); } }
            }
        }
        // the pages with free slots, once each, none released
        self.avail.clear();
        for &pg in &fixed { if self.has_room(a, pg as usize) { self.avail.push(pg); } }
        self.pages = fixed;
        self.mark ^= MARK_A | MARK_B;
        (live, dead)
    }
}
