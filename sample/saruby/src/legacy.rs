// VM-state helpers without a payload (recursion guard) and boot-time class setup (docs/safe_heap.md).
use crate::heap::obj_set_klass;
#[allow(unused_imports)]
use crate::heap::no_legacy_body::*;   // no object accessor (docs/safe_heap.md)
use crate::args::Rooted;
use crate::value::*;
use crate::vm::Ctx;

/// Recursion guard of inspect / hash / == (VM state only, no payload).  The entries are Values the
/// collector visits (vm::visit_roots), so a moving collection rewrites them.
/// Past DEEP entries a set keyed by the raw Values makes the membership test O(1) (CRuby's rb_exec_recursive
/// uses a Hash); a collection moves objects, so it marks the set stale and the next enter rebuilds it from `list`.
pub struct RecGuard { pub list: Vec<(Value, Value, crate::value::Sym)>, set: std::collections::HashSet<(u64, u64, crate::value::Sym)>, synced: bool }
const DEEP: usize = 64;
impl RecGuard {
    pub fn new() -> RecGuard { RecGuard { list: vec![], set: Default::default(), synced: false } }
    /// A collection may have moved the entries.
    pub fn moved(&mut self) { self.synced = false; }
    fn key(a: Value, b: Value, t: crate::value::Sym) -> (u64, u64, crate::value::Sym) { (a.raw() as u64, b.raw() as u64, t) }
    #[inline(always)]
    fn enter(&mut self, a: Value, b: Value, t: crate::value::Sym) -> bool {
        if self.list.len() < DEEP {
            if self.list.iter().any(|&(x, y, u)| x == a && y == b && u == t) { return false; }
        } else {
            if !self.synced { self.set.clear(); for &(x, y, u) in &self.list { self.set.insert(Self::key(x, y, u)); } self.synced = true; }
            if !self.set.insert(Self::key(a, b, t)) { return false; }
        }
        self.list.push((a, b, t));
        true
    }
    #[inline(always)]
    fn leave(&mut self, a: Value, b: Value, t: crate::value::Sym) {
        // the innermost guard is the one leaving (properly nested enter / leave): no search, no shift
        if self.list.last().is_some_and(|&(x, y, u)| x == a && y == b && u == t) { self.list.pop(); }
        else if let Some(p) = self.list.iter().rposition(|&(x, y, u)| x == a && y == b && u == t) { self.list.remove(p); }
        else { return; }
        // `synced` implies a list of DEEP or more entries (the small path inserts nothing into the set)
        if self.synced { self.set.remove(&Self::key(a, b, t)); if self.list.len() < DEEP { self.synced = false; } }
    }
}
#[inline]
pub fn recursion_enter(v: Value, tag: crate::value::Sym) -> bool { crate::vm::vm().recursive_guard.borrow_mut().enter(v, UNDEF, tag) }
/// rb_exec_recursive_paired's guard: the pair (a, b) under `tag`.
#[inline]
pub fn recursion_enter_paired(a: Value, b: Value, tag: crate::value::Sym) -> bool { crate::vm::vm().recursive_guard.borrow_mut().enter(a, b, tag) }
#[inline]
pub fn recursion_leave_paired(a: Value, b: Value, tag: crate::value::Sym) { crate::vm::vm().recursive_guard.borrow_mut().leave(a, b, tag) }
/// No recursion guard is active.
pub fn recursion_idle() -> bool { crate::vm::vm().recursive_guard.borrow().list.is_empty() }
#[inline]
pub fn recursion_leave(v: Value, tag: crate::value::Sym) { crate::vm::vm().recursive_guard.borrow_mut().leave(v, UNDEF, tag) }

// ---- boot-time class setup for builtins/boot.rs ----
/// `m` becomes the metaclass of `k`.
pub fn boot_metaclass(c: &mut Ctx, k: Value, m: Value) {
    let d = c.class_mut(m);
    d.is_singleton = true; d.attached = k;
    obj_set_klass(k, m);
}
pub fn boot_subclass(c: &mut Ctx, sup: Value, k: Value) { c.class_mut(sup).subclasses.push(k); }
/// Constants `names` of `owner` autoload the native `feature`.
pub fn boot_autoload(c: &mut Ctx, owner: crate::args::Fixed, names: &[&str], feature: &str) {
    let path = c.str_new_frozen(feature.as_bytes());
    c.class_mut(owner.v(c)).autoload.reserve(names.len());
    for n in names { c.class_mut(owner.v(c)).autoload.insert(crate::symbol::intern(n.as_bytes()), path); }
}
