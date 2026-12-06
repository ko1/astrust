// Heap access core: the only code that turns a `Value` into a reference to an object's payload.
// Design, soundness argument and the migration recipe: docs/safe_heap.md.
//
// Rules this module relies on (the argument is in the doc):
//   H1  a heap `Value` was returned by `gc::alloc` and its object has not been collected (rooting);
//   H2  one `Ctx` runs at a time, and every payload reference is a borrow of it:
//       `&Ctx` reads, `&mut Ctx` writes, allocates, collects and runs Ruby code;
//   H3  the header (klass, flags, body kind) is read and written by value, never borrowed.
// The old object.rs accessors that broke H2 are gone; `no_legacy` keeps them from coming back.
use crate::object::*;
use crate::value::*;
use crate::vm::{Block, BlockKind, Cref, Ctx, Frame, Iseq, MethodEntry, Params, Vm};

/// What makes a `Ctx` the heap token: safe code cannot build one.
pub struct Token(());
impl Token {
    /// # Safety
    /// The `Ctx` holding it is the only one running whenever it runs (H2).
    #[inline(always)]
    pub const unsafe fn mint() -> Token { Token(()) }
}

#[cold]
#[inline(never)]
fn wrong_kind(v: Value, want: &str) -> ! { panic!("saruby: {:?} is not {}", v, want) }

#[inline(always)]
fn robj(v: Value) -> *mut RObj { if v.is_heap() { crate::gc::live(v, "(used) an object's header or payload is read"); v.ptr() } else { wrong_kind(v, "a heap object") } }

// ---- header: by value, no token ------------------------------------------------------------

/// Class word of a heap object (singleton class included).
#[inline(always)]
pub fn obj_klass(v: Value) -> Value { unsafe { (*robj(v)).klass } }   // SAFETY: H1, H3
#[inline(always)]
pub fn obj_set_klass(v: Value, k: Value) { crate::gc::live_store(v, k, "obj_set_klass: the object or the class"); unsafe { (*robj(v)).klass = k; } }   // SAFETY: H1, H3
#[inline(always)]
pub fn obj_flags(v: Value) -> u32 { unsafe { (*robj(v)).flags } }   // SAFETY: H1, H3
#[inline(always)]
pub fn obj_set_flags(v: Value, bits: u32) { unsafe { (*robj(v)).flags |= bits; } }   // SAFETY: H1, H3
#[inline(always)]
pub fn obj_clear_flags(v: Value, bits: u32) { unsafe { (*robj(v)).flags &= !bits; } }   // SAFETY: H1, H3
#[inline(always)]
pub fn is_frozen(v: Value) -> bool { !v.is_heap() || obj_flags(v) & FL_FROZEN != 0 }

macro_rules! kind_test {
    ($($f:ident $variant:pat),*) => { $(
        // SAFETY: H1; a place match that binds nothing reads the tag byte only (Body is repr(u8))
        #[inline(always)]
        pub fn $f(v: Value) -> bool { v.is_heap() && { crate::gc::live(v, "(used) an object's kind is tested"); unsafe { matches!((*v.ptr()).body, $variant) } } }
    )* };
}
kind_test!(is_string Body::String(_), is_array Body::Array(_), is_hash Body::Hash(_), is_class_or_module Body::Class(_),
           is_proc Body::Proc(_), is_range Body::Range(..), is_bignum Body::Bignum(_), is_method_obj Body::Method(_),
           is_heap_float Body::Float(_), is_object Body::Object(_));
#[inline(always)]
pub fn is_float(v: Value) -> bool { v.is_flonum() || is_heap_float(v) }

// ---- payloads: borrows of the context ------------------------------------------------------

// The two functions the soundness argument is about: the result lives as long as the borrow of
// the context, shared for reading, exclusive for writing.
#[inline(always)]
fn body(_c: &Ctx, v: Value) -> &Body { unsafe { &(*robj(v)).body } }   // SAFETY: H1, H2
#[inline(always)]
fn body_mut(_c: &mut Ctx, v: Value) -> &mut Body { unsafe { &mut (*robj(v)).body } }   // SAFETY: H1, H2
// body_mut of a kind that holds references: the write barrier first (docs/gc_moving.md 14.6).  Sound because the
// barrier is holder-centric and the borrow of the context keeps any GC point out until the stores are done.
#[inline(always)]
fn body_mut_wb(c: &mut Ctx, v: Value) -> &mut Body { crate::gc::wb(v); body_mut(c, v) }

// $mut: body_mut for payloads without references, body_mut_wb for the others
macro_rules! payload {
    ($get:ident, $get_mut:ident, $mut:ident, $variant:ident, $t:ty, $name:literal) => {
        #[inline(always)]
        pub fn $get(&self, v: Value) -> &$t { match body(self, v) { Body::$variant(x) => x, _ => wrong_kind(v, $name) } }
        #[inline(always)]
        pub fn $get_mut(&mut self, v: Value) -> &mut $t { match $mut(self, v) { Body::$variant(x) => x, _ => wrong_kind(v, $name) } }
    };
}

impl Ctx {
    payload!(ary_vec, ary_mut, body_mut_wb, Array, crate::avec::AVec, "an Array");
    payload!(rstring, rstring_mut, body_mut, String, RString, "a String");
    payload!(ivars, ivars_mut, body_mut_wb, Object, crate::ivbuf::IvBuf, "a plain object");
    // boxed payloads: `&mut T`, not the Box
    payload!(hash, hash_mut, body_mut_wb, Hash, RHash, "a Hash");
    payload!(class, class_mut, body_mut_wb, Class, ClassData, "a Class or Module");
    payload!(proc_data, proc_data_mut, body_mut_wb, Proc, ProcData, "a Proc");
    payload!(method_obj, method_obj_mut, body_mut_wb, Method, MethodObj, "a Method");
    payload!(big, big_mut, body_mut, Bignum, crate::bignum::BigInt, "a bignum");

    /// The elements of Array `v`.
    #[inline(always)]
    pub fn ary(&self, v: Value) -> &[Value] { self.ary_vec(v) }
    #[inline(always)]
    pub fn str_bytes(&self, v: Value) -> &[u8] { &self.rstring(v).b }
    /// The native payload of a Data object, if `v` is one of type `T`.
    pub fn data<T: 'static>(&self, v: Value) -> Option<&T> {
        if !v.is_heap() { return None; }
        match body(self, v) { Body::Data(d) => d.as_any().downcast_ref::<T>(), _ => None }
    }
    pub fn data_mut<T: 'static>(&mut self, v: Value) -> Option<&mut T> {
        if !v.is_heap() { return None; }
        match body_mut_wb(self, v) { Body::Data(d) => d.as_any_mut().downcast_mut::<T>(), _ => None }
    }

    /// Array `a` for writing, to store `x` (and no other reference): an immediate needs no barrier (B5).
    #[inline(always)]
    pub fn ary_mut_for(&mut self, a: Value, x: Value) -> &mut crate::avec::AVec {
        crate::gc::wb_for(a, x);
        match body_mut(self, a) { Body::Array(v) => v, _ => wrong_kind(a, "an Array") }
    }

    /// Hash `h` for writing, to store the immediate key `k` and the value `x` (and no other reference): no barrier when
    /// `x` is an immediate too (B5).
    #[inline(always)]
    pub fn hash_mut_imm_key(&mut self, h: Value, k: Value, x: Value) -> &mut RHash {
        debug_assert!(!k.is_heap());
        crate::gc::wb_for(h, x);
        match body_mut(self, h) { Body::Hash(r) => r, _ => wrong_kind(h, "a Hash") }
    }

    /// Array `v` for writing, and read access to every other object meanwhile.
    #[inline(always)]
    pub fn ary_mut_and(&mut self, v: Value) -> (&mut crate::avec::AVec, Others<'_>) {
        crate::gc::wb(v);
        let c: &Ctx = self;
        // SAFETY: H1, H2; `Others` refuses `v`, and distinct objects own disjoint payloads
        match unsafe { &mut (*robj(v)).body } { Body::Array(x) => (x, Others { except: v, c }), _ => wrong_kind(v, "an Array") }
    }

    /// Allocate an object; may collect.
    #[inline(always)]
    pub fn alloc(&mut self, klass: Value, body: Body) -> Value { crate::gc::alloc(self, klass, body) }
    /// alloc with the body built once the slot is known (see gc::alloc_with).
    #[inline(always)]
    pub fn alloc_with(&mut self, klass: Value, make: impl FnOnce() -> Body) -> Value { crate::gc::alloc_with(self, klass, make) }
    #[inline(always)]
    pub fn alloc_with_flags(&mut self, klass: Value, flags: u32, make: impl FnOnce() -> Body) -> Value { crate::gc::alloc_with_flags(self, klass, flags, make) }
    /// Account `n` bytes of payload memory to the collector's trigger.
    #[inline(always)]
    pub fn malloc_increase(&mut self, n: usize) { crate::gc::malloc_increase(n); }

    /// VM state (builtin classes, method identities, tables).
    #[inline(always)]
    pub fn vm(&self) -> &'static Vm { crate::vm::vm() }   // all Cell / RefCell: no borrow of the context needed
}

/// Read access to every object but one, while that one is borrowed mutably (`Ctx::ary_mut_and`).
pub struct Others<'a> { except: Value, c: &'a Ctx }
impl<'a> Others<'a> {
    /// Elements of Array `v`; None when `v` is the object being written.
    #[inline(always)]
    pub fn ary(&self, v: Value) -> Option<&'a [Value]> { if v == self.except { None } else { Some(self.c.ary(v)) } }
    #[inline(always)]
    pub fn str_bytes(&self, v: Value) -> Option<&'a [u8]> { if v == self.except { None } else { Some(self.c.str_bytes(v)) } }
}

// ---- strings (string.rs builds its API on these) ---------------------------------------------
impl Ctx {
    /// String `v` for writing, and read access to every other object meanwhile.
    #[inline(always)]
    pub fn str_mut_and(&mut self, v: Value) -> (&mut RString, Others<'_>) {
        let c: &Ctx = self;
        // SAFETY: H1, H2; `Others` refuses `v`, and distinct objects own disjoint payloads
        match unsafe { &mut (*robj(v)).body } { Body::String(x) => (x, Others { except: v, c }), _ => wrong_kind(v, "a String") }
    }
}
impl<'a> Others<'a> {
    /// Payload of String `v`; None when `v` is the object being written.
    #[inline(always)]
    pub fn rstring(&self, v: Value) -> Option<&'a RString> { if v == self.except { None } else { Some(self.c.rstring(v)) } }
}


/// `use crate::heap::no_legacy::*;` in a converted module: every name below then has two glob
/// candidates, so using the unsound original is a compile error (E0659).
#[allow(dead_code)]
pub mod no_legacy {
    macro_rules! ban { ($($n:ident)*) => { $(pub fn $n(_: super::Token) {})* }; }
    ban!(obj rary rstr rhash rclass rproc rmethod rbig rdata ivars_of str_bytes vm
         ary_new ary_new_capa ary_new_from ary_from_vec ary_push ary_len ary_get ary_to_vec
         str_new str_from_vec str_from_vec_enc hash_new float_new);
}

/// The object accessors alone (object.rs no longer defines them): a module that still uses the
/// context-free allocators or `vm()` (vm.rs, rt.rs, ..) opts in to this one, so that a
/// reintroduced `&'static mut` accessor is ambiguous there too.
#[allow(dead_code)]
pub mod no_legacy_body {
    macro_rules! ban { ($($n:ident)*) => { $(pub fn $n(_: super::Token) {})* }; }
    ban!(obj rary rstr rhash rclass rproc rmethod rbig rdata ivars_of str_bytes);
}

/// The same for the names of the former context-free String API (str_legacy.rs, gone); a module of its own so that a
/// converted module opts in once it no longer calls them.
#[allow(dead_code)]
pub mod no_legacy_str {
    macro_rules! ban { ($($n:ident)*) => { $(pub fn $n(_: super::Token) {})* }; }
    ban!(str_new_enc str_with_capa str_new_frozen str_enc str_eq str_to_sym str_append_same_enc char_offsets str_char_len str_dup ary_of_strs);
}

// ---- reference fields written through a shared reference (docs/gc_moving.md 14.6, B2) ----------

/// The write barrier of a holder has run; borrows the context, so no GC point can sit between it and the store.
#[derive(Clone, Copy)]
pub struct Wb<'a>(std::marker::PhantomData<&'a Ctx>);
impl Wb<'_> {
    /// For a Block on a machine stack, which no heap object's scan visits (main's: a root; a fiber's: kept
    /// remembered).  heap_audit allows it in vm.rs / rt.rs only, on a line marked `// wb-audit:`.
    #[inline(always)]
    pub(crate) fn no_holder() -> Wb<'static> { Wb(std::marker::PhantomData) }
}
impl Ctx {
    /// Run the write barrier of `holder`, whose memory (a payload, or a box it owns) is about to be written.
    #[inline(always)]
    pub fn wb(&self, holder: Value) -> Wb<'_> { crate::gc::wb(holder); Wb(std::marker::PhantomData) }
}

/// A reference field of memory a heap object owns, written through shared references (Block, MethodEntry).
/// Through `&mut` it is free (an owned value, or a payload heap.rs handed out after the barrier); through `&`
/// only with a `Wb`.  Only the generational build has the type: elsewhere it is the `Cell` it was (a wrapper moved
/// branch layout in the yield paths of the default build), and `MemberOps` gives the Cell the same methods.
// gc_check builds have the type too, so that every store of a Member checks the new value is live (gc::live).
#[cfg(any(feature = "gc-copy-gen", feature = "gc_check"))]
#[repr(transparent)]
#[derive(PartialEq)]
pub struct Member(std::cell::Cell<Value>);
#[cfg(any(feature = "gc-copy-gen", feature = "gc_check"))]
impl Member {
    #[inline(always)]
    pub const fn new(v: Value) -> Member { Member(std::cell::Cell::new(v)) }
    #[inline(always)]
    pub fn get(&self) -> Value { self.0.get() }
    #[cfg(feature = "gc-copy-gen")]
    #[inline(always)]
    pub fn set(&mut self, v: Value) { crate::gc::live(v, "Member::set: the new value"); self.0.set(v) }
    #[cfg(not(feature = "gc-copy-gen"))]
    #[inline(always)]
    pub fn set(&self, v: Value) { crate::gc::live(v, "Member::set: the new value"); self.0.set(v) }
}
#[cfg(not(any(feature = "gc-copy-gen", feature = "gc_check")))]
pub type Member = std::cell::Cell<Value>;

/// The stores of a `Member` that need no `&mut`.
pub trait MemberOps {
    fn set_wb(&self, w: Wb<'_>, v: Value);
    /// The collector's update (the same referent, maybe moved).
    fn visit<V: crate::gc::EdgeVisitor<crate::gc::Saruby> + ?Sized>(&self, m: &mut V);
    fn visit_unless<V: crate::gc::EdgeVisitor<crate::gc::Saruby> + ?Sized>(&self, m: &mut V, skip: Value);
}
impl MemberOps for Member {
    #[inline(always)]
    fn set_wb(&self, _: Wb<'_>, v: Value) { crate::gc::live(v, "Member::set_wb: the new value"); self.cell().set(v) }
    #[inline(always)]
    fn visit<V: crate::gc::EdgeVisitor<crate::gc::Saruby> + ?Sized>(&self, m: &mut V) { let c = self.cell(); let mut v = c.get(); m.visit(&mut v); c.set(v); }
    #[inline(always)]
    fn visit_unless<V: crate::gc::EdgeVisitor<crate::gc::Saruby> + ?Sized>(&self, m: &mut V, skip: Value) {
        let c = self.cell();
        let mut v = c.get();
        if v != skip { m.visit(&mut v); c.set(v); }
    }
}
trait AsCell { fn cell(&self) -> &std::cell::Cell<Value>; }
#[cfg(any(feature = "gc-copy-gen", feature = "gc_check"))]
impl AsCell for Member { #[inline(always)] fn cell(&self) -> &std::cell::Cell<Value> { &self.0 } }
#[cfg(not(any(feature = "gc-copy-gen", feature = "gc_check")))]
impl AsCell for Member { #[inline(always)] fn cell(&self) -> &std::cell::Cell<Value> { self } }

// ---- hash / range / numeric / data ---------------------------------------------------------
// Accessors of the second wave (hash.rs, range.rs, numeric.rs, bignum.rs and their builtins).

/// Value of a Float (flonum or heap).  By value and without the token: a Float body is written
/// by `gc::alloc` only, and no accessor hands out a reference into one.
#[inline(always)]
pub fn float_val(v: Value) -> f64 {
    if v.is_flonum() { return v.flonum_val(); }
    // SAFETY: H1; the reference ends in this expression and nothing else borrows a Float body
    match unsafe { &(*robj(v)).body } { Body::Float(f) => *f, _ => wrong_kind(v, "a Float") }
}

impl Ctx {
    /// Fields of Range `v`: (begin, end, exclusive).
    #[inline(always)]
    pub fn range(&self, v: Value) -> (Value, Value, bool) {
        match body(self, v) { Body::Range(b, e, x) => (*b, *e, *x), _ => wrong_kind(v, "a Range") }
    }
    /// Overwrite the fields of Range `v` (Range#initialize); the kind stays.
    pub fn range_set(&mut self, v: Value, b: Value, e: Value, excl: bool) {
        crate::gc::live_store(v, b, "range_set: the Range or begin"); crate::gc::live(e, "range_set: the end");
        match body_mut_wb(self, v) { r @ Body::Range(..) => *r = Body::Range(b, e, excl), _ => wrong_kind(v, "a Range") }
    }

    /// Hash `v` for writing, and read access to every other object meanwhile.
    #[inline(always)]
    pub fn hash_mut_and(&mut self, v: Value) -> (&mut RHash, Others<'_>) {
        crate::gc::wb(v);
        let c: &Ctx = self;
        // SAFETY: as `ary_mut_and`
        match unsafe { &mut (*robj(v)).body } { Body::Hash(x) => (x, Others { except: v, c }), _ => wrong_kind(v, "a Hash") }
    }
    /// Native payload of `v` for writing, and read access to every other object meanwhile.
    pub fn data_mut_and<T: 'static>(&mut self, v: Value) -> Option<(&mut T, Others<'_>)> {
        if !v.is_heap() { return None; }
        crate::gc::wb(v);
        let c: &Ctx = self;
        // SAFETY: as `ary_mut_and`
        match unsafe { &mut (*robj(v)).body } { Body::Data(d) => d.as_any_mut().downcast_mut::<T>().map(|x| (x, Others { except: v, c })), _ => None }
    }

    /// Method `mid` as an instance of `klass` finds it; None when undefined.
    #[inline(always)]
    pub fn method_entry(&self, klass: Value, mid: Sym) -> Option<&MethodEntry> {
        // SAFETY: lookup_method gives null or an entry made by vm::new_me, a leaked Box that is never freed
        unsafe { crate::vm::lookup_method(self, klass, mid).as_ref() }
    }
    /// Parameters of the literal block a builtin was given; None for no block or a non-iseq one.
    fn blk_ref(&self, blk: impl crate::vm::BlkArg) -> Option<&Block> {
        // SAFETY: a builtin's `blk` is null or its caller's Block, alive for the call (as `yield_block` assumes)
        unsafe { blk.ptr().as_ref() }
    }
    pub fn block_params(&self, blk: impl crate::vm::BlkArg) -> Option<&Params> {
        let b = self.blk_ref(blk)?;
        // SAFETY: iseqs are never freed
        match b.kind { BlockKind::Iseq(is) => unsafe { is.as_ref() }.map(|is| &is.params), _ => None }
    }
    /// The Method object a block runs (through Proc wrappers), if it is a Method proc.
    pub fn block_method(&self, blk: impl crate::vm::BlkArg) -> Option<Value> {
        let mut b = self.blk_ref(blk)?;
        loop {
            match b.kind {
                BlockKind::Method => return Some(b.data.get()),
                BlockKind::Proc => b = &self.proc_data(b.data.get()).blk,
                _ => return None,
            }
        }
    }
}
impl<'a> Others<'a> {
    #[inline(always)]
    pub fn hash(&self, v: Value) -> Option<&'a RHash> { if v == self.except { None } else { Some(self.c.hash(v)) } }
    pub fn data<T: 'static>(&self, v: Value) -> Option<&'a T> { if v == self.except { None } else { self.c.data::<T>(v) } }
}

/// As `no_legacy`, for the context-free API of hash.rs, range.rs, numeric.rs and bignum.rs.
#[allow(dead_code)]
pub mod no_legacy_hn {
    macro_rules! ban { ($($n:ident)*) => { $(pub fn $n(_: super::Token) {})* }; }
    ban!(hash_new_capa hash_pairs hash_len hash_entry_at hash_clear hash_dup range_new range_parts
         num_to_f64 big_to_value to_big int_from_i64 int_from_i128 rfloat_heap);
}

// ---- third wave: frame chain (read-only), code objects ---------------------------------------
// Reads of what a builtin's caller left on the frame chain (kernel.rs, proc.rs, object.rs).
// H5: the frames from `c.frame` down are alive while the builtin reading them runs (each lives
// on a caller's stack until that caller returns, and the builtin returns first).

impl Ctx {
    /// The whole body of `v`, any kind (Object#dup, Object#inspect dispatch on it); `body` made public.
    #[inline(always)]
    pub fn body_of(&self, v: Value) -> &Body { body(self, v) }
    /// The whole body of `v` for writing (gc::reachable_from runs the collector's edge scan on it).
    #[inline(always)]
    pub fn body_mut_of(&mut self, v: Value) -> &mut Body { body_mut_wb(self, v) }
    /// The ivars of heap object `v` when it is a plain object, None for any other kind.
    #[inline(always)]
    pub fn obj_ivars(&self, v: Value) -> Option<&crate::ivbuf::IvBuf> { match body(self, v) { Body::Object(x) => Some(x), _ => None } }
    #[inline(always)]
    pub fn obj_ivars_mut(&mut self, v: Value) -> Option<&mut crate::ivbuf::IvBuf> { match body_mut_wb(self, v) { Body::Object(x) => Some(x), _ => None } }

    /// The frame of the code that called the running builtin; None at the bottom.
    #[inline(always)]
    pub fn caller_frame(&self) -> Option<&Frame> {
        // SAFETY: H5 (c.frame and its prev are null or live frames)
        unsafe { self.frame.as_ref().and_then(|f| f.prev.as_ref()) }
    }
    /// The running builtin's own frame (its `me` is the entry being run).
    #[inline(always)]
    pub fn cur_frame(&self) -> Option<&Frame> { unsafe { self.frame.as_ref() } }   // SAFETY: H5
    /// The frame below `f` on the chain.
    #[inline(always)]
    pub fn prev_frame<'a>(&'a self, f: &'a Frame) -> Option<&'a Frame> { unsafe { f.prev.as_ref() } }   // SAFETY: H5
    /// A method entry by pointer: entries are leaked Boxes (vm::new_me) that nothing frees.
    #[inline(always)]
    pub fn me_ref(&self, me: *const MethodEntry) -> Option<&MethodEntry> { unsafe { me.as_ref() } }   // SAFETY: never freed
    /// A lexical scope by pointer: crefs are leaked by vm::new_cref (listed in vm.crefs) and never freed.
    #[inline(always)]
    pub fn cref_ref(&self, cr: *const Cref) -> Option<&Cref> { unsafe { cr.as_ref() } }   // SAFETY: never freed
    /// An iseq by pointer: iseqs are never freed.
    #[inline(always)]
    pub fn iseq_ref(&self, is: *const Iseq) -> Option<&'static Iseq> { unsafe { is.as_ref() } }   // SAFETY: never freed
    /// vm::REFINEMENTS_ON, by value.
    #[inline(always)]
    pub fn refinements_on(&self) -> bool { crate::vm::refinements_on() }
    #[inline(always)]
    pub fn set_refinements_on(&mut self) { crate::vm::REFINEMENTS_ON.store(true, std::sync::atomic::Ordering::Relaxed); }
    /// `f(c, iseq)`: an iseq beside the context. Sound because nothing makes a `&mut Iseq`
    /// (they are built, leaked and then only read, `Cell` fields included), so a shared
    /// reference cannot conflict with anything `&mut Ctx` reaches; the closure scopes it.
    #[inline(always)]
    pub fn with_iseq<R>(&mut self, is: *const Iseq, f: impl FnOnce(&mut Ctx, Option<&'static Iseq>) -> R) -> R {
        let r = unsafe { is.as_ref() };   // SAFETY: as above; iseqs are never freed
        f(self, r)
    }
    /// The Block a builtin received, by value (H4).
    #[inline(always)]
    pub fn block_copy(&self, blk: impl crate::vm::BlkArg) -> Option<Block> { self.block_ref(blk).cloned() }
    pub fn block_ref(&self, blk: impl crate::vm::BlkArg) -> Option<&Block> { unsafe { blk.ptr().as_ref() } }   // SAFETY: H4
    /// Change a method entry's visibility in place (Module#private on an owned method). A place
    /// write: no reference is made; `me_ref` borrows are excluded by `&mut self`.
    #[inline(always)]
    pub fn me_set_visi(&mut self, me: *const MethodEntry, visi: u8) {
        if !me.is_null() { unsafe { (*(me as *mut MethodEntry)).visi = visi; } }   // SAFETY: entries are never freed
    }
    /// Default visibility of the caller's frame (`private` with no arguments): a place write.
    #[inline(always)]
    pub fn set_caller_visi(&mut self, visi: u8) {
        // SAFETY: H5
        unsafe { if let Some(f) = self.frame.as_ref() { if !f.prev.is_null() { (*f.prev).visi = visi; } } }
    }
    /// Replace the caller frame's lexical scope (`using`).
    #[inline(always)]
    pub fn set_caller_cref(&mut self, cr: *const Cref) {
        // SAFETY: H5
        unsafe { if let Some(f) = self.frame.as_ref() { if let Some(p) = f.prev.as_mut() { p.set_cref(cr); } } }
    }
    /// Set the refinements of a cref (one just made by vm::new_cref): a place write.
    #[inline(always)]
    pub fn cref_set_refinements(&mut self, cr: *const Cref, refs: Value) {
        if let Some(r) = self.cref_ref(cr) { r.refinements.set(refs); }
    }
}

// ---- fourth wave: module-global Values ----------------------------------------------------------

impl Ctx {
    /// Name of the method entry the running builtin was called as (one cfunc under several names).
    #[inline]
    pub fn cur_method_name(&self) -> Option<Sym> { self.cur_frame().and_then(|f| self.me_ref(f.me)).map(|m| m.name) }
}

/// A Value owned by a module for the life of the VM (a class it defines, a table): a slot of
/// `Vm.pinned`, which the collector visits (and would update if it moved objects), found by an
/// index kept in an atomic. Replaces `static mut X: Value`; no `unsafe`.
pub struct Global(std::sync::atomic::AtomicUsize);   // index + 1; 0: not set (reads as nil)
impl Global {
    pub const fn new() -> Global { Global(std::sync::atomic::AtomicUsize::new(0)) }
    #[inline(always)]
    pub fn get(&self, c: &Ctx) -> Value { self.get_vm(c.vm()) }
    #[inline]
    pub fn get_vm(&self, vm: &Vm) -> Value {
        match self.0.load(std::sync::atomic::Ordering::Relaxed) { 0 => NIL, i => vm.pinned.borrow()[i - 1] }
    }
    #[inline]
    pub fn set(&self, c: &mut Ctx, v: Value) { self.set_vm(c.vm(), v) }
    /// Boot-time form (no context yet; `builtins::boot` passes the Vm).
    pub fn set_vm(&self, vm: &Vm, v: Value) {
        use std::sync::atomic::Ordering::Relaxed;
        match self.0.load(Relaxed) {
            0 => { vm.pinned.borrow_mut().push(v); self.0.store(vm.pinned.borrow().len(), Relaxed); }
            i => vm.pinned.borrow_mut()[i - 1] = v,
        }
    }
}

// ---- method layer: envs (binding.rs), boot (builtins/mod.rs) -------------------------------------

impl Ctx {
    /// The env `hops` levels out from `env` (inline: local-variable nodes and baked code use them).
    #[inline(always)]
    pub fn env_up(&self, mut env: Value, hops: u32) -> Value {
        for _ in 0..hops { env = match body(self, env) { Body::Env(_, p) => *p, _ => wrong_kind(env, "an env") }; }
        env
    }
    #[inline(always)]
    pub fn env_get(&self, env: Value, i: u32) -> Value {
        match body(self, env) { Body::Env(v, _) => v.get(i as usize), _ => wrong_kind(env, "an env") }
    }
    #[inline(always)]
    pub fn env_set(&mut self, env: Value, i: u32, x: Value) {
        crate::gc::live_store(env, x, "env_set: the env or the value");
        // an immediate needs no barrier: captured counters are the common store
        #[cfg(feature = "gc-copy-gen")]
        let b = if x.is_heap() { body_mut_wb(self, env) } else { body_mut(self, env) };
        #[cfg(not(feature = "gc-copy-gen"))]
        let b = body_mut(self, env);
        match b { Body::Env(v, _) => v.set(i as usize, x), _ => wrong_kind(env, "an env") }
    }
}

// H6: a local-variable node's env is an Env: a frame's env slot (fp[1]) is written by make_env /
// setup_params (an Env) or from the Block that made the frame (Block.env, an Env), and an Env's
// parent is fixed at allocation; compile.rs never sends `hops` past the outermost env.
// The checked forms above cost a block loop 4 instructions per access (block AOT +29 %).
impl Ctx {
    /// env_up without the kind checks.
    /// # Safety
    /// H6: `env` and its first `hops` parents are Envs.
    #[inline(always)]
    pub unsafe fn env_up_unchecked(&self, mut env: Value, hops: u32) -> Value {
        // SAFETY: H1, H2 (a shared borrow of the context), H6
        for _ in 0..hops { crate::gc::live(env, "env_up_unchecked: an env"); env = match unsafe { &(*env.ptr()).body } { Body::Env(_, p) => *p, _ => unsafe { std::hint::unreachable_unchecked() } }; }
        env
    }
    /// # Safety
    /// H6: `env` is an Env.
    #[inline(always)]
    pub unsafe fn env_get_unchecked(&self, env: Value, i: u32) -> Value {
        // SAFETY: as env_up_unchecked
        crate::gc::live(env, "env_get_unchecked: the env");
        match unsafe { &(*env.ptr()).body } { Body::Env(v, _) => v.get(i as usize), _ => unsafe { std::hint::unreachable_unchecked() } }
    }
    /// # Safety
    /// H6: `env` is an Env.
    #[inline(always)]
    pub unsafe fn env_set_unchecked(&mut self, env: Value, i: u32, x: Value) {
        crate::gc::live_store(env, x, "env_set_unchecked: the env or the value");
        // SAFETY: H1, H2 (an exclusive borrow of the context), H6
        let o = unsafe { &mut *env.ptr() };
        // an Env is a heap object (H6); an immediate needs no barrier
        if x.is_heap() { crate::gc::wb_obj(std::ptr::NonNull::from(&*o)); }
        match &mut o.body { Body::Env(v, _) => v.set(i as usize, x), _ => unsafe { std::hint::unreachable_unchecked() } }
    }
}

/// Install the VM: once, before any `Ctx` exists (the boot sequence then runs on the main context).
pub fn boot_vm(v: Box<Vm>) {
    static BOOTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    assert!(!BOOTED.swap(true, std::sync::atomic::Ordering::SeqCst), "saruby: VM booted twice");
    // SAFETY: the only write of VM (flag above), before any vm() or Ctx
    unsafe { *(&raw mut crate::vm::VM) = Some(v); }
}
