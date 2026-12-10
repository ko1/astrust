// Hash: insertion-ordered entries + open-addressing index (built once the hash grows).
// On the context-borrowing heap accessors (heap.rs, docs/safe_heap.md).  Methods are in builtins/hash_methods.rs.
#![forbid(unsafe_code)]

#[allow(unused_imports)]
use crate::heap::no_legacy::*;   // the old accessors cannot be named here
#[allow(unused_imports)]
use crate::heap::no_legacy_hn::*;
use crate::array::*;
use crate::args::Rooted;
use crate::slots::Slot;
use crate::symbol::s;
use crate::value::*;
use crate::vm::*;

const SMALL: usize = 8;
const EMPTY: u32 = u32::MAX;

// keys whose eql? is identity (and whose hash is mix(raw)): small tables are scanned by key alone
#[inline(always)]
fn imm_key(k: Value) -> bool { k.is_fixnum() || (k.is_special() && k != UNDEF) }

fn mix(h: u64) -> u64 { crate::astrust::hash_u64(h) }
// an object's from its id, which a move keeps (CRuby's rb_objid_hash)
fn identity_hash(k: Value) -> u64 { if k.is_heap() { mix(crate::vm::object_id(k)) } else { mix(k.raw()) } }

/// What one scan of the table under a shared borrow ends with.
enum Probe { Found(usize), Miss, Ask(usize, Value) }

impl RHash {
    pub const EMPTY: RHash = RHash { entries: Vec::new(), index: Vec::new(), live: 0, default: NIL, default_proc: NIL, identity: false, iter_lev: 0, first: 0 };
    #[inline]
    pub fn with_capacity(n: usize) -> RHash {
        RHash { entries: Vec::with_capacity(n), index: Vec::new(), live: 0, default: NIL, default_proc: NIL, identity: false, iter_lev: 0, first: 0 }
    }
    pub fn pairs(&self) -> Vec<(Value, Value)> { self.entries.iter().filter(|e| e.key != UNDEF).map(|e| (e.key, e.val)).collect() }
    pub fn clear(&mut self) { self.entries.clear(); self.index.clear(); self.live = 0; self.first = 0; }
    /// A compacted copy: same entries, defaults and identity flag, not being iterated.
    pub fn dup(&self) -> RHash {
        let mut d = RHash { entries: self.entries.iter().filter(|e| e.key != UNDEF).copied().collect(), index: vec![], live: self.live,
                            default: self.default, default_proc: self.default_proc, identity: self.identity, iter_lev: 0, first: 0 };
        d.rebuild_index();
        d
    }
    pub fn rebuild_index(&mut self) {
        // compact deleted entries first when many; never under an iteration, which walks the slots by number
        if self.entries.len() > self.live * 2 + 8 && self.iter_lev == 0 {
            self.entries.retain(|e| e.key != UNDEF);
            self.first = 0;
        }
        if self.entries.len() <= SMALL { self.index.clear(); return; }
        let mut cap = 16;
        while cap < self.entries.len() * 2 { cap <<= 1; }
        self.index.clear();
        self.index.resize(cap, EMPTY);
        let mask = cap - 1;
        for (i, e) in self.entries.iter().enumerate() {
            if e.key == UNDEF { continue; }
            let mut p = (e.hash as usize) & mask;
            while self.index[p] != EMPTY { p = (p + 1) & mask; }
            self.index[p] = i as u32;
        }
    }
    /// Scan on from step `*st` for hash code `hc`: the slot holding `k` itself, or the next one whose key needs `eql?`.
    #[inline]
    fn probe(&self, k: Value, hc: u64, st: &mut usize) -> Probe {
        if self.index.is_empty() {
            while let Some(e) = self.entries.get(*st) {
                let i = *st;
                *st += 1;
                if e.key == UNDEF || e.hash != hc { continue; }
                if e.key == k { return Probe::Found(i); }
                if !self.identity { return Probe::Ask(i, e.key); }
            }
            return Probe::Miss;
        }
        let mask = self.index.len() - 1;
        loop {
            let ix = self.index[(hc as usize).wrapping_add(*st) & mask];
            if ix == EMPTY { return Probe::Miss; }
            *st += 1;
            let e = &self.entries[ix as usize];
            if e.key == UNDEF || e.hash != hc { continue; }
            if e.key == k { return Probe::Found(ix as usize); }
            if !self.identity { return Probe::Ask(ix as usize, e.key); }
        }
    }
    /// Slot of an immediate key: it is its own hash and `eql?` is identity, so no Ruby code runs.
    #[inline]
    fn find_imm(&self, k: Value) -> Option<usize> {
        if self.index.is_empty() { return self.entries.iter().position(|e| e.key == k); }
        let mask = self.index.len() - 1;
        let mut p = (mix(k.raw()) as usize) & mask;
        loop {
            let ix = self.index[p];
            if ix == EMPTY { return None; }
            if self.entries[ix as usize].key == k { return Some(ix as usize); }
            p = (p + 1) & mask;
        }
    }
    /// Value of an immediate key.
    #[inline]
    fn get_imm(&self, k: Value) -> Option<Value> {
        if self.index.is_empty() { return self.entries.iter().find(|e| e.key == k).map(|e| e.val); }
        self.find_imm(k).map(|i| self.entries[i].val)
    }
    /// Append a key known to be absent; the new number of slots.
    fn insert_new(&mut self, k: Value, v: Value, hc: u64) -> usize {
        crate::gc::live(k, "RHash::insert_new: the key"); crate::gc::live(v, "RHash::insert_new: the value");
        self.entries.push(HEntry { key: k, val: v, hash: hc });
        self.live += 1;
        if self.entries.len() > SMALL {
            if self.index.is_empty() || self.entries.len() * 2 > self.index.len() { self.rebuild_index(); }
            else {
                let mask = self.index.len() - 1;
                let mut p = (hc as usize) & mask;
                while self.index[p] != EMPTY { p = (p + 1) & mask; }
                self.index[p] = (self.entries.len() - 1) as u32;
            }
        }
        self.entries.len()
    }
    /// Delete the live entries `keep` refuses, in place: no Ruby code, no allocation (gc::sweep_weak).
    pub fn prune(&mut self, mut keep: impl FnMut(&mut HEntry) -> bool) {
        let mut i = self.first;
        while i < self.entries.len() {
            if self.entries[i].key != UNDEF && !keep(&mut self.entries[i]) { self.remove_slot(i); }
            i += 1;
        }
    }
    /// Empty slot i (a live one).
    fn remove_slot(&mut self, i: usize) -> Value {
        let v = self.entries[i].val;
        self.entries[i].key = UNDEF;
        self.entries[i].val = NIL;
        self.live -= 1;
        if self.live == 0 { self.clear(); }
        else if i == self.first { while self.entries[self.first].key == UNDEF { self.first += 1; } }
        v
    }
}

/// Each live (key, value) of Hash `h` by entry index, `h` parked and each pair re-read after `f` (a GC
/// point): a Vec snapshot of the pairs is no root (docs/gc_moving.md 2.4).  Entries `f` adds are visited too.
pub fn hash_each(c: &mut Ctx, h: Value, mut f: impl FnMut(&mut Ctx, Value, Value) -> Result<(), Esc>) -> Result<(), Esc> {
    c.park(1, |c, q| {
        q.set(0, h);
        let mut i = 0;
        while let Some((k, v)) = c.hash_entry_at(q.get(0), i) {
            i += 1;
            if k == UNDEF { continue; }
            f(c, k, v)?;
        }
        Ok(())
    })
}

impl Ctx {
    pub fn hash_new(&mut self) -> Value { self.hash_new_capa(0) }
    pub fn hash_new_capa(&mut self, n: usize) -> Value {
        let k = self.vm().c_hash.get();
        // filled in the Box: built on the stack, it was copied with 64-byte loads that wait for its stores
        let mut h = Box::new(RHash::EMPTY);
        h.entries = Vec::with_capacity(n);
        self.alloc(k, Body::Hash(h))
    }
    pub fn hash_len(&self, h: Value) -> usize { self.hash(h).live }
    /// Number of slots, deleted ones included: the bound of an iteration by slot number.
    pub fn hash_slots(&self, h: Value) -> usize { self.hash(h).entries.len() }
    /// The first slot that may be live: iterations start here.
    pub fn hash_first_slot(&self, h: Value) -> usize { self.hash(h).first }
    /// Slot i (key UNDEF when deleted), for index-based iteration robust to mutation.
    pub fn hash_entry_at(&self, h: Value, i: usize) -> Option<(Value, Value)> { self.hash(h).entries.get(i).map(|e| (e.key, e.val)) }
    pub fn hash_pairs(&self, h: Value) -> Vec<(Value, Value)> { self.hash(h).pairs() }
    pub fn hash_clear(&mut self, h: Value) { self.hash_mut(h).clear(); }
    pub fn hash_dup(&mut self, h: Value) -> Value {
        let d = self.hash(h).dup();
        self.alloc(obj_klass(h), Body::Hash(Box::new(d)))
    }
    /// Delete the entry in slot i (found by iteration, so stale-hash keys go too).
    pub fn hash_delete_slot(&mut self, h: Value, i: usize) {
        let r = self.hash_mut(h);
        if i < r.entries.len() && r.entries[i].key != UNDEF { r.remove_slot(i); }
    }
    // CRuby's iter_lev: while a hash is iterated, adding a key or rehashing raises
    pub fn hash_iter_enter(&mut self, h: Value) { self.hash_mut(h).iter_lev += 1; }
    pub fn hash_iter_leave(&mut self, h: Value) { let r = self.hash_mut(h); r.iter_lev = r.iter_lev.saturating_sub(1); }
    #[inline]
    pub fn hash_iterating(&self, h: Value) -> bool { self.hash(h).iter_lev != 0 }
}

fn big_hash(c: &Ctx, v: Value) -> u64 { crate::astrust::hash_str(&c.big(v).to_string_radix(16)) }

/// Ruby `hash` of a key.
pub fn key_hash(c: &mut Ctx, k: Value) -> Result<u64, Esc> {
    match hash_of(c, k)? { Hv::Raw(h) => Ok(h), Hv::Ruby(r) => Ok(mix(r)) }
}
/// rb_hash: the value `k.hash` answers, as the bits an Integer#hash / Array#hash result has.
pub fn ruby_hash(c: &mut Ctx, k: Value) -> Result<u64, Esc> {
    match hash_of(c, k)? { Hv::Raw(h) => Ok(h >> 2), Hv::Ruby(r) => Ok(r) }
}
/// A table hash computed here (whose #hash is it >> 2), or what a Ruby #hash returned.
enum Hv { Raw(u64), Ruby(u64) }
/// hash_of where no Ruby code runs (an immediate, String, Float, Bignum, Kernel#hash); None: it has to call.
#[inline]
fn hash_of_quick(c: &Ctx, k: Value) -> Option<u64> {
    if k.is_fixnum() || k.is_sym() || !k.is_heap() {
        if k.is_flonum() { let f = k.flonum_val(); return Some(mix(if f == 0.0 { 0 } else { f.to_bits() })); }
        return Some(mix(k.raw()));
    }
    if is_string(k) { return Some(c.str_hash(k)); }
    if is_float(k) { let f = float_val(k); return Some(mix(if f == 0.0 { 0 } else { f.to_bits() })); }
    if is_bignum(k) { return Some(big_hash(c, k)); }
    if kernel_hash(c, k) { return Some(identity_hash(k)); }
    None
}
fn hash_of(c: &mut Ctx, k: Value) -> Result<Hv, Esc> {
    if let Some(h) = hash_of_quick(c, k) { return Ok(Hv::Raw(h)); }
    hash_of_obj(c, k)
}
fn kernel_hash(c: &Ctx, k: Value) -> bool { matches!(c.method_entry(class_of(k), s::hash), Some(me) if std::ptr::eq(me, c.vm().ids.kernel_hash.get())) }
/// hash_of for other objects (#hash), out of line: its frame stays off the String / immediate path.
#[inline(never)]
fn hash_of_obj(c: &mut Ctx, k: Value) -> Result<Hv, Esc> {
    // rb_hash is rb_exec_recursive_outer: a recursion met anywhere inside makes the outermost rb_hash answer 0
    crate::args::rooted(c, k, |c, r| {
        if !crate::builtins::kernel::rec_enter(c, r.v(c), s::hash)? { HASH_RECURSED.with(|x| x.set(true)); return Ok(Hv::Ruby(0)); }
        let d = HASH_DEPTH.with(|x| { let d = x.get(); x.set(d + 1); d });
        let res = hash_of_obj_inner(c, r.v(c));
        HASH_DEPTH.with(|x| x.set(d));
        crate::builtins::kernel::rec_leave(c, r.v(c), s::hash);
        if d == 0 && HASH_RECURSED.with(|x| x.replace(false)) { return res.map(|_| Hv::Ruby(0)); }
        res
    })
}
fn hash_of_obj_inner(c: &mut Ctx, k: Value) -> Result<Hv, Esc> {
    let array = matches!(c.method_entry(class_of(k), s::hash), Some(me) if matches!(me.kind, MKind::Cfunc(f, _) if f as *const () as usize == crate::builtins::array_methods::a_hash as *const () as usize));
    if is_array(k) && array { return Ok(Hv::Raw(crate::args::rooted(c, k, |c, r| ary_hash_r(c, r))?)); }
    let r = funcall(c, k, s::hash, &[], std::ptr::null())?;
    if r.is_fixnum() { return Ok(Hv::Ruby(r.as_fix() as u64)); }
    if is_bignum(r) { return Ok(Hv::Raw(big_hash(c, r))); }
    if r.is_heap() && !is_float(r) && respond_to(c, r, s::to_int, true) {
        let i = funcall(c, r, s::to_int, &[], std::ptr::null())?;
        if i.is_fixnum() { return Ok(Hv::Ruby(i.as_fix() as u64)); }
        if is_bignum(i) { return Ok(Hv::Raw(big_hash(c, i))); }
    }
    type_err(c, format!("no implicit conversion of {} into Integer", crate::builtins::kernel::class_name_for_err(c, r)))
}
/// Array#hash over the elements' #hash values; a recursion inside is cut by the element's rb_hash (hash_of_obj).
pub fn ary_hash(c: &mut Ctx, k: Value) -> Result<u64, Esc> { crate::args::rooted(c, k, |c, r| ary_hash_r(c, r)) }
pub fn ary_hash_r(c: &mut Ctx, k: impl Rooted) -> Result<u64, Esc> {
    let n = c.ary_len(k.v(c));
    let start: u64 = 0x345678 ^ n as u64;
    let mut h = start;
    let mut i = 0;
    while i < c.ary_len(k.v(c)) { let x = c.ary_get(k.v(c), i); h = crate::astrust::hash_merge(h, ruby_hash(c, x)?); i += 1; }
    Ok(h)
}
thread_local! {
    static HASH_DEPTH: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    static HASH_RECURSED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
/// rb_exec_recursive_outer for #hash of `v`: a recursion met anywhere inside makes the outermost
/// call answer `rec`, so equal recursive structures hash alike.
pub fn hash_outer(c: &mut Ctx, v: Value, rec: u64, f: impl FnOnce(&mut Ctx) -> Result<u64, Esc>) -> Result<u64, Esc> {
    crate::args::rooted(c, v, |c, r| hash_outer_r(c, r, rec, f))
}
pub fn hash_outer_r(c: &mut Ctx, v: impl Rooted, rec: u64, f: impl FnOnce(&mut Ctx) -> Result<u64, Esc>) -> Result<u64, Esc> {
    if !crate::builtins::kernel::rec_enter(c, v.v(c), s::hash)? { HASH_RECURSED.with(|r| r.set(true)); return Ok(rec); }
    let d = HASH_DEPTH.with(|x| { let d = x.get(); x.set(d + 1); d });
    let r = f(c);
    HASH_DEPTH.with(|x| x.set(d));
    crate::builtins::kernel::rec_leave(c, v.v(c), s::hash);
    if d == 0 && HASH_RECURSED.with(|x| x.replace(false)) { return r.map(|_| rec); }
    r
}

/// key_eql where no Ruby code runs; None: it has to call #eql?.
#[inline]
fn key_eql_quick(c: &Ctx, a: Value, b: Value) -> Option<bool> {
    if a == b { return Some(true); }
    if !a.is_heap() {
        if a.is_flonum() && is_float(b) { return Some(a.flonum_val() == float_val(b)); }
        return Some(false);
    }
    if is_string(a) { return Some(is_string(b) && c.str_eq(a, b)); }
    if is_float(a) { return Some(is_float(b) && float_val(a) == float_val(b)); }
    if is_bignum(a) && b.is_heap() { return Some(is_bignum(b) && c.big(a) == c.big(b)); }
    None
}
/// Ruby `eql?`.
pub fn key_eql(c: &mut Ctx, a: Value, b: Value) -> Result<bool, Esc> {
    if let Some(r) = key_eql_quick(c, a, b) { return Ok(r); }
    let r = funcall(c, a, s::eql_p, &[b], std::ptr::null())?;
    Ok(r.truthy())
}

/// The table hash of a non-immediate key where no Ruby code runs; None: #hash has to be called.
#[inline]
fn table_hash_quick(c: &Ctx, hv: Value, k: Value) -> Option<u64> {
    if c.hash(hv).identity { Some(identity_hash(k)) } else { hash_of_quick(c, k) }
}
/// Lookup of key k with hash code hc where no Ruby code runs; None: a key's #eql? has to be called.
#[inline]
fn lookup_quick(c: &Ctx, hv: Value, k: Value, hc: u64) -> Option<Option<usize>> {
    let h = c.hash(hv);
    let mut st = 0;
    loop {
        match h.probe(k, hc, &mut st) {
            Probe::Found(i) => return Some(Some(i)),
            Probe::Miss => return Some(None),
            Probe::Ask(i, key) => if key_eql_quick(c, k, key)? { return Some(Some(i)) },
        }
    }
}
/// Entry index of key k where no Ruby code runs; None: it has to call (hash_lookup_r).
#[inline]
fn lookup_nogc(c: &Ctx, hv: Value, k: Value) -> Option<Option<usize>> {
    if imm_key(k) { return Some(c.hash(hv).find_imm(k)); }
    lookup_quick(c, hv, k, table_hash_quick(c, hv, k)?)
}
/// `f` with `a` and `b` in slots.
#[inline]
fn root2<R>(c: &mut Ctx, a: Value, b: Value, f: impl FnOnce(&mut Ctx, &Slot, &Slot) -> Result<R, Esc>) -> Result<R, Esc> {
    c.park(2, |c, q| { q.set(0, a); q.set(1, b); f(c, q.slot(0), q.slot(1)) })
}
#[inline]
fn root3<R>(c: &mut Ctx, a: Value, b: Value, d: Value, f: impl FnOnce(&mut Ctx, &Slot, &Slot, &Slot) -> Result<R, Esc>) -> Result<R, Esc> {
    c.park(3, |c, q| { q.set(0, a); q.set(1, b); q.set(2, d); f(c, q.slot(0), q.slot(1), q.slot(2)) })
}

/// Entry index of key k.
pub fn hash_lookup(c: &mut Ctx, hv: Value, k: Value) -> Result<Option<usize>, Esc> {
    if let Some(r) = lookup_nogc(c, hv, k) { return Ok(r); }
    root2(c, hv, k, |c, h, k| hash_lookup_r(c, h, k))
}
/// hash_lookup on roots: a key's #hash / #eql? may collect.
pub fn hash_lookup_r(c: &mut Ctx, hv: impl Rooted, k: impl Rooted) -> Result<Option<usize>, Esc> {
    if imm_key(k.v(c)) { return Ok(c.hash(hv.v(c)).find_imm(k.v(c))); }
    let hc = if c.hash(hv.v(c)).identity { identity_hash(k.v(c)) } else { key_hash(c, k.v(c))? };
    lookup_with_hash(c, hv, k, hc)
}

fn lookup_with_hash(c: &mut Ctx, hv: impl Rooted, k: impl Rooted, hc: u64) -> Result<Option<usize>, Esc> {
    if let Some(r) = lookup_quick(c, hv.v(c), k.v(c), hc) { return Ok(r); }
    // the key asked parked: a move changes its address, not its identity
    c.park(1, |c, q| {
        let mut st = 0;
        loop {
            // one borrow up to the next key that has to be asked; `eql?` is Ruby code and may change the table
            let h = c.hash(hv.v(c));
            let (i, key) = match h.probe(k.v(c), hc, &mut st) { Probe::Found(i) => return Ok(Some(i)), Probe::Miss => return Ok(None), Probe::Ask(i, key) => (i, key) };
            let shape = (h.entries.len(), h.index.len());
            q.set(0, key);
            let eq = key_eql(c, k.v(c), key)?;
            let h = c.hash(hv.v(c));
            let moved = (h.entries.len(), h.index.len()) != shape || h.entries[i].key != q.get(0);
            if moved { st = 0; } else if eq { return Ok(Some(i)); }
        }
    })
}

pub fn hash_get_opt(c: &mut Ctx, h: Value, k: Value) -> Result<Option<Value>, Esc> {
    if let Some(r) = lookup_nogc(c, h, k) { return Ok(r.map(|i| c.hash(h).entries[i].val)); }
    root2(c, h, k, |c, h, k| hash_get_opt_r(c, h, k))
}
pub fn hash_get_opt_r(c: &mut Ctx, h: impl Rooted, k: impl Rooted) -> Result<Option<Value>, Esc> {
    Ok(hash_lookup_r(c, h, k)?.map(|i| c.hash(h.v(c)).entries[i].val))
}

/// rb_hash_default_value: a redefined #default is called, the builtin one is read here.
pub fn hash_default_value(c: &mut Ctx, h: Value, k: Value) -> RV {
    if (obj_klass(h) != c.vm().c_hash.get() || crate::rt::redef(crate::rt::R_HASH_DEFAULT)) && default_redefined(c, h) {
        return funcall(c, h, s::default, &[k], std::ptr::null());
    }
    let r = c.hash(h);
    let (p, d) = (r.default_proc, r.default);
    if p != NIL { return call_proc(c, p, &[h, k], std::ptr::null()); }
    Ok(d)
}

#[cold]
fn default_redefined(c: &Ctx, h: Value) -> bool {
    !matches!(c.method_entry(class_of(h), s::default), Some(me) if matches!(me.kind, MKind::Cfunc(f, _) if f as *const () as usize == crate::builtins::hash_methods::h_default as *const () as usize))
}

pub fn hash_aref(c: &mut Ctx, h: Value, k: Value) -> RV { hash_aref_at(c, h, k, ()) }

/// Hash#[]: `line` is stored before Ruby code can run (a key's hash / eql?, the default proc).
#[inline]
pub fn hash_aref_at(c: &mut Ctx, h: Value, k: Value, line: impl AtLine) -> RV {
    if imm_key(k) { if let Some(v) = c.hash(h).get_imm(k) { return Ok(v); } }
    line.at(c);
    hash_aref_rest(c, h, k)
}
fn hash_aref_rest(c: &mut Ctx, h: Value, k: Value) -> RV {
    // ar_lookup: an empty small table answers without the key's #hash
    let r = c.hash(h);
    let found = if imm_key(k) || r.live == 0 && r.index.is_empty() { None } else {
        match lookup_nogc(c, h, k) { Some(f) => f, None => return root2(c, h, k, |c, h, k| hash_aref_r(c, h, k)) }
    };
    match found {
        Some(i) => Ok(c.hash(h).entries[i].val),
        None => hash_default_value(c, h, k),
    }
}
/// hash_aref_rest where the key's #hash / #eql? run.
#[cold]
#[inline(never)]
fn hash_aref_r(c: &mut Ctx, h: &Slot, k: &Slot) -> RV {
    match hash_lookup_r(c, h, k)? {
        Some(i) => Ok(c.hash(h.get()).entries[i].val),
        None => hash_default_value(c, h.get(), k.get()),
    }
}

#[inline]
pub fn hash_aset(c: &mut Ctx, h: Value, k: Value, v: Value) -> Result<(), Esc> { hash_aset_at(c, h, k, v, ()).map(|_| ()) }

/// Hash#[]=, answering v (read again where something collected): `line` is stored before it raises or Ruby
/// code can run; an immediate key needs neither.
#[inline]
pub fn hash_aset_at(c: &mut Ctx, h: Value, k: Value, v: Value, line: impl AtLine) -> RV {
    if imm_key(k) && obj_flags(h) & FL_FROZEN == 0 && set_imm(c, h, k, v) { return Ok(v); }
    line.at(c);
    hash_aset_rest(c, h, k, v)
}
fn hash_aset_rest(c: &mut Ctx, h: Value, k: Value, v: Value) -> RV {
    if obj_flags(h) & FL_FROZEN != 0 { return Err(raise_frozen(c, h)); }
    if is_string(k) && obj_flags(k) & FL_FROZEN == 0 && !c.hash(h).identity {
        // a String's hash and eql? call nothing: only the frozen copy of a new key allocates
        let hc = c.str_hash(k);
        match lookup_quick(c, h, k, hc) {
            Some(Some(i)) => { crate::gc::live(v, "hash aset: the value"); c.hash_mut(h).entries[i].val = v; return Ok(v); }
            Some(None) => return root2(c, h, v, |c, h, v| {
                let d = str_key_copy(c, k);
                hash_insert_new(c, h.get(), d, v.get(), hc)?;
                Ok(v.get())
            }),
            None => {}
        }
    }
    hash_set_v(c, h, k, v)
}
/// The frozen copy a String key is stored as (rb_hash_key_str).
#[inline(never)]
fn str_key_copy(c: &mut Ctx, k: Value) -> Value {
    let r = c.rstring(k);
    let (b, enc) = (r.b.to_vec(), r.enc());
    let d = c.str_from_vec_enc(b, enc);
    obj_set_flags(d, FL_FROZEN);
    d
}

/// Insert without key dup / frozen check.
pub fn hash_set(c: &mut Ctx, h: Value, k: Value, v: Value) -> Result<(), Esc> { hash_set_v(c, h, k, v).map(|_| ()) }
/// hash_set answering v, read again where something collected.
#[inline]
fn hash_set_v(c: &mut Ctx, h: Value, k: Value, v: Value) -> RV {
    if imm_key(k) {
        if set_imm(c, h, k, v) { return Ok(v); }
        hash_insert_new(c, h, k, v, mix(k.raw()))?;
        return Ok(v);
    }
    if let Some(hc) = table_hash_quick(c, h, k) {
        match lookup_quick(c, h, k, hc) {
            Some(Some(i)) => { crate::gc::live(v, "hash aset: the value"); c.hash_mut(h).entries[i].val = v; return Ok(v); }
            Some(None) => { hash_insert_new(c, h, k, v, hc)?; return Ok(v); }
            None => {}
        }
    }
    root3(c, h, k, v, |c, h, k, v| hash_set_r(c, h, k, v))
}
/// hash_set on roots: the key's #hash and #eql? run (and collect).
#[cold]
#[inline(never)]
pub fn hash_set_r(c: &mut Ctx, h: impl Rooted, k: impl Rooted, v: impl Rooted) -> RV {
    let hc = if c.hash(h.v(c)).identity { identity_hash(k.v(c)) } else { key_hash(c, k.v(c))? };
    match lookup_with_hash(c, h, k, hc)? {
        Some(i) => set_val(c, h.v(c), i, v.v(c)),
        None => hash_insert_new(c, h.v(c), k.v(c), v.v(c), hc)?,
    }
    Ok(v.v(c))
}
#[inline(always)]
fn set_val(c: &mut Ctx, h: Value, i: usize, v: Value) { crate::gc::live(v, "hash set_val: the value"); c.hash_mut(h).entries[i].val = v; }
#[inline(always)]
fn hash_insert_new(c: &mut Ctx, h: Value, k: Value, v: Value, hc: u64) -> Result<(), Esc> {
    let r = c.hash_mut(h);
    if r.iter_lev != 0 { return err(c, c.vm().c_runtime_error.get(), "can't add a new key into hash during iteration"); }
    if r.insert_new(k, v, hc) % 64 == 0 { c.malloc_increase(64 * 24); }
    Ok(())
}

/// Set an immediate key, under one borrow; false (nothing done) when it is new and the Hash is being iterated.
#[inline(always)]
fn set_imm(c: &mut Ctx, h: Value, k: Value, v: Value) -> bool {
    let r = c.hash_mut_imm_key(h, k, v);
    if let Some(i) = r.find_imm(k) { crate::gc::live(v, "hash set_imm: the value"); r.entries[i].val = v; return true; }
    if r.iter_lev != 0 { return false; }
    if r.insert_new(k, v, mix(k.raw())) % 64 == 0 { c.malloc_increase(64 * 24); }
    true
}

/// rb_hash_add_new_element: insert k unless present (k hashed once); true if inserted.
pub fn hash_add_new(c: &mut Ctx, h: Value, k: Value, v: Value) -> Result<bool, Esc> {
    let quick = if imm_key(k) { Some(mix(k.raw())) } else { table_hash_quick(c, h, k) };
    if let Some(hc) = quick {
        if let Some(found) = lookup_quick(c, h, k, hc) {
            if found.is_some() { return Ok(false); }
            hash_insert_new(c, h, k, v, hc)?;
            return Ok(true);
        }
    }
    root3(c, h, k, v, |c, h, k, v| {
        let hc = if c.hash(h.get()).identity { identity_hash(k.get()) } else { key_hash(c, k.get())? };
        if lookup_with_hash(c, h, k, hc)?.is_some() { return Ok(false); }
        hash_insert_new(c, h.get(), k.get(), v.get(), hc)?;
        Ok(true)
    })
}

/// rb_enum_tally_up: k hashed once, its count + 1 (no key copy); an existing count must be an Integer.
pub fn hash_tally_up(c: &mut Ctx, h: Value, k: Value) -> Result<(), Esc> {
    root2(c, h, k, |c, h, k| {
        let (found, hc) = if imm_key(k.get()) { (c.hash(h.get()).find_imm(k.get()), mix(k.get().raw())) } else {
            let hc = if c.hash(h.get()).identity { identity_hash(k.get()) } else { key_hash(c, k.get())? };
            (lookup_with_hash(c, h, k, hc)?, hc)
        };
        if let Some(i) = found {
            let n = c.hash(h.get()).entries[i].val;
            // tally_up: FIXNUM_MAX itself fails its Check_Type(T_BIGNUM), as in CRuby
            let at_max = crate::heap::is_bignum(n) && c.big(n).to_i64() == Some(FIXNUM_MAX);
            let n1 = if n.is_fixnum() && n.as_fix() < FIXNUM_MAX { Value::fix(n.as_fix() + 1) } else if crate::heap::is_bignum(n) && !at_max {
                let b = c.big(n).add(&crate::bignum::BigInt::from_i64(1));
                c.big_to_value(b)
            } else {
                return type_err(c, format!("wrong argument type {} (expected Integer)", crate::builtins::kernel::class_name_for_err(c, n)));
            };
            // no Ruby code ran since the lookup: slot i is still k's
            set_val(c, h.get(), i, n1);
            return Ok(());
        }
        hash_insert_new(c, h.get(), k.get(), Value::fix(1), hc)
    })
}

/// `dst[k] = v` for each entry of `src`, slot by slot: hashing a key runs Ruby code, which may
/// change `src`, so its pairs are never copied out to an unrooted Vec first.
pub fn hash_copy_entries(c: &mut Ctx, dst: Value, src: Value) -> Result<(), Esc> {
    root2(c, dst, src, |c, dst, src| {
        let mut i = 0;
        while let Some((k, v)) = c.hash_entry_at(src.get(), i) {
            if k != UNDEF { hash_aset(c, dst.get(), k, v)?; }
            i += 1;
        }
        Ok(())
    })
}


pub fn hash_delete(c: &mut Ctx, h: Value, k: Value) -> Result<Option<Value>, Esc> {
    match lookup_nogc(c, h, k) {
        Some(found) => Ok(hash_delete_found(c, h, found)),
        None => root2(c, h, k, |c, h, k| { let f = hash_lookup_r(c, h, k)?; Ok(hash_delete_found(c, h.get(), f)) }),
    }
}
fn hash_delete_found(c: &mut Ctx, h: Value, found: Option<usize>) -> Option<Value> {
    let i = found?;
    let r = c.hash_mut(h);
    let v = r.remove_slot(i);
    if r.live != 0 && r.entries.len() > r.live * 2 + 16 { r.rebuild_index(); }
    Some(v)
}

pub fn hash_rehash(c: &mut Ctx, h: Value) -> Result<(), Esc> {
    if c.hash_iterating(h) { return err(c, c.vm().c_runtime_error.get(), "rehash during iteration"); }
    // The pairs go into a fresh table while `h` keeps its own: #hash of a key may walk `h` (a Set holding itself),
    // as rb_hash_rehash builds a new st table before swapping it in. The pairs also sit in a Ruby Array (rooted).
    root2(c, h, NIL, |c, h, keep| {
        let flat: Vec<Value> = c.hash(h.get()).entries.iter().filter(|e| e.key != UNDEF).flat_map(|e| [e.key, e.val]).collect();
        keep.set(c.ary_from_vec(flat));
        let tmp = c.hash_dup(h.get());
        c.park(1, |c, p| {
            p.set(0, tmp);
            c.hash_clear(p.get(0));
            let mut i = 0;
            while i + 1 < c.ary_len(keep.get()) {
                let (k, v) = (c.ary_get(keep.get(), i), c.ary_get(keep.get(), i + 1));
                hash_set(c, p.get(0), k, v)?;
                i += 2;
            }
            let nb = c.hash_mut(p.get(0));
            let (e, ix, live, first) = (std::mem::take(&mut nb.entries), std::mem::take(&mut nb.index), nb.live, nb.first);
            let hb = c.hash_mut(h.get());
            hb.entries = e; hb.index = ix; hb.live = live; hb.first = first;
            Ok(())
        })
    })
}

pub fn hash_to_a(c: &mut Ctx, h: Value) -> RV { crate::args::rooted(c, h, |c, h| hash_to_a_r(c, h)) }
pub fn hash_to_a_r(c: &mut Ctx, h: impl Rooted) -> RV {
    // the result parked while the pairs are made
    c.park(1, |c, p| {
        p.set(0, c.ary_new_capa(c.hash_len(h.v(c))));
        let mut i = 0;
        while let Some((k, v)) = c.hash_entry_at(h.v(c), i) {
            if k != UNDEF { let pr = c.ary_new_from(&[k, v]); c.ary_push(p.get(0), pr); }
            i += 1;
        }
        Ok(p.get(0))
    })
}

/// Implicit conversion to Hash (to_hash).
pub fn check_hash(c: &mut Ctx, v: Value) -> Result<Option<Value>, Esc> {
    if is_hash(v) { return Ok(Some(v)); }
    if !crate::rt::conv_target(v) { return Ok(None); }
    // rb_check_hash_type: to_hash through rb_check_funcall; nil is "not convertible"
    let cls = real_class_of(c, v);
    let r = if crate::string::mm_redef() { crate::string::check_funcall(c, v, s::to_hash)? }
        else if respond_to(c, v, s::to_hash, true) { Some(funcall(c, v, s::to_hash, &[], std::ptr::null())?) } else { None };
    match r {
        None => Ok(None),
        Some(r) if r == NIL => Ok(None),
        Some(r) if is_hash(r) => Ok(Some(r)),
        Some(r) => { let rc = real_class_of(c, r); let cls = class_path(c, cls); type_err(c, format!("can't convert {} into Hash ({}#to_hash gives {})", cls, cls, class_path(c, rc))) }
    }
}
