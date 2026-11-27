// A toy language over runtime/gc, to test the backends without an interpreter.
#[path = "../../gc/mod.rs"]
pub mod astrust_gc;

#[cfg(test)]
mod tests {
    use crate::astrust_gc::copy::{Config, Copy};
    use crate::astrust_gc::mark_sweep::MarkSweep;
    use crate::astrust_gc::*;
    use std::ptr::NonNull;

    const SIDE: u32 = 1;       // has a side-table entry keyed by address (GcLang::moved)
    const STACK: u32 = 2;      // `b` is an ambiguous word, not a reference
    const WEAKB: u32 = 4;      // `b` is a weak reference

    // a reference: 0 = nil, odd = an integer, else an object's address
    #[repr(C)]
    struct Obj { a: usize, b: usize, gc: GcHeader, flags: u32, id: u64, own: Option<Box<u64>> }

    #[derive(Default)]
    struct Toy {
        roots: Vec<usize>,
        ambiguous: Vec<usize>,
        side: std::collections::HashMap<usize, u64>,
        weak_holders: Vec<usize>,
        finalized: Vec<u64>,
        poisoned: Vec<usize>,
        moves: usize,
        owners: bool,
    }

    // SAFETY: Obj has its GcHeader in `gc`, alignment 8; references are made from allocated objects only
    unsafe impl GcLang for Toy {
        type Ref = usize;
        type Obj = Obj;
        const HEADER_OFFSET: usize = std::mem::offset_of!(Obj, gc);
        const AMBIGUOUS_ROOTS: bool = true;
        const WRITE_BARRIERS: bool = true;
        fn as_object(r: usize) -> Option<NonNull<Obj>> { if r & 1 == 0 { NonNull::new(r as *mut Obj) } else { None } }
        fn from_object(p: NonNull<Obj>) -> usize { p.as_ptr() as usize }
        fn visit_roots<V: RootVisitor<Self>>(&mut self, v: &mut V) {
            for r in &mut self.roots { v.visit(r); }
            v.visit_ambiguous(&self.ambiguous);
        }
        fn scan_edges<V: RootVisitor<Self>>(&mut self, o: &mut Obj, v: &mut V) {
            v.visit(&mut o.a);
            if o.flags & STACK != 0 { v.visit_ambiguous(std::slice::from_ref(&o.b)); }
            else if o.flags & WEAKB != 0 { self.weak_holders.push(o as *mut Obj as usize); v.keep_remembered(); }
            else { v.visit(&mut o.b); }
        }
        unsafe fn finalize(&mut self, obj: NonNull<Obj>) {
            // SAFETY: a dead, initialized object, handed over once
            let o = unsafe { &mut *obj.as_ptr() };
            if o.flags & SIDE != 0 { assert_eq!(self.side.remove(&(obj.as_ptr() as usize)), Some(o.id)); }
            assert!(o.own.take().is_some(), "finalized twice: {}", o.id);
            self.finalized.push(o.id);
        }
        unsafe fn poison(&mut self, obj: NonNull<Obj>) {
            // SAFETY: a dead slot the backend keeps off the free list
            unsafe { (*obj.as_ptr()).a = 0xbad0; }
            self.poisoned.push(obj.as_ptr() as usize);
        }
        fn sweep_weak<W: WeakVisitor<Self>>(&mut self, w: &mut W) {
            for h in std::mem::take(&mut self.weak_holders) {
                // SAFETY: a holder scanned by this collection, at its current address
                let o = unsafe { &mut *(h as *mut Obj) };
                if !w.alive(&mut o.b) { o.b = 0; }
            }
        }
        fn wants_moved(o: &Obj) -> bool { o.flags & SIDE != 0 }
        fn moved(&mut self, from: NonNull<Obj>, to: &mut Obj) {
            let id = self.side.remove(&(from.as_ptr() as usize)).expect("a side entry");
            assert_eq!(id, to.id);
            self.side.insert(to as *mut Obj as usize, id);
            self.moves += 1;
        }
        fn owns_ambiguous(&self) -> bool { self.owners }
        fn scan_ambiguous<V: RootVisitor<Self>>(&mut self, o: &mut Obj, v: &mut V) {
            if o.flags & STACK != 0 { v.visit_ambiguous(std::slice::from_ref(&o.b)); }
        }
    }

    const OBJ: usize = std::mem::size_of::<Obj>();

    fn cfg() -> Config { Config { threshold_min: 1 << 20, purge: false, release_from: false, arena_bytes: 64 << 20 } }

    struct T<B: GcBackend<Toy>> { gc: Gc<Toy, B>, l: Toy, next: u64 }
    impl<B: GcBackend<Toy>> T<B> {
        fn with(b: B) -> Self { T { gc: Gc::with_backend(b), l: Toy::default(), next: 0 } }
        fn obj(&mut self, a: usize, b: usize, flags: u32) -> usize {
            self.next += 1;
            let id = self.next;
            let p = self.gc.alloc(&mut self.l, || Obj { a, b, gc: GcHeader::new(), flags, id, own: Some(Box::new(id)) });
            if flags & SIDE != 0 { self.l.side.insert(p.as_ptr() as usize, id); }
            p.as_ptr() as usize
        }
        fn fixed(&mut self, a: usize, b: usize) -> usize {
            self.next += 1;
            let id = self.next;
            self.gc.alloc_fixed(&mut self.l, || Obj { a, b, gc: GcHeader::new(), flags: 0, id, own: Some(Box::new(id)) }).as_ptr() as usize
        }
        fn collect(&mut self) { self.gc.collect(&mut self.l) }
        fn ids(&mut self) -> Vec<u64> {
            let mut ids = vec![];
            // SAFETY: each_object hands out allocated objects
            self.gc.each_object(|p| ids.push(unsafe { p.as_ref() }.id));
            ids.sort();
            ids
        }
    }
    // SAFETY (callers): `r` is the current address of a live object of the test's heap
    fn o<'a>(r: usize) -> &'a mut Obj { unsafe { &mut *(r as *mut Obj) } }
    fn copy() -> T<Copy<Toy>> { T::with(Copy::with_config(cfg())) }

    #[test]
    fn moves_survivors_and_finalizes_the_dead_once() {
        let mut t = copy();
        let leaf = t.obj(7, 9, 0);
        let mid = t.obj(leaf, leaf, 0);
        let dead = t.obj(mid, 0, 0);
        let dead_id = o(dead).id;
        t.l.roots.push(mid);
        t.collect();
        let mid2 = t.l.roots[0];
        assert_ne!(mid2, mid, "the survivor moved");
        assert_eq!(o(mid2).id, 2);
        assert_eq!(o(mid2).a, o(mid2).b, "both edges forwarded to the one copy");
        assert_eq!((o(o(mid2).a).a, o(o(mid2).a).b, o(o(mid2).a).id), (7, 9, 1));
        assert_eq!(t.l.finalized, vec![dead_id]);
        t.l.roots.clear();
        t.collect();
        t.l.finalized.sort();
        assert_eq!(t.l.finalized, vec![1, 2, 3]);
        t.collect();
        assert_eq!(t.l.finalized.len(), 3);
        let s = t.gc.stats();
        assert_eq!((s.allocated, s.freed), (3, 3));
    }

    #[test]
    fn long_list_and_cycle() {
        let mut t = copy();
        let mut head = 0;
        for _ in 0..200_000 { head = t.obj(head, 1, 0); t.l.roots.clear(); t.l.roots.push(head); }
        let first = { let mut p = head; while o(p).a != 0 { p = o(p).a; } p };
        o(first).b = t.l.roots[0];                       // a cycle through the whole list
        let before = t.gc.ctl.collections();
        t.collect();
        assert!(before >= 1, "the threshold triggered collections on the way: {before}");
        let (mut p, mut n) = (t.l.roots[0], 0);
        loop { n += 1; if o(p).a == 0 { break; } p = o(p).a; }
        assert_eq!(n, 200_000);
        assert_eq!(o(p).b, t.l.roots[0]);
        assert!(t.l.finalized.is_empty());
        let s = t.gc.stats();
        assert_eq!(s.allocated - s.freed, 200_000);
    }

    #[test]
    fn fixed_objects_stay_and_their_edges_are_updated() {
        let mut t = copy();
        let m = t.obj(3, 5, 0);
        let f = t.fixed(m, 0);
        let g = t.fixed(0, 0);          // unreachable: swept
        let h = t.obj(f, 0, 0);
        t.l.roots.push(h);
        t.collect();
        let h2 = t.l.roots[0];
        assert_eq!(o(h2).a, f, "a non-moving object keeps its address");
        assert_ne!(o(f).a, m);
        assert_eq!(o(o(f).a).id, 1);
        assert_eq!(t.l.finalized, vec![3]);
        // the freed slot is reused by the next fixed allocation
        assert_eq!(t.fixed(0, 0), g);
        t.l.roots.clear();
        t.collect();
        assert_eq!(t.l.finalized.len(), 5);
    }

    #[test]
    fn ambiguous_roots_pin_without_retaining_neighbours() {
        let mut t = copy();
        let x = t.obj(11, 0, 0);
        let y = t.obj(13, 0, 0);          // same page, not referenced
        let z = t.obj(x, 0, 0);
        t.l.ambiguous.push(x + 20);       // an interior pointer
        t.l.ambiguous.push(0xdead_0000);  // not a heap word
        t.l.roots.push(z);
        t.collect();
        assert_eq!(o(x).a, 11, "the designated object is alive in place");
        assert_eq!(o(t.l.roots[0]).a, x);
        // the page was pinned as a whole (z shares it and stays too), but y died
        assert_eq!(t.l.roots[0], z);
        assert_eq!(t.l.finalized, vec![o(y).id]);
        assert_eq!(t.gc.backend().pinned_pages, 1);
        t.l.ambiguous.clear();
        t.l.roots.clear();
        t.collect();
        assert_eq!(t.l.finalized.len(), 3, "a pinned page's objects die when unreferenced");
        // later objects move again
        let w = t.obj(1, 1, 0);
        t.l.roots.push(w);
        t.collect();
        assert_ne!(t.l.roots[0], w);
    }

    #[test]
    fn ambiguous_words_owned_by_objects() {
        let mut t = copy();
        t.l.owners = true;
        let x = t.obj(21, 0, 0);
        for _ in 0..5000 { t.obj(0, 0, 0); }       // x's page is not the holder's
        let holder = t.obj(0, x, STACK);
        t.l.roots.push(holder);
        t.collect();
        let h2 = t.l.roots[0];
        assert_ne!(h2, holder);
        assert_eq!(o(h2).b, x, "an ambiguous word is never rewritten");
        assert_eq!((o(x).a, o(x).id), (21, 1));
    }

    #[test]
    fn side_tables_follow_moves() {
        let mut t = copy();
        let a = t.obj(0, 0, SIDE);
        t.obj(0, 0, SIDE);
        t.l.roots.push(a);
        t.collect();
        assert_eq!(t.l.moves, 1);
        assert_eq!(t.l.side.len(), 1);
        assert_eq!(t.l.side[&t.l.roots[0]], 1);
        t.l.roots.clear();
        t.collect();
        assert!(t.l.side.is_empty());
    }

    #[test]
    fn weak_references() {
        let mut t = copy();
        let kept = t.obj(1, 1, 0);
        let lost = t.obj(3, 3, 0);
        let w1 = t.obj(0, kept, WEAKB);
        let w2 = t.obj(0, lost, WEAKB);
        t.l.roots.extend([kept, w1, w2]);
        t.collect();
        let (kept2, w1b, w2b) = (t.l.roots[0], t.l.roots[1], t.l.roots[2]);
        assert_eq!(o(w1b).b, kept2, "a weak slot follows its referent");
        assert_eq!(o(w2b).b, 0);
        assert_eq!(t.l.finalized, vec![2]);
    }

    #[test]
    fn pin_keeps_the_address() {
        let mut t = copy();
        let a = t.obj(5, 0, 0);
        let b = t.obj(a, 0, 0);
        // SAFETY: a live object
        t.gc.pin(unsafe { NonNull::new_unchecked(a as *mut Obj) });
        let c = t.obj(a, 0, 0);            // allocated after the bump page was closed
        t.l.roots.extend([b, c]);
        t.collect();
        assert_eq!(o(t.l.roots[1]).a, a);
        assert_ne!(t.l.roots[1], c);
        assert_eq!(o(a).a, 5);
        let f = t.fixed(0, 0);
        assert_eq!(f & !0xffff, a & !0xffff, "the pinned page's free slots serve fixed allocations");
    }

    #[test]
    fn stress_keeps_the_pending_object() {
        let mut t = copy();
        t.gc.set_stress(1);
        let mut head = 0;
        for i in 0..2000 {
            let prev = t.l.roots.first().copied().unwrap_or(0);
            head = t.obj(prev, 2 * i + 1, 0);
            t.l.roots.clear();
            t.l.roots.push(head);
        }
        assert!(t.gc.ctl.collections() >= 2000);
        let (mut p, mut n) = (head, 0);
        while p != 0 { n += 1; p = o(p).a; }
        assert_eq!(n, 2000);
        assert!(t.l.finalized.is_empty());
    }

    #[test]
    fn threshold_policy() {
        // 1 MiB minimum: no collection below it, then one per FACTOR x live
        let mut t = copy();
        let per_mib = (1 << 20) / OBJ;
        for _ in 0..per_mib / 2 { t.obj(0, 0, 0); }
        assert_eq!(t.gc.ctl.collections(), 0);
        for _ in 0..per_mib { t.obj(0, 0, 0); }
        assert_eq!(t.gc.ctl.collections(), 1);
        assert_eq!(t.gc.backend().threshold(), 1 << 20);
        // 3 MiB live: the next threshold is 6 MiB
        t.gc.set_disabled(true);
        for _ in 0..3 * per_mib { let prev = t.l.roots.pop().unwrap_or(0); let h = t.obj(prev, 1, 0); t.l.roots.push(h); }
        t.gc.set_disabled(false);
        t.collect();
        let live = t.ids().len();
        assert!(live >= 3 * per_mib && live < 3 * per_mib + 2 * 65536 / OBJ, "{live}");
        assert_eq!(t.gc.backend().threshold(), 2 * live * OBJ);
        let n = t.gc.ctl.collections();
        for _ in 0..5 * per_mib { t.obj(0, 0, 0); }
        assert_eq!(t.gc.ctl.collections(), n);
        for _ in 0..2 * per_mib { t.obj(0, 0, 0); }
        assert_eq!(t.gc.ctl.collections(), n + 1);
    }

    #[test]
    fn external_memory_triggers() {
        let mut t = copy();
        t.obj(0, 0, 0);
        t.gc.account_external(2 << 20);
        assert_eq!(t.gc.ctl.collections(), 0);
        t.obj(0, 0, 0);
        assert_eq!(t.gc.ctl.collections(), 1);
        // GC.disable: no collection, and the page keeps filling
        t.gc.set_disabled(true);
        let a = t.obj(0, 0, 0);
        t.gc.account_external(2 << 20);
        let b = t.obj(0, 0, 0);
        assert_eq!(t.gc.ctl.collections(), 1);
        assert_eq!(b - a, OBJ);
    }

    #[test]
    fn each_object_and_stats() {
        let mut t = copy();
        let a = t.obj(0, 0, 0);
        let f = t.fixed(a, 0);
        t.l.roots.push(f);
        t.obj(0, 0, 0);
        assert_eq!(t.ids(), vec![1, 2, 3]);
        t.collect();
        assert_eq!(t.ids(), vec![1, 2]);
        let s = t.gc.stats();
        assert_eq!((s.allocated, s.freed), (3, 1));
        assert_eq!(s.slots - s.free, 2, "{s:?}");
    }

    // the same script on both backends: what survives and what is finalized agree
    fn script<B: GcBackend<Toy>>(mut t: T<B>) -> (Vec<u64>, Vec<u64>) {
        let mut rng = 12345u64;
        let mut next = || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; rng };
        for _ in 0..20_000 {
            let n = t.l.roots.len();
            let ia = if n > 0 && next() % 3 != 0 { Some(next() as usize % n) } else { None };
            let ib = if n > 0 && next() % 3 == 0 { Some(next() as usize % n) } else { None };
            // read after nothing else can collect: the allocation's own collection sees them in the new object
            let v = t.obj(ia.map_or(0, |i| t.l.roots[i]), ib.map_or(1, |i| t.l.roots[i]), 0);
            if next() % 4 == 0 { t.l.roots.push(v); }
            if t.l.roots.len() > 64 { let i = next() as usize % 64; t.l.roots.swap_remove(i); }
            if next() % 1024 == 0 { t.collect(); }
        }
        t.collect();
        let live = t.ids();
        let mut fin = std::mem::take(&mut t.l.finalized);
        fin.sort();
        (live, fin)
    }

    #[test]
    fn agrees_with_marksweep() {
        let ms = script(T::with(MarkSweep::<Toy>::new()));
        let cp = script(copy());
        assert_eq!(ms.0, cp.0);
        assert_eq!(ms.1, cp.1);
        assert!(!cp.0.is_empty() && !cp.1.is_empty());
    }

    #[test]
    fn check_variant_quarantines_fixed_slots() {
        let mut t = T::with(Copy::<Toy, true>::with_config(Config { purge: true, ..cfg() }));
        let f = t.fixed(0, 0);
        let keep = t.fixed(0, 0);
        t.l.roots.push(keep);
        t.collect();
        assert_eq!(t.l.finalized, vec![1]);
        assert_ne!(t.fixed(0, 0), f, "a dead slot is not reused at once");
    }

    // the sweep walks only pages where something died: every dead fixed object is still finalized once,
    // survivors of many collections (alternating mark bits) stay, and slots are reused page by page
    #[test]
    fn fixed_sweep_skips_pages_without_dead() {
        let mut t = copy();
        let per_page = 65536 / OBJ;
        let all: Vec<usize> = (0..3 * per_page).map(|_| t.fixed(0, 0)).collect();
        // keep every object of the first page and one in ten of the others
        let kept: Vec<usize> = all.iter().enumerate().filter(|&(i, _)| i < per_page || i % 10 == 0).map(|(_, &r)| r).collect();
        t.l.roots.extend(&kept);
        t.collect();
        let dead: u64 = (3 * per_page - kept.len()) as u64;
        assert_eq!(t.l.finalized.len() as u64, dead);
        for round in 0..5 {
            t.collect();
            assert_eq!(t.l.finalized.len() as u64, dead, "round {round}: nothing more dies");
            for &r in &kept { assert!(o(r).own.is_some()); }
        }
        let s = t.gc.stats();
        assert_eq!((s.allocated - s.freed) as usize, kept.len());
        assert_eq!(s.slots - s.free, kept.len(), "{s:?}");
        // the freed slots are reused before a new page is taken
        let pages = t.gc.backend().fixed_pages();
        let fresh: Vec<usize> = (0..dead as usize).map(|_| t.fixed(0, 0)).collect();
        assert_eq!(t.gc.backend().fixed_pages(), pages);
        let mut a: Vec<usize> = all.iter().copied().filter(|r| !kept.contains(r)).collect();
        let mut b = fresh.clone();
        a.sort(); b.sort();
        assert_eq!(a, b);
        // drop half of the survivors: they die exactly once
        let half: Vec<usize> = kept.iter().copied().step_by(2).collect();
        t.l.roots.clear();
        t.l.roots.extend(&half);
        t.collect();
        assert_eq!(t.l.finalized.len(), all.len() + fresh.len() - half.len());
        let mut f = t.l.finalized.clone();
        f.sort(); f.dedup();
        assert_eq!(f.len(), t.l.finalized.len(), "finalized once each");
    }

    #[test]
    fn empty_fixed_pages_are_released() {
        let mut t = copy();
        let per_page = 65536 / OBJ;
        let first = t.fixed(0, 0);
        for _ in 0..3 * per_page { t.fixed(0, 0); }
        assert_eq!(t.gc.backend().fixed_pages(), 4);
        t.l.roots.push(first);
        t.collect();
        assert_eq!(t.gc.backend().fixed_pages(), 1, "pages with no object left are released");
        let s = t.gc.stats();
        assert_eq!(s.slots - s.free, 1, "{s:?}");
        // a released page's slots are not on any free list: the next fixed objects go to the kept page
        let n = t.fixed(0, 0);
        assert_eq!(n & !0xffff, first & !0xffff);
        t.l.roots.clear();
        t.collect();
        assert_eq!(t.gc.backend().fixed_pages(), 0);
        assert_eq!(t.l.finalized.len(), 3 * per_page + 2);
    }

    // a pinned page (ambiguous word) whose objects die over several collections, and weak references to fixed objects
    #[test]
    fn pinned_page_dies_gradually() {
        let mut t = copy();
        let objs: Vec<usize> = (0..100).map(|i| t.obj(2 * i + 1, 0, 0)).collect();
        t.l.ambiguous.push(objs[0]);
        t.l.roots.extend(&objs[..50]);
        let w = t.obj(0, objs[60], WEAKB);
        t.l.roots.push(w);
        t.collect();
        assert_eq!(t.gc.backend().pinned_pages, 1);
        // w was on the pinned page too
        assert_eq!(t.l.roots[50], w);
        assert_eq!(o(w).b, 0, "a weak reference to a dead object of a pinned page is cleared");
        assert_eq!(t.l.finalized.len(), 50);
        t.l.roots.pop();
        t.collect();
        assert_eq!(t.l.finalized.len(), 51);
        for k in (1..50).rev() {
            t.l.roots.truncate(k);
            t.collect();
            assert_eq!(t.l.finalized.len(), 51 + (50 - k), "after dropping root {k}");
        }
        // objs[0] stays (ambiguous word); everything else died once
        assert_eq!(t.ids(), vec![1]);
        t.l.ambiguous.clear();
        t.l.roots.clear();
        t.collect();
        assert_eq!(t.gc.backend().fixed_pages(), 0);
        assert_eq!(t.l.finalized.len(), 101);
    }

    // the random script with fixed objects as well: the same survivors and dead as marksweep
    fn script_fixed<B: GcBackend<Toy>>(mut t: T<B>) -> (Vec<u64>, Vec<u64>) {
        let mut rng = 987654u64;
        let mut next = || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; rng };
        for _ in 0..30_000 {
            let n = t.l.roots.len();
            let ia = if n > 0 && next() % 3 != 0 { Some(next() as usize % n) } else { None };
            let ib = if n > 0 && next() % 3 == 0 { Some(next() as usize % n) } else { None };
            let (a, b) = (ia.map_or(0, |i| t.l.roots[i]), ib.map_or(1, |i| t.l.roots[i]));
            let v = if next() % 3 == 0 { t.fixed(a, b) } else { t.obj(a, b, 0) };
            if next() % 4 == 0 { t.l.roots.push(v); }
            if t.l.roots.len() > 64 { let i = next() as usize % 64; t.l.roots.swap_remove(i); }
            if next() % 512 == 0 { t.collect(); }
        }
        t.collect();
        let live = t.ids();
        let mut fin = std::mem::take(&mut t.l.finalized);
        fin.sort();
        (live, fin)
    }

    #[test]
    fn agrees_with_marksweep_with_fixed_objects() {
        let ms = script_fixed(T::with(MarkSweep::<Toy>::new()));
        let cp = script_fixed(copy());
        assert_eq!(ms.0, cp.0);
        assert_eq!(ms.1, cp.1);
        let ck = script_fixed(T::with(Copy::<Toy, true>::with_config(Config { purge: true, ..cfg() })));
        assert_eq!(ms.0, ck.0);
        assert_eq!(ms.1, ck.1);
        assert!(!cp.0.is_empty() && !cp.1.is_empty());
    }

    // CHECK: a dead fixed slot is poisoned and stays off the free lists for QUARANTINE dead slots
    #[test]
    fn check_quarantine_poisons_and_delays_reuse() {
        // no collection but ours
        let mut t = T::with(Copy::<Toy, true>::with_config(Config { purge: true, threshold_min: 1 << 40, ..cfg() }));
        let keep = t.fixed(0, 0);
        let first = t.fixed(0, 0);
        t.l.roots.push(keep);
        t.collect();
        assert_eq!(t.l.poisoned, vec![first]);
        assert_eq!(o(first).a, 0xbad0);
        let mut seen_first = false;
        let mut dead = 1;
        while dead <= (1 << 16) + 5000 && !seen_first {
            let batch: Vec<usize> = (0..1000).map(|_| t.fixed(0, 0)).collect();
            seen_first = batch.contains(&first);
            if !seen_first { t.collect(); dead += 1000; }
        }
        assert!(seen_first, "the slot comes back after the quarantine");
        assert!(dead > 1 << 16, "not before {} slots died ({dead})", 1 << 16);
        assert_eq!(t.l.poisoned.len(), dead);
    }

    // a pinned page's tail is not initialized (it is bumped into by alloc_fixed): an ambiguous word pointing
    // there designates nothing, and the tail serves fixed allocations after the free list
    #[test]
    fn pinned_tail_is_bumped_into() {
        let mut t = T::with(Copy::<Toy>::with_config(Config { purge: true, ..cfg() }));
        let x = t.obj(5, 0, 0);
        let y = t.obj(7, 0, 0);
        let base = x & !0xffff;
        // into the tail, far past the two objects
        t.l.ambiguous.extend([x, base + 1000 * OBJ + 8]);
        t.l.roots.push(x);
        t.collect();
        assert_eq!(t.l.finalized, vec![o(y).id]);
        assert_eq!(t.ids(), vec![1]);
        let s = t.gc.stats();
        assert_eq!(s.slots - s.free, 1, "{s:?}");
        // y's slot first (free list), then the tail in order
        let f1 = t.fixed(0, 0);
        let f2 = t.fixed(0, 0);
        assert_eq!((f1, f2), (y, base + 2 * OBJ));
        t.collect();
        assert_eq!(t.ids(), vec![1]);
        assert_eq!(t.l.finalized.len(), 3);
    }

    // PURGE: released pages are made PROT_NONE by runs; a stale reference into the middle of a run faults
    #[test]
    fn purge_faults_inside_a_released_run() {
        if std::env::var_os("ASTRUST_GC_TEST_PURGE_RUN_CHILD").is_some() {
            let mut t = T::with(Copy::<Toy>::with_config(Config { purge: true, ..cfg() }));
            let all: Vec<usize> = (0..5 * 65536 / OBJ).map(|i| t.obj(2 * i + 1, 0, 0)).collect();
            let mid = all[all.len() / 2];
            t.l.roots.push(all[0]);
            t.collect();
            assert_eq!(o(t.l.roots[0]).a, 1);
            eprintln!("child: reading the stale address");
            std::process::exit(if std::hint::black_box(o(mid)).a != 0 { 3 } else { 4 });
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::purge_faults_inside_a_released_run", "--nocapture", "--test-threads=1"])
            .env("ASTRUST_GC_TEST_PURGE_RUN_CHILD", "1").output().unwrap();
        use std::os::unix::process::ExitStatusExt;
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("child: reading the stale address"), "{err}");
        assert_eq!(out.status.signal(), Some(11), "status {:?}\n{err}", out.status);
    }

    // PURGE: a stale reference faults.  The child half runs only when re-executed by the parent.
    #[test]
    fn purge_faults_on_a_stale_reference() {
        if std::env::var_os("ASTRUST_GC_TEST_PURGE_CHILD").is_some() {
            let mut t = T::with(Copy::<Toy>::with_config(Config { purge: true, ..cfg() }));
            let a = t.obj(41, 0, 0);
            t.l.roots.push(a);
            t.collect();
            assert_eq!(o(t.l.roots[0]).a, 41);
            eprintln!("child: reading the stale address");
            std::process::exit(if std::hint::black_box(o(a)).a == 41 { 3 } else { 4 });
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::purge_faults_on_a_stale_reference", "--nocapture", "--test-threads=1"])
            .env("ASTRUST_GC_TEST_PURGE_CHILD", "1").output().unwrap();
        use std::os::unix::process::ExitStatusExt;
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("child: reading the stale address"), "{err}");
        assert_eq!(out.status.signal(), Some(11), "status {:?}\n{err}", out.status);
    }

    // the control for the test above: without PURGE the same read does not fault
    #[test]
    fn without_purge_a_stale_read_does_not_fault() {
        let mut t = copy();
        let a = t.obj(41, 0, 0);
        t.l.roots.push(a);
        t.collect();
        assert_ne!(t.l.roots[0], a);
        let _ = std::hint::black_box(o(a)).id;
    }

    #[test]
    fn purge_reuses_pages_only_after_the_arena() {
        let mut t = T::with(Copy::<Toy>::with_config(Config { purge: true, arena_bytes: 32 * 65536, ..cfg() }));
        let mut seen = std::collections::HashSet::new();
        let mut reused_at = None;
        for i in 0..100 {
            let a = t.obj(0, 0, 0);
            t.l.roots.clear();
            t.l.roots.push(a);
            t.collect();
            if !seen.insert(t.l.roots[0] & !0xffff) && reused_at.is_none() { reused_at = Some(i); }
        }
        assert!(reused_at.is_some_and(|i| i >= 30), "{reused_at:?}");
        assert_eq!(o(t.l.roots[0]).id, 100);
    }

    // ---- copy_gen ---------------------------------------------------------------------------------

    use crate::astrust_gc::copy_gen::{Config as GenConfig, CopyGen, MAX_REMSET};

    // 1 MiB young, no automatic major below 64 MiB promoted, the barrier trusted
    fn gcfg() -> GenConfig { GenConfig { young_bytes: 1 << 20, major_threshold_min: 64 << 20, arena_bytes: 256 << 20, ..GenConfig::new(false, true) } }
    fn gen() -> T<CopyGen<Toy>> { T::with(CopyGen::with_config(gcfg())) }
    fn gen_check() -> T<CopyGen<Toy, true>> { T::with(CopyGen::with_config(GenConfig { arena_bytes: 256 << 20, young_bytes: 1 << 20, major_threshold_min: 64 << 20, ..GenConfig::new(true, true) })) }

    impl<B: GcBackend<Toy>> T<B> {
        fn minor(&mut self) { self.gc.collect_minor(&mut self.l) }
        /// holder.a (or .b) = v, through the write barrier
        fn store(&mut self, holder: usize, b: bool, v: usize) {
            let h = o(holder);
            self.gc.store(NonNull::new(holder as *mut Obj).unwrap(), if b { &mut h.b } else { &mut h.a }, v);
        }
    }
    impl<const C: bool> T<CopyGen<Toy, C>> {
        fn is_old(&self, r: usize) -> bool { self.gc.backend().is_old(NonNull::new(r as *mut Obj).unwrap()) }
        /// A rooted object made old by a major; its root index.
        fn old_obj(&mut self, a: usize, b: usize, flags: u32) -> usize {
            let x = self.obj(a, b, flags);
            self.l.roots.push(x);
            self.collect();
            let i = self.l.roots.len() - 1;
            assert!(self.is_old(self.l.roots[i]));
            i
        }
    }

    #[test]
    fn gen_minor_moves_and_keeps_what_the_remembered_set_reaches() {
        let mut t = gen();
        let oi = t.old_obj(1, 1, 0);
        let old = t.l.roots[oi];
        let y = t.obj(7, 9, 0);
        let y2 = t.obj(y, 1, 0);
        let lost = t.obj(3, 3, 0);
        t.store(old, false, y2);
        assert_eq!(t.gc.backend().remembered(), 1);
        t.store(old, true, y2);
        assert_eq!(t.gc.backend().remembered(), 1, "remembered once");
        t.minor();
        assert_eq!(t.l.roots[oi], old, "a minor does not move an old object");
        let n2 = o(old).a;
        assert_ne!(n2, y2, "the young object moved");
        assert_eq!(o(old).b, n2);
        assert_eq!((o(n2).id, o(o(n2).a).id, o(o(n2).a).a, o(o(n2).a).b), (o(y2).id, o(y).id, 7, 9));
        assert!(!t.is_old(n2));
        assert_eq!(t.l.finalized, vec![o(lost).id]);
        assert_eq!(t.gc.backend().remembered(), 1, "still refers to the young space");
        assert_eq!((t.gc.backend().minors, t.gc.backend().majors), (1, 1));
        // the edge goes away: the holder leaves the remembered set, the young objects die at the next minor
        t.store(old, false, 1);
        t.store(old, true, 1);
        t.minor();
        assert_eq!(t.gc.backend().remembered(), 0);
        assert_eq!(t.l.finalized.len(), 3);
    }

    // the store without the barrier: the CHECK variant aborts at the next minor (the child half runs when re-executed)
    #[test]
    fn gen_check_detects_a_store_without_the_barrier() {
        if std::env::var_os("ASTRUST_GC_TEST_WB_CHILD").is_some() {
            let mut t = gen_check();
            let oi = t.old_obj(1, 1, 0);
            let y = t.obj(7, 9, 0);
            o(t.l.roots[oi]).a = y;
            eprintln!("child: a minor after the unbarriered store");
            t.minor();
            std::process::exit(3);
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::gen_check_detects_a_store_without_the_barrier", "--nocapture", "--test-threads=1"])
            .env("ASTRUST_GC_TEST_WB_CHILD", "1").output().unwrap();
        use std::os::unix::process::ExitStatusExt;
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("child: a minor after the unbarriered store"), "{err}");
        assert!(err.contains("VERIFY_WB") && err.contains("a store without the write barrier"), "{err}");
        assert_eq!(out.status.signal(), Some(6), "status {:?}\n{err}", out.status);
    }

    // ARO_GC_VERIFY_WB=report: the same store is listed, the holder remembered, and the young object kept
    #[test]
    fn gen_verify_report_lists_and_remembers() {
        let mut t = T::with(CopyGen::<Toy, true>::with_config(GenConfig { arena_bytes: 256 << 20, young_bytes: 1 << 20, major_threshold_min: 64 << 20,
                                                                          verify_wb_report: true, ..GenConfig::new(true, true) }));
        let oi = t.old_obj(1, 1, 0);
        let y = t.obj(7, 9, 0);
        o(t.l.roots[oi]).a = y;
        t.minor();
        assert_eq!(t.l.finalized.len(), 0);
        assert_eq!(o(o(t.l.roots[oi]).a).a, 7, "the remembered holder kept its young referent");
    }

    // the controls: with the barrier the CHECK variant is content and the object survives; without the check the
    // unbarriered store loses the object; with every old object a root it survives without a barrier
    #[test]
    fn gen_barrier_or_remember_all_keeps_the_young_object() {
        let mut t = gen_check();
        let oi = t.old_obj(1, 1, 0);
        let y = t.obj(7, 9, 0);
        t.store(t.l.roots[oi], false, y);
        t.minor();
        let n = o(t.l.roots[oi]).a;
        assert_eq!((o(n).a, o(n).b, o(n).id), (7, 9, 2));
        assert!(t.l.finalized.is_empty());

        let mut t = gen();
        let oi = t.old_obj(1, 1, 0);
        let y = t.obj(7, 9, 0);
        o(t.l.roots[oi]).a = y;
        t.minor();
        assert_eq!(t.l.finalized, vec![2], "not remembered: the young object was taken for dead");
        o(t.l.roots[oi]).a = 1;

        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { remember_all: true, ..gcfg() }));
        let oi = t.old_obj(1, 1, 0);
        let y = t.obj(7, 9, 0);
        o(t.l.roots[oi]).a = y;
        t.minor();
        let n = o(t.l.roots[oi]).a;
        assert_ne!(n, y);
        assert_eq!((o(n).a, o(n).b, o(n).id), (7, 9, 2));
        assert!(t.l.finalized.is_empty());
    }

    #[test]
    fn gen_promotion_at_the_configured_age() {
        for age in [0u32, 1, 3] {
            let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { promote_age: age, ..gcfg() }));
            let x = t.obj(5, 5, 0);
            t.l.roots.push(x);
            // `age` survivals in the young space, then the promotion
            for k in 0..age {
                t.minor();
                assert!(!t.is_old(t.l.roots[0]), "age {age}: young after {} minors", k + 1);
            }
            let before = t.l.roots[0];
            t.minor();
            assert!(t.is_old(t.l.roots[0]), "age {age}: old after {} minors", age + 1);
            assert_ne!(t.l.roots[0], before);
            assert_eq!(t.gc.backend().promoted, 1);
            let at = t.l.roots[0];
            t.minor();
            assert_eq!(t.l.roots[0], at, "an old object stays in a minor");
            assert_eq!((o(at).a, o(at).id), (5, 1));
        }
    }

    // a promoted object that refers to a young one is remembered by the collector itself
    #[test]
    fn gen_promotion_remembers_edges_to_the_young() {
        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { promote_age: 1, ..gcfg() }));
        let x = t.obj(1, 1, 0);
        t.l.roots.push(x);
        t.minor();
        let y = t.obj(9, 9, 0);
        o(t.l.roots[0]).a = y;                     // young into young: no barrier needed
        t.minor();                                  // x is promoted, y stays young
        let x2 = t.l.roots[0];
        assert!(t.is_old(x2) && !t.is_old(o(x2).a));
        assert_eq!(t.gc.backend().remembered(), 1);
        t.minor();
        assert!(t.is_old(o(x2).a), "y was promoted in its turn");
        assert_eq!(o(o(x2).a).id, 2);
        assert_eq!(t.gc.backend().remembered(), 0);
        assert!(t.l.finalized.is_empty());
    }

    #[test]
    fn gen_major_frees_old_garbage() {
        let mut t = gen();
        for _ in 0..100 { let x = t.obj(1, 1, 0); t.l.roots.push(x); }
        t.collect();
        assert!(t.l.roots.iter().all(|&r| t.is_old(r)));
        t.l.roots.truncate(10);
        t.minor();
        assert!(t.l.finalized.is_empty(), "a minor does not free old objects");
        assert_eq!(t.ids().len(), 100);
        t.collect();
        assert_eq!(t.l.finalized.len(), 90);
        assert_eq!(t.ids(), (1..=10).collect::<Vec<u64>>());
        let s = t.gc.stats();
        assert_eq!((s.allocated, s.freed), (100, 90));
        assert_eq!(s.slots - s.free, 10, "{s:?}");
    }

    // Toy::finalize asserts "not twice"; here every object is also finalized at least once
    #[test]
    fn gen_finalizes_exactly_once_across_minor_major_and_promotion() {
        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { promote_age: 2, ..gcfg() }));
        let mut rng = 4242u64;
        let mut next = || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; rng };
        for step in 0..20_000 {
            let n = t.l.roots.len();
            let a = if n > 0 && next() % 2 == 0 { t.l.roots[next() as usize % n] } else { 0 };
            let v = if next() % 50 == 0 { t.fixed(a, 1) } else { t.obj(a, 1, 0) };
            if next() % 3 == 0 { t.l.roots.push(v); }
            if t.l.roots.len() > 48 { let i = next() as usize % 48; t.l.roots.swap_remove(i); }
            if step % 97 == 0 { t.minor(); }
            if step % 1999 == 0 { t.collect(); }
        }
        assert!(t.gc.backend().promoted > 0);
        t.l.roots.clear();
        t.minor();
        t.collect();
        let mut f = t.l.finalized.clone();
        f.sort();
        assert_eq!(f, (1..=20_000).collect::<Vec<u64>>());
        assert!(t.ids().is_empty());
        let s = t.gc.stats();
        assert_eq!((s.allocated, s.freed), (20_000, 20_000));
    }

    #[test]
    fn gen_moved_is_called_for_young_and_promotion_copies() {
        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { promote_age: 2, ..gcfg() }));
        let a = t.obj(0, 0, SIDE);
        t.obj(0, 0, SIDE);                          // dies: its entry is removed by finalize
        t.l.roots.push(a);
        t.minor();
        assert_eq!(t.l.moves, 1);
        assert!(!t.is_old(t.l.roots[0]));
        assert_eq!(t.l.side.len(), 1);
        assert_eq!(t.l.side[&t.l.roots[0]], 1);
        t.minor();
        assert_eq!(t.l.moves, 2, "young to young again");
        t.minor();
        assert_eq!(t.l.moves, 3, "the promotion copy");
        assert!(t.is_old(t.l.roots[0]));
        assert_eq!(t.l.side[&t.l.roots[0]], 1);
        t.minor();
        assert_eq!(t.l.moves, 3, "an old object does not move in a minor");
        t.collect();
        assert_eq!(t.l.moves, 4, "a major moves it");
        assert_eq!(t.l.side[&t.l.roots[0]], 1);
        t.l.roots.clear();
        t.collect();
        assert!(t.l.side.is_empty());
    }

    #[test]
    fn gen_weak_references_across_generations() {
        let mut t = gen();
        // an old weak holder and young referents
        let wi = t.old_obj(0, 0, WEAKB);
        let w = t.l.roots[wi];
        let lost = t.obj(3, 3, 0);
        t.store(w, true, lost);
        t.minor();
        assert_eq!(o(w).b, 0, "old weak -> dead young: cleared by the minor");
        assert_eq!(t.l.finalized, vec![2]);
        let kept = t.obj(5, 5, 0);
        t.l.roots.push(kept);
        t.store(w, true, kept);
        t.minor();
        assert_eq!(o(w).b, t.l.roots[1], "old weak -> live young: follows the move");
        assert_ne!(o(w).b, kept);
        // no store since: the holder must still be looked at when the referent dies young
        t.l.roots.pop();
        t.minor();
        assert_eq!(o(w).b, 0, "the holder stayed remembered");
        assert_eq!(t.l.finalized.len(), 2);

        // a young weak holder and an old referent; then the referent dies in a major
        let ri = t.old_obj(9, 9, 0);
        let yw = t.obj(0, t.l.roots[ri], WEAKB);
        t.l.roots.push(yw);
        t.minor();
        let yw2 = *t.l.roots.last().unwrap();
        assert_eq!(o(yw2).b, t.l.roots[ri], "young weak -> old: kept by a minor");
        t.l.roots.remove(ri);
        t.minor();
        let yw3 = *t.l.roots.last().unwrap();
        assert_ne!(o(yw3).b, 0, "a minor does not judge old objects");
        t.collect();
        let yw4 = *t.l.roots.last().unwrap();
        assert_eq!(o(yw4).b, 0, "cleared by the major that frees the referent");

        // a major keeps such a holder remembered: what the barrier does not cover (here a raw store) is still seen
        let w = t.l.roots[0];
        t.collect();
        let w = { assert_ne!(t.l.roots[0], w); t.l.roots[0] };
        assert!(t.gc.backend().remembered() >= 1);
        let (kept, lost) = (t.obj(5, 5, 0), t.obj(7, 7, 0));
        t.l.roots.push(kept);
        o(w).b = lost;
        t.minor();
        assert_eq!(o(w).b, 0);
        o(w).b = *t.l.roots.last().unwrap();
        t.minor();
        assert_eq!(o(w).b, *t.l.roots.last().unwrap());

        // a weak holder promoted while its referent is young
        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { promote_age: 0, ..gcfg() }));
        let h = t.obj(0, 0, WEAKB);
        t.l.roots.push(h);
        t.minor();
        let h = t.l.roots[0];
        assert!(t.is_old(h));
        let y = t.obj(1, 1, 0);
        t.store(h, true, y);
        t.minor();
        assert_eq!(o(h).b, 0);
    }

    #[test]
    fn gen_pinned_pages_in_the_nursery() {
        let mut t = gen();
        let y = t.obj(21, 0, 0);
        let x = t.obj(y, 0, 0);
        let n = t.obj(13, 0, 0);            // same page, not referenced
        let z = t.obj(x, 0, 0);
        t.l.ambiguous.push(x + 20);         // an interior pointer
        t.l.roots.push(z);
        t.minor();
        assert_eq!(t.gc.backend().pinned_pages, 1);
        assert_eq!(t.l.roots[0], z, "the page stayed, with every survivor on it");
        assert_eq!((o(z).a, o(x).a, o(y).a), (x, y, 21));
        assert!(t.is_old(x) && t.is_old(z) && t.is_old(y), "survivors of a pinned page are old in place");
        assert_eq!(t.l.finalized, vec![o(n).id], "the neighbour died in the same minor");
        assert_eq!(t.gc.backend().fixed_pages(), 1);
        // an old-in-place object that refers to a young one
        let q = t.obj(31, 0, 0);
        t.store(x, false, q);
        t.l.ambiguous.clear();
        t.minor();
        assert_ne!(o(x).a, q);
        assert_eq!(o(o(x).a).a, 31);
        assert_eq!(t.l.finalized.len(), 1, "y lost its last reference but is old: it waits for a major");
        t.l.roots.clear();
        t.collect();
        assert_eq!(t.l.finalized.len(), 5);
        assert_eq!(t.gc.backend().fixed_pages(), 0);

        // a pinned survivor that refers to an object copied by the same minor is remembered
        let mut t = gen();
        for _ in 0..3000 { t.obj(1, 1, 0); }       // the next objects are on another page than `far`
        let far = t.gc.alloc(&mut t.l, || Obj { a: 77, b: 1, gc: GcHeader::new(), flags: 0, id: 9001, own: Some(Box::new(9001)) }).as_ptr() as usize;
        for _ in 0..3000 { t.obj(1, 1, 0); }
        let p = t.gc.alloc(&mut t.l, || Obj { a: far, b: 1, gc: GcHeader::new(), flags: 0, id: 9002, own: Some(Box::new(9002)) }).as_ptr() as usize;
        assert_ne!(p & !0xffff, far & !0xffff);
        t.l.ambiguous.push(p);
        t.minor();
        assert!(t.is_old(p) && !t.is_old(o(p).a));
        assert_ne!(o(p).a, far);
        assert_eq!(t.gc.backend().remembered(), 1);
        t.l.ambiguous.clear();
        t.minor();
        assert_eq!(o(o(p).a).a, 77, "kept through the remembered set");
    }

    #[test]
    fn gen_ambiguous_words_owned_by_an_old_object() {
        let mut t = gen();
        t.l.owners = true;
        let hi = t.old_obj(0, 0, STACK);
        let holder = t.l.roots[hi];
        let x = t.obj(21, 0, 0);
        o(holder).b = x;                    // a machine stack changes without a barrier
        t.minor();
        assert_eq!(o(holder).b, x, "an ambiguous word is never rewritten");
        assert_eq!((o(x).a, o(x).id), (21, 2));
        assert!(t.l.finalized.is_empty());
        assert_eq!(t.gc.backend().pinned_pages, 1);
    }

    #[test]
    fn gen_fixed_objects_are_old_and_remembered_at_birth() {
        let mut t = gen();
        let y = t.obj(3, 5, 0);
        let f = t.fixed(y, 0);
        t.l.roots.push(f);
        assert!(t.is_old(f));
        t.minor();
        assert_eq!(t.l.roots[0], f);
        assert_ne!(o(f).a, y);
        assert_eq!((o(o(f).a).a, o(o(f).a).b), (3, 5));
        let g = t.fixed(0, 0);              // unreachable: a major sweeps it
        t.minor();
        assert!(t.l.finalized.is_empty());
        t.collect();
        assert_eq!(t.l.finalized, vec![o(g).id]);
        assert_eq!(t.fixed(0, 0), g, "the freed slot is reused");
    }

    #[test]
    fn gen_pin_keeps_the_address() {
        let mut t = gen();
        let a = t.obj(5, 0, 0);
        let y = t.obj(7, 0, 0);
        o(a).a = y;
        t.gc.pin(NonNull::new(a as *mut Obj).unwrap());
        assert!(t.is_old(a));
        t.l.roots.push(a);
        t.minor();
        assert_eq!(t.l.roots[0], a);
        assert_eq!(o(o(a).a).a, 7);
        t.collect();
        assert_eq!(t.l.roots[0], a);
        assert_eq!(o(o(a).a).a, 7);
        // an old moving object
        let bi = t.old_obj(9, 9, 0);
        let b = t.l.roots[bi];
        t.gc.pin(NonNull::new(b as *mut Obj).unwrap());
        t.collect();
        assert_eq!(t.l.roots[bi], b);
        assert_eq!(o(b).a, 9);
    }

    // more remembered objects than the set holds: the minor walks the old space for the DIRTY ones
    #[test]
    fn gen_remembered_set_overflow() {
        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { young_bytes: 64 << 20, ..gcfg() }));
        let n = MAX_REMSET + 100;
        let mut head = 0;
        for _ in 0..n { head = t.obj(head, 1, 0); t.l.roots.clear(); t.l.roots.push(head); }
        t.collect();
        let mut p = t.l.roots[0];
        while p != 0 { let y = t.obj(1, 1, 0); t.store(p, true, y); p = o(p).a; }
        assert_eq!(t.gc.backend().remembered(), MAX_REMSET);
        t.minor();
        assert!(t.l.finalized.is_empty());
        let (mut p, mut k) = (t.l.roots[0], 0);
        while p != 0 { assert_eq!(o(o(p).b).a, 1); k += 1; p = o(p).a; }
        assert_eq!(k, n);
        // the next minors promote the young ones: nothing stays remembered
        for _ in 0..4 { t.minor(); }
        assert_eq!(t.gc.backend().remembered(), 0);
        assert!(t.l.finalized.is_empty());
    }

    #[test]
    fn gen_stress_runs_minors_and_majors() {
        let mut t = T::with(CopyGen::<Toy>::with_config(GenConfig { major_every: 5, ..gcfg() }));
        t.gc.set_stress(1);
        let mut head = 0;
        for i in 0..2000 {
            let prev = t.l.roots.first().copied().unwrap_or(0);
            head = t.obj(prev, 2 * i + 1, 0);
            t.l.roots.clear();
            t.l.roots.push(head);
        }
        assert_eq!(t.gc.ctl.collections(), 2000);
        assert_eq!((t.gc.backend().minors, t.gc.backend().majors), (1600, 400));
        assert_eq!(t.gc.ctl.minor_collections(), 1600);
        let (mut p, mut n) = (head, 0);
        while p != 0 { n += 1; p = o(p).a; }
        assert_eq!(n, 2000);
        assert!(t.l.finalized.is_empty());
    }

    #[test]
    fn gen_policy_young_size_major_threshold_adaptive_age() {
        // 256 KiB young, majors from 1 MiB promoted
        let c = GenConfig { young_bytes: 4 * 65536, major_threshold_min: 1 << 20, promote_age: 1, ..gcfg() };
        let mut t = T::with(CopyGen::<Toy>::with_config(c));
        let per_page = 65536 / OBJ;
        // garbage only: one minor per young size, nothing kept, no resize, no major
        for _ in 0..40 * per_page { t.obj(0, 0, 0); }
        assert_eq!((t.gc.backend().minors, t.gc.backend().majors), (9, 0), "the 10th is due at the next allocation");
        assert_eq!(t.gc.backend().young_bytes(), 4 * 65536);
        assert_eq!(t.gc.backend().promote_age(), 1);
        // everything kept.  The minor at 4 pages keeps them all: the young space doubles while kept > young / 4
        // (to 16 pages) and the age drops to 0 (s > 0.6).  The minors at 16 and 32 pages promote everything; with
        // 32 pages promoted (past the 1 MiB threshold) the collection at 48 pages is a major, the one at 64 a minor.
        let mut head = 0;
        for _ in 0..80 * per_page { head = t.obj(head, 1, 0); t.l.roots.clear(); t.l.roots.push(head); }
        let b = t.gc.backend();
        assert_eq!(b.young_bytes(), 16 * 65536);
        assert_eq!(b.promote_age(), 0);
        assert_eq!((b.minors, b.majors), (14, 1));
        assert_eq!(b.promoted as usize, 48 * per_page);
        assert_eq!(b.threshold(), 2 * 48 * per_page * OBJ, "2 x what the major kept");
        let live = t.ids().len();
        assert_eq!(live, 80 * per_page);
        // garbage again: the age returns to the configured one (s < 0.4) and the young space halves after
        // each 8 minors that keep less than young / 16, down to its initial size
        let before = t.gc.backend().young_bytes();
        for _ in 0..40 * before / OBJ { t.obj(0, 0, 0); }
        assert_eq!(t.gc.backend().promote_age(), 1);
        assert!(t.gc.backend().young_bytes() < before, "{} {before}", t.gc.backend().young_bytes());
        // GC.disable: no collection; external memory asks for a major
        let n = t.gc.ctl.collections();
        t.gc.set_disabled(true);
        for _ in 0..20 * per_page { t.obj(0, 0, 0); }
        assert_eq!(t.gc.ctl.collections(), n);
        t.gc.set_disabled(false);
        let majors = t.gc.backend().majors;
        t.gc.account_external(t.gc.backend().threshold() + 1);
        t.obj(0, 0, 0);
        assert_eq!(t.gc.backend().majors, majors + 1);
        assert_eq!(t.ids().len(), live + 1);
    }

    // the random script with stores (through the barrier, or raw) and minors: the same survivors and dead as marksweep
    fn script_gen<B: GcBackend<Toy>>(mut t: T<B>, barrier: bool) -> (Vec<u64>, Vec<u64>) {
        let mut rng = 20261127u64;
        let mut next = || { rng ^= rng << 13; rng ^= rng >> 7; rng ^= rng << 17; rng };
        for _ in 0..60_000 {
            let n = t.l.roots.len();
            let ia = if n > 0 && next() % 3 != 0 { Some(next() as usize % n) } else { None };
            let ib = if n > 0 && next() % 3 == 0 { Some(next() as usize % n) } else { None };
            let (a, b) = (ia.map_or(0, |i| t.l.roots[i]), ib.map_or(1, |i| t.l.roots[i]));
            let v = if next() % 40 == 0 { t.fixed(a, b) } else { t.obj(a, b, 0) };
            if next() % 4 == 0 { t.l.roots.push(v); }
            // a store into a random (often old) object: a reference to another root, or an immediate
            let n = t.l.roots.len();
            if n > 1 && next() % 2 == 0 {
                let (h, to, fb) = (t.l.roots[next() as usize % n], if next() % 5 == 0 { 1 } else { t.l.roots[next() as usize % n] }, next() % 2 == 0);
                if barrier { t.store(h, fb, to); } else if fb { o(h).b = to; } else { o(h).a = to; }
            }
            if t.l.roots.len() > 64 { let i = next() as usize % 64; t.l.roots.swap_remove(i); }
            match next() % 2048 { 0 => t.collect(), 1..=40 => t.minor(), _ => {} }
        }
        t.collect();
        let live = t.ids();
        let mut fin = std::mem::take(&mut t.l.finalized);
        fin.sort();
        (live, fin)
    }

    #[test]
    fn gen_agrees_with_marksweep_with_stores() {
        let ms = script_gen(T::with(MarkSweep::<Toy>::new()), true);
        assert!(!ms.0.is_empty() && !ms.1.is_empty());
        let small = GenConfig { young_bytes: 2 * 65536, major_threshold_min: 1 << 20, ..gcfg() };
        let g = script_gen(gen(), true);
        assert_eq!((&ms.0, &ms.1), (&g.0, &g.1), "copy_gen");
        // small young space and threshold: automatic minors, promotions and majors in between
        let t = T::with(CopyGen::<Toy>::with_config(small));
        let g = script_gen(t, true);
        assert_eq!((&ms.0, &ms.1), (&g.0, &g.1), "copy_gen, small young");
        // CHECK: PURGE and VERIFY_WB before every minor
        let t = T::with(CopyGen::<Toy, true>::with_config(GenConfig { purge: true, verify_wb: true, ..small }));
        let g = script_gen(t, true);
        assert_eq!((&ms.0, &ms.1), (&g.0, &g.1), "copy_gen CHECK");
        // the stand-in: no barrier at all, every old object a root of each minor
        let t = T::with(CopyGen::<Toy>::with_config(GenConfig { remember_all: true, ..small }));
        let g = script_gen(t, false);
        assert_eq!((&ms.0, &ms.1), (&g.0, &g.1), "copy_gen remember_all, raw stores");
        // and the precise remembered set gives what "everything old is a root" gives with the same barriered stores
        let t = T::with(CopyGen::<Toy>::with_config(GenConfig { remember_all: true, promote_age: 0, major_every: 7, ..small }));
        let g = script_gen(t, true);
        assert_eq!((&ms.0, &ms.1), (&g.0, &g.1), "copy_gen remember_all, age 0, major every 7th");
    }

    #[test]
    fn gen_each_object_and_stats() {
        let mut t = gen();
        let oi = t.old_obj(0, 0, 0);
        let y = t.obj(0, 0, 0);
        let f = t.fixed(y, 0);
        t.l.roots.push(f);
        t.obj(0, 0, 0);
        assert_eq!(t.ids(), vec![1, 2, 3, 4]);
        t.minor();
        assert_eq!(t.ids(), vec![1, 2, 3]);
        let s = t.gc.stats();
        assert_eq!((s.allocated, s.freed), (4, 1));
        assert_eq!(s.slots - s.free, 3, "{s:?}");
        t.l.roots.remove(oi);
        t.collect();
        assert_eq!(t.ids(), vec![2, 3]);
        assert_eq!(t.gc.backend_name(), "copy_gen");
    }

    // PURGE under copy_gen: a stale reference to a young object a minor moved faults
    #[test]
    fn gen_purge_faults_on_a_stale_young_reference() {
        if std::env::var_os("ASTRUST_GC_TEST_GEN_PURGE_CHILD").is_some() {
            let mut t = gen_check();
            let a = t.obj(41, 0, 0);
            t.l.roots.push(a);
            t.minor();
            assert_eq!(o(t.l.roots[0]).a, 41);
            eprintln!("child: reading the stale address");
            std::process::exit(if std::hint::black_box(o(a)).a == 41 { 3 } else { 4 });
        }
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::gen_purge_faults_on_a_stale_young_reference", "--nocapture", "--test-threads=1"])
            .env("ASTRUST_GC_TEST_GEN_PURGE_CHILD", "1").output().unwrap();
        use std::os::unix::process::ExitStatusExt;
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains("child: reading the stale address"), "{err}");
        assert_eq!(out.status.signal(), Some(11), "status {:?}\n{err}", out.status);
    }
}
