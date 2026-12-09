// An identity table keyed by object address that stays right when objects move (docs/gc_moving.md 5).
#![forbid(unsafe_code)]
use crate::astrust_gc::GcBackend;
use crate::fxhash::HashMap;
use crate::slots::Slot;
use crate::value::Value;
use crate::vm::Ctx;

const MOVING: bool = <crate::gc::Backend as GcBackend<crate::gc::Saruby>>::MOVING;

/// The keys also sit in a Ruby Array in a parked slot (the collector rewrites it); after a collection
/// of a moving backend the address map is rebuilt from it.  A non-moving backend never rebuilds.
pub struct AddrTable<'s, T: Copy> { map: HashMap<u64, usize>, keys: &'s Slot, vals: Vec<T>, epoch: usize }

impl<'s, T: Copy> AddrTable<'s, T> {
    /// `keys`: a parked slot; it gets a new Array.
    pub fn new(c: &mut Ctx, keys: &'s Slot) -> Self {
        let a = c.ary_new();
        keys.set(a);
        AddrTable { map: HashMap::default(), keys, vals: vec![], epoch: crate::gc::collections() }
    }
    #[inline]
    fn fresh(&mut self, c: &Ctx) {
        if !MOVING || crate::gc::collections() == self.epoch { return; }
        let k = self.keys.get();
        self.map.clear();
        for i in 0..c.ary_len(k) { self.map.insert(c.ary_get(k, i).raw(), i); }
        self.epoch = crate::gc::collections();
    }
    pub fn get(&mut self, c: &Ctx, v: Value) -> Option<T> {
        self.fresh(c);
        self.map.get(&v.raw()).map(|&i| self.vals[i])
    }
    /// Set v's value; true if v is new.
    pub fn insert(&mut self, c: &mut Ctx, v: Value, t: T) -> bool {
        self.fresh(c);
        if let Some(&i) = self.map.get(&v.raw()) { self.vals[i] = t; return false; }
        c.ary_push(self.keys.get(), v);
        // key from the parked Array's last element, not the local v (or keys): right even if the push collected
        self.fresh(c);
        let k = self.keys.get();
        self.map.insert(c.ary_get(k, c.ary_len(k) - 1).raw(), self.vals.len());
        self.vals.push(t);
        true
    }
}
