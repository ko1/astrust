// This file is auto-generated from node.def by astrustgen. Do not edit.

pub type DispatchFn = fn(&mut Ctx, NodePtr, Fp) -> RV;
pub type NodePtr = *mut Node;
pub type NodeList = &'static [NodePtr];

pub struct NodeKind {
    pub name: &'static str,
    pub default_dispatcher: DispatchFn,
    pub hash_func: fn(NodePtr) -> u64,
    pub profile: fn(&mut ProfCtx, NodePtr) -> u64,
    pub holes: usize,   // bound operands (@hole) of the node itself
    pub specializer: fn(&mut SpecCtx, NodePtr) -> String,
    pub dumper: fn(&mut String, NodePtr),
    pub replacer: fn(NodePtr, NodePtr, NodePtr),
    pub no_inline: bool,
    pub size: usize,
    pub children: fn(NodePtr, bool, &mut dyn FnMut(&mut NodePtr)),
    pub nkept: usize,   // @child operands
    pub kslots: fn(NodePtr, u32, &mut dyn FnMut(NodePtr, u32)),
}

pub const NF_HAS_HASH: u32 = 1;
pub const NF_SPECIALIZING: u32 = 2;
pub const NF_NO_INLINE: u32 = 4;
pub const NF_LAID: u32 = 8;        // part of a block made by layout_tree
pub const NF_TAG_SHIFT: u32 = 8;   // bits 8..: the embedder's tag

#[repr(C)]
pub struct NodeHead {
    pub line: u32,
    pub flags: u32,
    pub dispatcher: DispatchFn,
    pub kind: &'static NodeKind,
    pub hash: u64,

}
#[repr(C)]
pub struct Node { pub head: NodeHead }
#[repr(C)]
pub struct NodeOf<T> { pub head: NodeHead, pub u: T }

pub fn node_allocate<T>(kind: &'static NodeKind, u: T) -> NodePtr { node_allocate_with(kind, u, |_| {}) }
/// node_allocate, `init` setting head fields (head holes) before the node is shared.
pub fn node_allocate_with<T>(kind: &'static NodeKind, u: T, init: impl FnOnce(&mut NodeHead)) -> NodePtr {
    let mut b = Box::new(NodeOf { head: NodeHead {
        dispatcher: kind.default_dispatcher, kind, hash: 0,
        flags: if kind.no_inline { NF_NO_INLINE } else { 0 },
        line: 0,
    }, u });
    init(&mut b.head);
    let n = Box::into_raw(b) as NodePtr;
    node_allocated(n);
    n
}

// ---- node access: the generated code's only unsafe (sample/saruby/docs/unsafe_catalog.md "generated code") ----
// Contract on every NodePtr given to these (the generator's manual invariant): non-null, made by
// node_allocate / layout_tree, and live for as long as the returned borrow is used.
/// The operand struct type of a node kind.
pub trait NodeStruct { fn kind() -> &'static NodeKind; }
/// n's operand struct; n is of T's kind (checked in debug builds).  Operand fields other than the Cell state of @ref
/// are not written while a borrow lives (only CHILDREN / REPLACE write, through node_u_mut).
#[inline(always)]
pub fn node_u<'a, T: NodeStruct>(n: NodePtr) -> &'a T {
    debug_assert!(std::ptr::eq(node_kind(n), T::kind()));
    // SAFETY: the contract above
    unsafe { &(*(n as *const NodeOf<T>)).u }
}
/// n's operand struct to rewrite (a copy in layout_tree, REPLACE): no other borrow of it lives.
#[inline(always)]
pub fn node_u_mut<'a, T: NodeStruct>(n: NodePtr) -> &'a mut T {
    debug_assert!(std::ptr::eq(node_kind(n), T::kind()));
    // SAFETY: the contract above, and unique
    unsafe { &mut (*(n as *mut NodeOf<T>)).u }
}
// head fields one at a time, so no borrow of the head overlaps a write of another field
#[inline(always)] pub fn node_kind(n: NodePtr) -> &'static NodeKind { unsafe { (*n).head.kind } }
#[inline(always)] pub fn node_dispatcher(n: NodePtr) -> DispatchFn { unsafe { (*n).head.dispatcher } }
#[inline(always)] pub fn node_flags(n: NodePtr) -> u32 { unsafe { (*n).head.flags } }
#[inline(always)] pub fn node_set_flags(n: NodePtr, f: u32) { unsafe { (*n).head.flags = f; } }
#[inline(always)] pub fn node_hash_set(n: NodePtr, h: u64) { unsafe { (*n).head.hash = h; } }
#[inline(always)] pub fn node_hash_get(n: NodePtr) -> u64 { unsafe { (*n).head.hash } }
#[inline(always)] pub fn node_head_line<'a>(n: NodePtr) -> &'a u32 { unsafe { &(*n).head.line } }
/// Copy the tree under `root` into one block, parents before children in operand order, and
/// return the copy.  The original stays valid (other holders of its nodes are unaffected).
pub fn layout_tree(root: NodePtr) -> NodePtr {
    fn size(n: NodePtr) -> usize {
        if n.is_null() { return 0; }
        let k = node_kind(n);
        let mut s = k.size;
        (k.children)(n, false, &mut |c| s += size(*c));
        s
    }
    fn copy(n: NodePtr, at: &mut *mut u8) -> NodePtr {
        let k = node_kind(n);
        let d = *at;
        // SAFETY: n is k.size bytes; d has k.size bytes left of the block size() measured
        unsafe { std::ptr::copy_nonoverlapping(n as *const u8, d, k.size); }
        *at = d.wrapping_add(k.size);
        let d = d as NodePtr;
        node_set_flags(d, node_flags(d) | NF_LAID);
        (k.children)(d, true, &mut |c| if !c.is_null() { *c = copy(*c, at); });
        d
    }
    if root.is_null() { return root; }
    let mut at = Box::leak(vec![0u64; size(root) / 8].into_boxed_slice()).as_mut_ptr() as *mut u8;
    copy(root, &mut at)
}
pub fn node_laid(n: NodePtr) -> bool { !n.is_null() && node_flags(n) & NF_LAID != 0 }
/// Specialized code's pointer to child `c` of `n` (contiguous trees): an address only, node_u reads it.
pub fn child_ptr_expr(n: NodePtr, c: NodePtr) -> String {
    if c.is_null() { "std::ptr::null_mut()".to_string() } else { format!("n.wrapping_byte_offset({}isize)", c as isize - n as isize) }
}
/// A list operand in specialized code over a contiguous tree: no elements, the parent's address.
#[inline(always)]
pub fn list_base(n: NodePtr) -> NodeList { unsafe { std::slice::from_raw_parts(n as *const NodePtr, 0) } }

/// Structural (Merkle) hash, cached in the head.
pub fn hash_node(n: NodePtr) -> u64 {
    if n.is_null() { return hash_str("null"); }
    if node_flags(n) & NF_HAS_HASH != 0 { return node_hash_get(n); }
    let h = (node_kind(n).hash_func)(n);
    node_hash_set(n, h);
    node_set_flags(n, node_flags(n) | NF_HAS_HASH);
    h
}
/// What specialization bakes into the subtree at n (PROF_<name>); each node once per ProfCtx.
pub fn profile_node(pc: &mut ProfCtx, n: NodePtr) -> u64 {
    if n.is_null() || !pc.seen.insert(n as usize) { return 0; }
    (node_kind(n).profile)(pc, n)
}
/// Bound operands (@hole) in the whole subtree at n: what the entry's binding descriptor would list.
pub fn nholes_node(n: NodePtr) -> usize {
    let mut total = 0usize;
    let mut stack = vec![n];
    while let Some(x) = stack.pop() {
        if x.is_null() { continue; }
        let k = node_kind(x);
        total += k.holes;
        (k.children)(x, false, &mut |c| stack.push(*c));
    }
    total
}
pub fn hash_node_list(ns: NodeList) -> u64 {
    let mut h = hash_u64(ns.len() as u64);
    for x in ns.iter() { h = hash_merge(h, hash_node(*x)); }
    h
}
pub fn dump_node(out: &mut String, n: NodePtr) {
    if n.is_null() { out.push_str("null"); return; }
    (node_kind(n).dumper)(out, n)
}
pub fn node_replace_child(parent: NodePtr, old: NodePtr, new: NodePtr) {
    (node_kind(parent).replacer)(parent, old, new)
}
/// SD type name for the subtree rooted at n ("Dyn" when it must stay dynamic).
pub fn specialize_node(sc: &mut SpecCtx, n: NodePtr) -> String {
    if n.is_null() { return "Dyn".to_string(); }
    let f = node_flags(n);
    if f & NF_NO_INLINE != 0 || (f & NF_SPECIALIZING != 0 && sc.reenter == 0) || f & NF_LAID == 0 { return "Dyn".to_string(); }
    // past the entry's node budget a child stays a dispatcher call (as in runtime/astro_code_store.c)
    if sc.budget == 0 { return "Dyn".to_string(); }
    sc.budget -= 1;
    node_set_flags(n, f | NF_SPECIALIZING);
    let t = (node_kind(n).specializer)(sc, n);
    node_set_flags(n, node_flags(n) & !NF_SPECIALIZING);
    t
}
/// specialize_node for a node being specialized already (a recursion target compiled into itself):
/// its subtree again; the copy's recursive sites see the target in sc.unrolled and call it instead.
/// `open` is by hash: n may be another node of the same shape, whose flag must not stay set (it would be Dyn
/// as an entry of its own, an SD that dispatches to itself).
pub fn specialize_open(sc: &mut SpecCtx, n: NodePtr) -> String {
    let was = node_flags(n) & NF_SPECIALIZING;
    sc.reenter += 1;
    let t = specialize_node(sc, n);
    sc.reenter -= 1;
    node_set_flags(n, node_flags(n) & !NF_SPECIALIZING | was);
    t
}
/// Specialize n as a public entry: an exported `SD_<hash>` with the dispatcher's signature.
pub fn specialize_entry(sc: &mut SpecCtx, n: NodePtr) -> String {
    let fname = format!("SD_{:016x}", sc.entry_name(hash_node(n)));
    if sc.emitted.contains(&fname) || !node_laid(n) { return fname; }
    // too many holes: not baked, the entry stays on the interpreter (as in runtime/astro_code_store.c)
    if nholes_node(n) > ASTRO_SD_MAX_HOLES { sc.emitted.insert(fname.clone()); return fname; }
    sc.holes.clear();
    sc.begin_entry(n as usize, hash_node(n));
    sc.tag = rec_tag(sc, n);
    sc.budget = ASTRO_SPEC_NODE_BUDGET + 1;   // the entry itself is not counted
    let t = specialize_node(sc, n);
    let p = sc.rec_suffix(hash_node(n));
    let s = format!("S_{:016x}{}{}", hash_node(n), sc.tag, p);
    if sc.emitted.contains(&format!("R_{:016x}{}{}", hash_node(n), sc.tag, p)) && !sc.emitted.contains(&s) {
        // n calls itself: its one body is S_<hash>::run (R_ calls it directly); SD_ passes the spec-in value on
        specialize_run(sc, &s, &t);
        sc.out.push_str(&format!("#[no_mangle]
pub fn {}(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {{ {}::run(c, n, fp, crate::vm::CallArgs::load(c).pass()) }}
", fname, s));
    } else {
        sc.out.push_str(&format!("#[no_mangle]
pub fn {}(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {{ <{} as Disp>::call(c, n, fp) }}
", fname, t));
    }
    // binding descriptor: (offset from n, size) of each bound operand the entry reads
    if !sc.holes.is_empty() {
        let d: Vec<String> = sc.holes.iter().map(|&(p, sz)| format!("{},{}", p - n as usize, sz)).collect();
        sc.out.push_str(&format!("#[no_mangle]
pub static {}_HOLES: [u32; {}] = [{}];
", fname, 2 * d.len(), d.join(",")));
    }
    sc.begin_entry(0, 0);
    sc.emitted.insert(fname.clone());
    fname
}
/// R_ / S_ suffix of q: its own profile (what its body bakes), not the entry's: entries reaching q share them.
pub fn rec_tag(sc: &mut SpecCtx, q: NodePtr) -> String {
    if !sc.profiled { return String::new(); }
    let h = *sc.own.entry(q as usize).or_insert_with(|| hash_merge(hash_node(q), profile_node(&mut ProfCtx::new(), q)));
    format!("_{:016x}", h)
}
/// A call from inside the specialization of q to q (recursion): `R_<hash>`, a direct call of
/// `S_<hash>::run`, q's entry taking the spec-in value as a parameter (specialize_entry / _finish emit it).
pub fn specialize_rec(sc: &mut SpecCtx, q: NodePtr) -> String {
    let h = hash_node(q);
    let p = sc.rec_suffix(h);
    // P calls the bound entry's own body (S_<hash>P): the entry's suffix
    let tag = if p.is_empty() { rec_tag(sc, q) } else { sc.tag.clone() };
    let name = format!("R_{:016x}{}{}", h, tag, p);
    if !p.is_empty() {
        // the entry's patched body (S_<hash>P::run) holds the values of the one node it was bound to
        if sc.emitted.insert(name.clone()) {
            sc.out.push_str(&format!("pub struct {0};\nimpl Disp for {0} {{\n    #[inline(always)]\n    fn call(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {{ crate::vm::native_check(c)?; if n as usize == &raw const ASTRUST_ROOT as usize {{ S_{1:016x}{2}P::run(c, n, fp, crate::vm::CallArgs::load(c).pass()) }} else {{ std::hint::cold_path(); <Dyn as Disp>::call(c, n, fp) }} }}\n    #[inline(always)]\n    fn spec(c: &mut Ctx, n: NodePtr, fp: Fp, a: CallArgs) -> RV {{ crate::vm::native_check(c)?; if n as usize == &raw const ASTRUST_ROOT as usize {{ S_{1:016x}{2}P::run(c, n, fp, a.pass()) }} else {{ std::hint::cold_path(); <Dyn as Disp>::spec(c, n, fp, a) }} }}\n}}\n", name, h, tag));
        }
        return name;
    }
    if sc.emitted.insert(name.clone()) {
        sc.rec.push((q as usize, tag.clone()));
        sc.out.push_str(&format!("pub struct {0};\nimpl Disp for {0} {{\n    #[inline(always)]\n    fn call(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV {{ crate::vm::native_check(c)?; S_{1:016x}{2}::run(c, n, fp, crate::vm::CallArgs::load(c).pass()) }}\n    #[inline(always)]\n    fn spec(c: &mut Ctx, n: NodePtr, fp: Fp, a: CallArgs) -> RV {{ crate::vm::native_check(c)?; S_{1:016x}{2}::run(c, n, fp, a.pass()) }}\n}}\n", name, h, tag));
    }
    name
}
fn specialize_run(sc: &mut SpecCtx, s: &str, t: &str) {
    sc.out.push_str(&format!("pub struct {0};\nimpl {0} {{\n    #[inline(never)]\n    pub fn run(c: &mut Ctx, n: NodePtr, fp: Fp, a: crate::vm::CallPass) -> RV {{ <{1} as Disp>::spec(c, n, fp, a.unpass()) }}\n}}\n", s, t));
    sc.emitted.insert(s.to_string());
}
/// After the entries: S_<hash>::run of the recursion targets whose SD_ was not the one to provide it.
pub fn specialize_finish(sc: &mut SpecCtx) {
    while let Some((q, tag)) = sc.rec.pop() {
        let q = q as NodePtr;
        let s = format!("S_{:016x}{}", hash_node(q), tag);
        if sc.emitted.contains(&s) { continue; }
        sc.budget = ASTRO_SPEC_NODE_BUDGET + 1;
        let t = specialize_node(sc, q);
        specialize_run(sc, &s, &t);
    }
}

/// A dispatcher as a type: `Dyn` calls through the node head, an SD type statically.
pub trait Disp {
    fn call(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV;
    /// call() across a speculation boundary (the embedder only speculates small callees, to a bounded depth).
    #[inline(always)]
    fn spec(c: &mut Ctx, n: NodePtr, fp: Fp, a: CallArgs) -> RV { a.store(c); Self::call(c, n, fp) }
    #[inline(always)]
    fn test(c: &mut Ctx, n: NodePtr, fp: Fp) -> Result<bool, Esc> { Ok(Self::call(c, n, fp)?.truthy()) }
}
/// A list of children: `DynList` loops over the heads, an SD list type is unrolled.
pub trait DispList {
    fn len(ns: NodeList) -> usize;
    fn nth(c: &mut Ctx, ns: NodeList, i: usize, fp: Fp) -> RV;
    /// Every child in order, its result to f (EVAL_EACH!).
    fn each<F: FnMut(&mut Ctx, usize, Value) -> Result<(), Esc>>(c: &mut Ctx, ns: NodeList, fp: Fp, f: F) -> Result<(), Esc>;
}
pub struct Dyn;
impl Disp for Dyn {
    #[inline(always)]
    fn call(c: &mut Ctx, n: NodePtr, fp: Fp) -> RV { node_dispatcher(n)(c, n, fp) }
}
pub struct DynList;
impl DispList for DynList {
    #[inline(always)] fn len(ns: NodeList) -> usize { ns.len() }
    #[inline(always)]
    fn nth(c: &mut Ctx, ns: NodeList, i: usize, fp: Fp) -> RV {
        let x = ns[i];
        node_dispatcher(x)(c, x, fp)
    }
    #[inline(always)]
    fn each<F: FnMut(&mut Ctx, usize, Value) -> Result<(), Esc>>(c: &mut Ctx, ns: NodeList, fp: Fp, mut f: F) -> Result<(), Esc> {
        // the first ones in a row, as ASTroGen's per-arity dispatchers (short lists are the common case)
        if ns.len() > 0 { let x = ns[0]; let r = node_dispatcher(x)(c, x, fp)?; f(c, 0, r)?; }
        if ns.len() > 1 { let x = ns[1]; let r = node_dispatcher(x)(c, x, fp)?; f(c, 1, r)?; }
        if ns.len() > 2 { let x = ns[2]; let r = node_dispatcher(x)(c, x, fp)?; f(c, 2, r)?; }
        for i in 3..ns.len() {
            let x = ns[i];
            let r = node_dispatcher(x)(c, x, fp)?;
            f(c, i, r)?;
        }
        Ok(())
    }
}

// ---- what a body gets for a lazy child ----------------------------------------------------------------------
// The body is copied from node.def as written; a lazy child reaches it as a handle (the node, or the list, and the
// glue's common args) over the dispatcher type, and EVAL_ARG! etc. are plain macros calling the handle's methods.
/// A lazy child (x: NODE).
pub struct Lazy<D: Disp> { pub n: NodePtr, pub fp: Fp, _d: std::marker::PhantomData<D> }
impl<D: Disp> Clone for Lazy<D> { #[inline(always)] fn clone(&self) -> Self { *self } }
impl<D: Disp> Copy for Lazy<D> {}
impl<D: Disp> Lazy<D> {
    #[inline(always)]
    pub fn new(n: NodePtr, fp: Fp) -> Self { Lazy { n, fp, _d: std::marker::PhantomData } }
    /// The node itself, for an out-of-line helper that dispatches it its own way.
    #[inline(always)]
    pub fn node(&self) -> NodePtr { self.n }
    /// With the common args of the glue.
    #[inline(always)]
    pub fn call(&self, c: &mut Ctx) -> RV { D::call(c, self.n, self.fp) }
    /// With common args of the body's own.
    #[inline(always)]
    pub fn call_with(&self, c: &mut Ctx, fp: Fp) -> RV { D::call(c, self.n, fp) }
    #[inline(always)]
    pub fn spec(&self, c: &mut Ctx, n: NodePtr, fp: Fp, a: CallArgs) -> RV { D::spec(c, n, fp, a) }
    #[inline(always)]
    pub fn test(&self, c: &mut Ctx) -> Result<bool, Esc> { D::test(c, self.n, self.fp) }
}
/// A speculated callee (x@spec: NODE): its hash, 0 in the interpreter; the node is given to spec().
pub struct LazySpec<D: Disp> { pub hash: u64, _d: std::marker::PhantomData<D> }
impl<D: Disp> Clone for LazySpec<D> { #[inline(always)] fn clone(&self) -> Self { *self } }
impl<D: Disp> Copy for LazySpec<D> {}
impl<D: Disp> LazySpec<D> {
    #[inline(always)]
    pub fn new(hash: u64) -> Self { LazySpec { hash, _d: std::marker::PhantomData } }
    #[inline(always)]
    pub fn spec_hash(&self) -> u64 { self.hash }
    #[inline(always)]
    pub fn spec(&self, c: &mut Ctx, n: NodePtr, fp: Fp, a: CallArgs) -> RV { D::spec(c, n, fp, a) }
}
/// A list of lazy children (xs: NODES).
pub struct LazyList<L: DispList> { pub ns: NodeList, pub fp: Fp, _l: std::marker::PhantomData<L> }
impl<L: DispList> Clone for LazyList<L> { #[inline(always)] fn clone(&self) -> Self { *self } }
impl<L: DispList> Copy for LazyList<L> {}
impl<L: DispList> LazyList<L> {
    #[inline(always)]
    pub fn new(ns: NodeList, fp: Fp) -> Self { LazyList { ns, fp, _l: std::marker::PhantomData } }
    #[inline(always)]
    pub fn len(&self) -> usize { L::len(self.ns) }
    #[inline(always)]
    pub fn nth(&self, c: &mut Ctx, i: usize) -> RV { L::nth(c, self.ns, i, self.fp) }
    #[inline(always)]
    pub fn nth_with(&self, c: &mut Ctx, i: usize, fp: Fp) -> RV { L::nth(c, self.ns, i, fp) }
    /// Every child in order, its result to f.
    #[inline(always)]
    pub fn each<F: FnMut(&mut Ctx, usize, Value) -> Result<(), Esc>>(&self, c: &mut Ctx, f: F) -> Result<(), Esc> { L::each(c, self.ns, self.fp, f) }
}
#[allow(unused_macros)] macro_rules! EVAL_ARG { ($c:expr, $x:expr) => { $x.call($c) }; ($c:expr, $x:expr, $($e:expr),+) => { $x.call_with($c, $($e),+) }; }
#[allow(unused_macros)] macro_rules! EVAL_NTH { ($c:expr, $xs:expr, $i:expr) => { $xs.nth($c, $i) }; ($c:expr, $xs:expr, $i:expr, $($e:expr),+) => { $xs.nth_with($c, $i, $($e),+) }; }
#[allow(unused_macros)] macro_rules! EVAL_LEN { ($xs:expr) => { $xs.len() }; }
#[allow(unused_macros)] macro_rules! EVAL_EACH { ($c:expr, $xs:expr, $f:expr) => { $xs.each($c, $f) }; }
#[allow(unused_macros)] macro_rules! EVAL_TEST { ($c:expr, $x:expr) => { $x.test($c) }; }
#[allow(unused_macros)] macro_rules! EVAL_SPEC { ($c:expr, $x:expr, $($e:expr),+) => { $x.spec($c, $($e),+) }; }
#[allow(unused_macros)] macro_rules! SPEC_HASH { ($x:expr) => { $x.spec_hash() }; }
#[allow(unused_imports)] pub(crate) use {EVAL_ARG, EVAL_NTH, EVAL_LEN, EVAL_EACH, EVAL_TEST, EVAL_SPEC, SPEC_HASH};

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_internal_struct {

}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_self_struct {

}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_lit_struct {
    pub v: Value,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_float_struct {
    pub v: f64,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_str_struct {
    pub s: Str,
    pub enc: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_str_chilled_struct {
    pub s: Str,
    pub enc: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_str_frozen_struct {
    pub s: Str,
    pub enc: u32,
    pub lc: LitCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_str_freeze_lit_struct {
    pub s: Str,
    pub enc: u32,
    pub um: u32,
    pub lc: LitCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_dstr_struct {
    pub parts: NodeList,
    pub enc: u32,
    pub cap: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_dsym_struct {
    pub s: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_regexp_struct {
    pub src: Str,
    pub opts: u32,
    pub lc: LitCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_regexp_dyn_struct {
    pub src: NodePtr,
    pub opts: u32,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_regexp_once_struct {
    pub src: NodePtr,
    pub opts: u32,
    pub lc: LitCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_bignum_struct {
    pub digits: Str,
    pub lc: LitCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_rational_struct {
    pub num: NodePtr,
    pub den: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_imaginary_struct {
    pub im: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_end_block_struct {
    pub blk: IseqRef,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_ary_lit_struct {
    pub elems: NodeList,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_ary_build_struct {
    pub elems: NodeList,
    pub kinds: Str,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_hash_struct {
    pub items: NodeList,
    pub kinds: Str,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_range_new_struct {
    pub rbegin: NodePtr,
    pub rend: NodePtr,
    pub exclude_end: bool,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_range_lit_struct {
    pub rbegin: Value,
    pub rend: Value,
    pub exclude_end: bool,
    pub lc: LitCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_lvar_get_struct {
    pub idx: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_lvar_set_struct {
    pub idx: u32,
    pub val: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_dvar_get_struct {
    pub hops: u32,
    pub idx: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_dvar_set_struct {
    pub hops: u32,
    pub idx: u32,
    pub val: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_ivar_get_struct {
    pub name: Sym,
    pub ic: IvarCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_ivar_set_struct {
    pub name: Sym,
    pub val: NodePtr,
    pub ic: IvarCache,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_ivar_arith_struct {
    pub name: Sym,
    pub sub: bool,
    pub rhs: NodePtr,
    pub ic: IvarCache,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_gvar_get_struct {
    pub name: Sym,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_gvar_set_struct {
    pub name: Sym,
    pub val: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_cvar_get_struct {
    pub name: Sym,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_cvar_set_struct {
    pub name: Sym,
    pub val: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_const_struct {
    pub name: Sym,
    pub cc: ConstCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_const_path_struct {
    pub parent: NodePtr,
    pub name: Sym,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_top_const_struct {
    pub name: Sym,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_const_set_struct {
    pub name: Sym,
    pub val: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_const_set_on_struct {
    pub parent: NodePtr,
    pub name: Sym,
    pub val: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_errinfo_struct {

}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_nth_ref_struct {
    pub nth: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_backref_struct {
    pub kind: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_block_struct {
    pub stmts: NodeList,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_line_struct {
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_trace_struct {
    pub ev: u32,
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_poll_struct {
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_cov_struct {
    pub id: u32,
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_if_struct {
    pub cond: NodePtr,
    pub then_b: NodePtr,
    pub else_b: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_nil_guard_struct {
    pub cond: NodePtr,
    pub body: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_and_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_or_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_newarray_minmax_struct {
    pub a: NodePtr,
    pub mx: u32,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_not_struct {
    pub v: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_while_struct {
    pub cond: NodePtr,
    pub body: NodePtr,
    pub negate: bool,
    pub poll: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_post_while_struct {
    pub cond: NodePtr,
    pub body: NodePtr,
    pub negate: bool,
    pub poll: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_while_sp_struct {
    pub cond: NodePtr,
    pub body: NodePtr,
    pub negate: bool,
    pub poll: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_post_while_sp_struct {
    pub cond: NodePtr,
    pub body: NodePtr,
    pub negate: bool,
    pub poll: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_loop_break_struct {
    pub v: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_loop_next_struct {
    pub v: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_block_break_struct {
    pub v: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_next_struct {
    pub v: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_return_struct {
    pub v: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_retry_struct {

}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_redo_struct {

}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_rescue_struct {
    pub body: NodePtr,
    pub clauses: NodeList,
    pub else_b: NodePtr,
    pub has_else: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_resbody_struct {
    pub classes: NodeList,
    pub kinds: Str,
    pub assign: NodePtr,
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_ensure_struct {
    pub body: NodePtr,
    pub ens: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_when_struct {
    pub subj_slot: u32,
    pub pats: NodeList,
    pub kinds: Str,
    pub cc: CallCache,
    pub km: KindMemo,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_when_lit_struct {
    pub subj_slot: u32,
    pub v: Value,
    pub cc: CallCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_defined_struct {
    pub kind: u32,
    pub name: Sym,
    pub recv: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_call_struct {
    pub recv: NodePtr,
    pub args: NodeList,
    pub mid: Sym,
    pub flags: u32,
    pub cc: CallCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_call_blk_struct {
    pub recv: NodePtr,
    pub args: NodeList,
    pub mid: Sym,
    pub flags: u32,
    pub blk: IseqRef,
    pub cc: CallCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_call_kw_struct {
    pub recv: NodePtr,
    pub args: NodeList,
    pub mid: Sym,
    pub flags: u32,
    pub ci: CiRef,
    pub cc: CallCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_call_x_struct {
    pub recv: NodePtr,
    pub args: NodeList,
    pub mid: Sym,
    pub flags: u32,
    pub ci: CiRef,
    pub cc: CallCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_send_sym_struct {
    pub recv: NodePtr,
    pub smid: Sym,
    pub call: NodePtr,
    pub general: NodePtr,
    pub g: SendGuard,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_attrasgn_struct {
    pub recv: NodePtr,
    pub args: NodeList,
    pub mid: Sym,
    pub flags: u32,
    pub cc: CallCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_super_struct {
    pub args: NodeList,
    pub ci: CiRef,
    pub zsuper: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_yield_struct {
    pub args: NodeList,
    pub yc: YieldCache,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_yield_x_struct {
    pub args: NodeList,
    pub ci: CiRef,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_block_given_struct {

}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_lambda_struct {
    pub blk: IseqRef,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_plus_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_minus_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_mul_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_div_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_pow_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_mod_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_lt_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_le_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_gt_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_ge_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_eq_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_neq_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_ltlt_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_gtgt_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_xor_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_and_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_or_struct {
    pub lhs: NodePtr,
    pub rhs: NodePtr,
    pub cc: OpCc,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_aref_struct {
    pub recv: NodePtr,
    pub idx: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_opt_aset_struct {
    pub recv: NodePtr,
    pub idx: NodePtr,
    pub val: NodePtr,
    pub cc: OpCc,
    pub tf: TyFb,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_method_entry_struct {
    pub nlocals: u32,
    pub nfill: u32,
    pub nparams: u32,
    pub flags: u32,
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_block_entry_struct {
    pub nlocals: u32,
    pub nfill: u32,
    pub nparams: u32,
    pub flags: u32,
    pub body: NodePtr,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_def_struct {
    pub mid: Sym,
    pub body: IseqRef,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_singleton_def_struct {
    pub recv: NodePtr,
    pub mid: Sym,
    pub body: IseqRef,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_class_struct {
    pub cpath: NodePtr,
    pub name: Sym,
    pub superclass: NodePtr,
    pub body: IseqRef,
    pub has_cpath: bool,
    pub has_super: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_module_struct {
    pub cpath: NodePtr,
    pub name: Sym,
    pub body: IseqRef,
    pub has_cpath: bool,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_sclass_struct {
    pub recv: NodePtr,
    pub body: IseqRef,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_alias_struct {
    pub newname: NodePtr,
    pub oldname: NodePtr,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_gvar_alias_struct {
    pub newname: Sym,
    pub oldname: Sym,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_undef_struct {
    pub names: NodeList,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_masgn_struct {
    pub rhs: NodePtr,
    pub tmp: u32,
    pub keep: u32,
    pub targets: NodeList,
    pub splat_rhs: bool,
    pub kslot: u16,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_masgn_elem_struct {
    pub tmp: u32,
    pub idx: u32,
    pub kind: u32,
    pub post: u32,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_unsupported_struct {
    pub what: Str,
}

#[allow(non_camel_case_types)]
#[repr(C)]
pub struct node_special_struct {
    pub kind: u32,
    pub arg: NodePtr,
}

#[allow(non_snake_case)]
pub fn ALLOC_node_internal() -> NodePtr {
    node_allocate_with(&KIND_node_internal, node_internal_struct {  }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_self() -> NodePtr {
    node_allocate_with(&KIND_node_self, node_self_struct {  }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_lit(v: Value) -> NodePtr {
    node_allocate_with(&KIND_node_lit, node_lit_struct { v }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_float(v: f64) -> NodePtr {
    node_allocate_with(&KIND_node_float, node_float_struct { v }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_str(s: Str, enc: u32) -> NodePtr {
    node_allocate_with(&KIND_node_str, node_str_struct { s, enc }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_str_chilled(s: Str, enc: u32) -> NodePtr {
    node_allocate_with(&KIND_node_str_chilled, node_str_chilled_struct { s, enc }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_str_frozen(s: Str, enc: u32) -> NodePtr {
    node_allocate_with(&KIND_node_str_frozen, node_str_frozen_struct { s, enc, lc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_str_freeze_lit(s: Str, enc: u32, um: u32) -> NodePtr {
    node_allocate_with(&KIND_node_str_freeze_lit, node_str_freeze_lit_struct { s, enc, um, lc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_dstr(parts: NodeList, enc: u32, cap: u32) -> NodePtr {
    node_allocate_with(&KIND_node_dstr, node_dstr_struct { parts, enc, cap }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_dsym(s: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_dsym, node_dsym_struct { s, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_regexp(src: Str, opts: u32) -> NodePtr {
    node_allocate_with(&KIND_node_regexp, node_regexp_struct { src, opts, lc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_regexp_dyn(src: NodePtr, opts: u32) -> NodePtr {
    node_allocate_with(&KIND_node_regexp_dyn, node_regexp_dyn_struct { src, opts, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_regexp_once(src: NodePtr, opts: u32) -> NodePtr {
    node_allocate_with(&KIND_node_regexp_once, node_regexp_once_struct { src, opts, lc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_bignum(digits: Str) -> NodePtr {
    node_allocate_with(&KIND_node_bignum, node_bignum_struct { digits, lc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_rational(num: NodePtr, den: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_rational, node_rational_struct { num, den, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_imaginary(im: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_imaginary, node_imaginary_struct { im, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_end_block(blk: IseqRef) -> NodePtr {
    node_allocate_with(&KIND_node_end_block, node_end_block_struct { blk }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_ary_lit(elems: NodeList) -> NodePtr {
    node_allocate_with(&KIND_node_ary_lit, node_ary_lit_struct { elems }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_ary_build(elems: NodeList, kinds: Str) -> NodePtr {
    node_allocate_with(&KIND_node_ary_build, node_ary_build_struct { elems, kinds }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_hash(items: NodeList, kinds: Str) -> NodePtr {
    node_allocate_with(&KIND_node_hash, node_hash_struct { items, kinds }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_range_new(rbegin: NodePtr, rend: NodePtr, exclude_end: bool) -> NodePtr {
    node_allocate_with(&KIND_node_range_new, node_range_new_struct { rbegin, rend, exclude_end, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_range_lit(rbegin: Value, rend: Value, exclude_end: bool) -> NodePtr {
    node_allocate_with(&KIND_node_range_lit, node_range_lit_struct { rbegin, rend, exclude_end, lc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_lvar_get(idx: u32) -> NodePtr {
    node_allocate_with(&KIND_node_lvar_get, node_lvar_get_struct { idx }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_lvar_set(idx: u32, val: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_lvar_set, node_lvar_set_struct { idx, val, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_dvar_get(hops: u32, idx: u32) -> NodePtr {
    node_allocate_with(&KIND_node_dvar_get, node_dvar_get_struct { hops, idx }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_dvar_set(hops: u32, idx: u32, val: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_dvar_set, node_dvar_set_struct { hops, idx, val, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_ivar_get(name: Sym) -> NodePtr {
    node_allocate_with(&KIND_node_ivar_get, node_ivar_get_struct { name, ic: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_ivar_set(name: Sym, val: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_ivar_set, node_ivar_set_struct { name, val, ic: Default::default(), kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_ivar_arith(name: Sym, sub: bool, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_ivar_arith, node_ivar_arith_struct { name, sub, rhs, ic: Default::default(), cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_gvar_get(name: Sym) -> NodePtr {
    node_allocate_with(&KIND_node_gvar_get, node_gvar_get_struct { name }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_gvar_set(name: Sym, val: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_gvar_set, node_gvar_set_struct { name, val, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_cvar_get(name: Sym) -> NodePtr {
    node_allocate_with(&KIND_node_cvar_get, node_cvar_get_struct { name }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_cvar_set(name: Sym, val: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_cvar_set, node_cvar_set_struct { name, val, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_const(name: Sym, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_const, node_const_struct { name, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_const_path(parent: NodePtr, name: Sym, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_const_path, node_const_path_struct { parent, name, kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_top_const(name: Sym, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_top_const, node_top_const_struct { name }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_const_set(name: Sym, val: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_const_set, node_const_set_struct { name, val, kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_const_set_on(parent: NodePtr, name: Sym, val: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_const_set_on, node_const_set_on_struct { parent, name, val, kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_errinfo() -> NodePtr {
    node_allocate_with(&KIND_node_errinfo, node_errinfo_struct {  }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_nth_ref(nth: u32) -> NodePtr {
    node_allocate_with(&KIND_node_nth_ref, node_nth_ref_struct { nth }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_backref(kind: u32) -> NodePtr {
    node_allocate_with(&KIND_node_backref, node_backref_struct { kind }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_block(stmts: NodeList) -> NodePtr {
    node_allocate_with(&KIND_node_block, node_block_struct { stmts }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_line(line: u32, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_line, node_line_struct { body }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_trace(ev: u32, line: u32, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_trace, node_trace_struct { ev, body }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_poll(line: u32, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_poll, node_poll_struct { body }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_cov(id: u32, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_cov, node_cov_struct { id, body }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_if(cond: NodePtr, then_b: NodePtr, else_b: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_if, node_if_struct { cond, then_b, else_b }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_nil_guard(cond: NodePtr, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_nil_guard, node_nil_guard_struct { cond, body, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_and(lhs: NodePtr, rhs: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_and, node_and_struct { lhs, rhs }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_or(lhs: NodePtr, rhs: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_or, node_or_struct { lhs, rhs }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_newarray_minmax(a: NodePtr, mx: u32, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_newarray_minmax, node_newarray_minmax_struct { a, mx, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_not(v: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_opt_not, node_opt_not_struct { v, cc: Default::default(), kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_while(cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_while, node_while_struct { cond, body, negate, poll }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_post_while(cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_post_while, node_post_while_struct { cond, body, negate, poll }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_while_sp(cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_while_sp, node_while_sp_struct { cond, body, negate, poll }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_post_while_sp(cond: NodePtr, body: NodePtr, negate: bool, poll: bool, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_post_while_sp, node_post_while_sp_struct { cond, body, negate, poll }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_loop_break(v: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_loop_break, node_loop_break_struct { v, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_loop_next(v: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_loop_next, node_loop_next_struct { v, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_block_break(v: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_block_break, node_block_break_struct { v, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_next(v: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_next, node_next_struct { v, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_return(v: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_return, node_return_struct { v, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_retry() -> NodePtr {
    node_allocate_with(&KIND_node_retry, node_retry_struct {  }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_redo() -> NodePtr {
    node_allocate_with(&KIND_node_redo, node_redo_struct {  }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_rescue(body: NodePtr, clauses: NodeList, else_b: NodePtr, has_else: bool) -> NodePtr {
    node_allocate_with(&KIND_node_rescue, node_rescue_struct { body, clauses, else_b, has_else }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_resbody(classes: NodeList, kinds: Str, assign: NodePtr, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_resbody, node_resbody_struct { classes, kinds, assign, body }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_ensure(body: NodePtr, ens: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_ensure, node_ensure_struct { body, ens }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_when(subj_slot: u32, pats: NodeList, kinds: Str, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_when, node_when_struct { subj_slot, pats, kinds, cc: Default::default(), km: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_when_lit(subj_slot: u32, v: Value, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_when_lit, node_when_lit_struct { subj_slot, v, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_defined(kind: u32, name: Sym, recv: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_defined, node_defined_struct { kind, name, recv }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_call(recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_call, node_call_struct { recv, args, mid, flags, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_call_blk(recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: u32, blk: IseqRef) -> NodePtr {
    node_allocate_with(&KIND_node_call_blk, node_call_blk_struct { recv, args, mid, flags, blk, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_call_kw(recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: u32, ci: CiRef) -> NodePtr {
    node_allocate_with(&KIND_node_call_kw, node_call_kw_struct { recv, args, mid, flags, ci, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_call_x(recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: u32, ci: CiRef) -> NodePtr {
    node_allocate_with(&KIND_node_call_x, node_call_x_struct { recv, args, mid, flags, ci, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_send_sym(recv: NodePtr, smid: Sym, call: NodePtr, general: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_send_sym, node_send_sym_struct { recv, smid, call, general, g: Default::default(), kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_attrasgn(recv: NodePtr, args: NodeList, mid: Sym, flags: u32, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_attrasgn, node_attrasgn_struct { recv, args, mid, flags, cc: Default::default() }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_super(args: NodeList, line: u32, ci: CiRef, zsuper: bool) -> NodePtr {
    node_allocate_with(&KIND_node_super, node_super_struct { args, ci, zsuper }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_yield(args: NodeList) -> NodePtr {
    node_allocate_with(&KIND_node_yield, node_yield_struct { args, yc: Default::default() }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_yield_x(args: NodeList, ci: CiRef) -> NodePtr {
    node_allocate_with(&KIND_node_yield_x, node_yield_x_struct { args, ci }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_block_given() -> NodePtr {
    node_allocate_with(&KIND_node_block_given, node_block_given_struct {  }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_lambda(blk: IseqRef) -> NodePtr {
    node_allocate_with(&KIND_node_lambda, node_lambda_struct { blk }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_plus(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_plus, node_opt_plus_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_minus(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_minus, node_opt_minus_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_mul(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_mul, node_opt_mul_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_div(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_div, node_opt_div_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_pow(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_pow, node_opt_pow_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_mod(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_mod, node_opt_mod_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_lt(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_lt, node_opt_lt_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_le(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_le, node_opt_le_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_gt(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_gt, node_opt_gt_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_ge(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_ge, node_opt_ge_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_eq(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_eq, node_opt_eq_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_neq(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_neq, node_opt_neq_struct { lhs, rhs, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_ltlt(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_ltlt, node_opt_ltlt_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_gtgt(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_gtgt, node_opt_gtgt_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_xor(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_xor, node_opt_xor_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_and(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_and, node_opt_and_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_or(lhs: NodePtr, rhs: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_or, node_opt_or_struct { lhs, rhs, cc: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_aref(recv: NodePtr, idx: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_aref, node_opt_aref_struct { recv, idx, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_opt_aset(recv: NodePtr, idx: NodePtr, val: NodePtr, line: u32) -> NodePtr {
    node_allocate_with(&KIND_node_opt_aset, node_opt_aset_struct { recv, idx, val, cc: Default::default(), tf: Default::default(), kslot: 0 }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_method_entry(nlocals: u32, nfill: u32, nparams: u32, flags: u32, line: u32, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_method_entry, node_method_entry_struct { nlocals, nfill, nparams, flags, body }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_block_entry(nlocals: u32, nfill: u32, nparams: u32, flags: u32, line: u32, body: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_block_entry, node_block_entry_struct { nlocals, nfill, nparams, flags, body }, |h| { h.line = line; })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_def(mid: Sym, body: IseqRef) -> NodePtr {
    node_allocate_with(&KIND_node_def, node_def_struct { mid, body }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_singleton_def(recv: NodePtr, mid: Sym, body: IseqRef) -> NodePtr {
    node_allocate_with(&KIND_node_singleton_def, node_singleton_def_struct { recv, mid, body, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_class(cpath: NodePtr, name: Sym, superclass: NodePtr, body: IseqRef, has_cpath: bool, has_super: bool) -> NodePtr {
    node_allocate_with(&KIND_node_class, node_class_struct { cpath, name, superclass, body, has_cpath, has_super }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_module(cpath: NodePtr, name: Sym, body: IseqRef, has_cpath: bool) -> NodePtr {
    node_allocate_with(&KIND_node_module, node_module_struct { cpath, name, body, has_cpath }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_sclass(recv: NodePtr, body: IseqRef) -> NodePtr {
    node_allocate_with(&KIND_node_sclass, node_sclass_struct { recv, body, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_alias(newname: NodePtr, oldname: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_alias, node_alias_struct { newname, oldname, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_gvar_alias(newname: Sym, oldname: Sym) -> NodePtr {
    node_allocate_with(&KIND_node_gvar_alias, node_gvar_alias_struct { newname, oldname }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_undef(names: NodeList) -> NodePtr {
    node_allocate_with(&KIND_node_undef, node_undef_struct { names }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_masgn(rhs: NodePtr, tmp: u32, keep: u32, targets: NodeList, splat_rhs: bool) -> NodePtr {
    node_allocate_with(&KIND_node_masgn, node_masgn_struct { rhs, tmp, keep, targets, splat_rhs, kslot: 0 }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_masgn_elem(tmp: u32, idx: u32, kind: u32, post: u32) -> NodePtr {
    node_allocate_with(&KIND_node_masgn_elem, node_masgn_elem_struct { tmp, idx, kind, post }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_unsupported(what: Str) -> NodePtr {
    node_allocate_with(&KIND_node_unsupported, node_unsupported_struct { what }, |_| { })
}

#[allow(non_snake_case)]
pub fn ALLOC_node_special(kind: u32, arg: NodePtr) -> NodePtr {
    node_allocate_with(&KIND_node_special, node_special_struct { kind, arg }, |_| { })
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_internal(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_internal_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_self(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_self_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_lit(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_lit_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_float(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_float_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_str(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_str_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_str_chilled(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_str_chilled_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_str_frozen(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_str_frozen_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_str_freeze_lit(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_str_freeze_lit_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_dstr(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_dstr_struct>(n);
    if own { let mut l = u.parts.to_vec(); for x in l.iter_mut() { f(x); } u.parts = Box::leak(l.into_boxed_slice()); } else { for &x in u.parts.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_dsym(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_dsym_struct>(n);
    f(&mut u.s);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_regexp(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_regexp_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_regexp_dyn(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_regexp_dyn_struct>(n);
    f(&mut u.src);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_regexp_once(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_regexp_once_struct>(n);
    f(&mut u.src);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_bignum(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_bignum_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_rational(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_rational_struct>(n);
    f(&mut u.num);
    f(&mut u.den);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_imaginary(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_imaginary_struct>(n);
    f(&mut u.im);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_end_block(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_end_block_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_ary_lit(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_ary_lit_struct>(n);
    if own { let mut l = u.elems.to_vec(); for x in l.iter_mut() { f(x); } u.elems = Box::leak(l.into_boxed_slice()); } else { for &x in u.elems.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_ary_build(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_ary_build_struct>(n);
    if own { let mut l = u.elems.to_vec(); for x in l.iter_mut() { f(x); } u.elems = Box::leak(l.into_boxed_slice()); } else { for &x in u.elems.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_hash(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_hash_struct>(n);
    if own { let mut l = u.items.to_vec(); for x in l.iter_mut() { f(x); } u.items = Box::leak(l.into_boxed_slice()); } else { for &x in u.items.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_range_new(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_range_new_struct>(n);
    f(&mut u.rbegin);
    f(&mut u.rend);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_range_lit(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_range_lit_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_lvar_get(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_lvar_get_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_lvar_set(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_lvar_set_struct>(n);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_dvar_get(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_dvar_get_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_dvar_set(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_dvar_set_struct>(n);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_ivar_get(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_ivar_get_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_ivar_set(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_ivar_set_struct>(n);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_ivar_arith(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_ivar_arith_struct>(n);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_gvar_get(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_gvar_get_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_gvar_set(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_gvar_set_struct>(n);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_cvar_get(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_cvar_get_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_cvar_set(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_cvar_set_struct>(n);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_const(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_const_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_const_path(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_const_path_struct>(n);
    f(&mut u.parent);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_top_const(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_top_const_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_const_set(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_const_set_struct>(n);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_const_set_on(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_const_set_on_struct>(n);
    f(&mut u.parent);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_errinfo(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_errinfo_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_nth_ref(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_nth_ref_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_backref(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_backref_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_block(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_block_struct>(n);
    if own { let mut l = u.stmts.to_vec(); for x in l.iter_mut() { f(x); } u.stmts = Box::leak(l.into_boxed_slice()); } else { for &x in u.stmts.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_line(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_line_struct>(n);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_trace(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_trace_struct>(n);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_poll(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_poll_struct>(n);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_cov(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_cov_struct>(n);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_if(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_if_struct>(n);
    f(&mut u.cond);
    f(&mut u.then_b);
    f(&mut u.else_b);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_nil_guard(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_nil_guard_struct>(n);
    f(&mut u.cond);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_and(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_and_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_or(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_or_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_newarray_minmax(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_newarray_minmax_struct>(n);
    f(&mut u.a);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_not(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_not_struct>(n);
    f(&mut u.v);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_while(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_while_struct>(n);
    f(&mut u.cond);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_post_while(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_post_while_struct>(n);
    f(&mut u.cond);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_while_sp(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_while_sp_struct>(n);
    f(&mut u.cond);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_post_while_sp(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_post_while_sp_struct>(n);
    f(&mut u.cond);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_loop_break(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_loop_break_struct>(n);
    f(&mut u.v);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_loop_next(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_loop_next_struct>(n);
    f(&mut u.v);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_block_break(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_block_break_struct>(n);
    f(&mut u.v);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_next(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_next_struct>(n);
    f(&mut u.v);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_return(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_return_struct>(n);
    f(&mut u.v);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_retry(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_retry_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_redo(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_redo_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_rescue(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_rescue_struct>(n);
    f(&mut u.body);
    if own { let mut l = u.clauses.to_vec(); for x in l.iter_mut() { f(x); } u.clauses = Box::leak(l.into_boxed_slice()); } else { for &x in u.clauses.iter() { f(&mut { x }); } }
    f(&mut u.else_b);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_resbody(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_resbody_struct>(n);
    if own { let mut l = u.classes.to_vec(); for x in l.iter_mut() { f(x); } u.classes = Box::leak(l.into_boxed_slice()); } else { for &x in u.classes.iter() { f(&mut { x }); } }
    f(&mut u.assign);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_ensure(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_ensure_struct>(n);
    f(&mut u.body);
    f(&mut u.ens);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_when(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_when_struct>(n);
    if own { let mut l = u.pats.to_vec(); for x in l.iter_mut() { f(x); } u.pats = Box::leak(l.into_boxed_slice()); } else { for &x in u.pats.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_when_lit(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_when_lit_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_defined(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_defined_struct>(n);
    f(&mut u.recv);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_call(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_call_struct>(n);
    f(&mut u.recv);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_call_blk(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_call_blk_struct>(n);
    f(&mut u.recv);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_call_kw(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_call_kw_struct>(n);
    f(&mut u.recv);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_call_x(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_call_x_struct>(n);
    f(&mut u.recv);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_send_sym(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_send_sym_struct>(n);
    f(&mut u.recv);
    f(&mut u.call);
    f(&mut u.general);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_attrasgn(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_attrasgn_struct>(n);
    f(&mut u.recv);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_super(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_super_struct>(n);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_yield(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_yield_struct>(n);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_yield_x(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_yield_x_struct>(n);
    if own { let mut l = u.args.to_vec(); for x in l.iter_mut() { f(x); } u.args = Box::leak(l.into_boxed_slice()); } else { for &x in u.args.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_block_given(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_block_given_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_lambda(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_lambda_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_plus(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_plus_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_minus(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_minus_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_mul(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_mul_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_div(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_div_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_pow(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_pow_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_mod(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_mod_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_lt(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_lt_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_le(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_le_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_gt(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_gt_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_ge(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_ge_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_eq(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_eq_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_neq(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_neq_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_ltlt(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_ltlt_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_gtgt(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_gtgt_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_xor(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_xor_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_and(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_and_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_or(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_or_struct>(n);
    f(&mut u.lhs);
    f(&mut u.rhs);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_aref(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_aref_struct>(n);
    f(&mut u.recv);
    f(&mut u.idx);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_opt_aset(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_opt_aset_struct>(n);
    f(&mut u.recv);
    f(&mut u.idx);
    f(&mut u.val);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_method_entry(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_method_entry_struct>(n);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_block_entry(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_block_entry_struct>(n);
    f(&mut u.body);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_def(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_def_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_singleton_def(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_singleton_def_struct>(n);
    f(&mut u.recv);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_class(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_class_struct>(n);
    f(&mut u.cpath);
    f(&mut u.superclass);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_module(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_module_struct>(n);
    f(&mut u.cpath);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_sclass(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_sclass_struct>(n);
    f(&mut u.recv);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_alias(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_alias_struct>(n);
    f(&mut u.newname);
    f(&mut u.oldname);
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_gvar_alias(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_gvar_alias_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_undef(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_undef_struct>(n);
    if own { let mut l = u.names.to_vec(); for x in l.iter_mut() { f(x); } u.names = Box::leak(l.into_boxed_slice()); } else { for &x in u.names.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_masgn(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_masgn_struct>(n);
    f(&mut u.rhs);
    if own { let mut l = u.targets.to_vec(); for x in l.iter_mut() { f(x); } u.targets = Box::leak(l.into_boxed_slice()); } else { for &x in u.targets.iter() { f(&mut { x }); } }
}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_masgn_elem(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_masgn_elem_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_unsupported(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_unsupported_struct>(n);

}

#[allow(non_snake_case, unused_variables)]
fn CHILDREN_node_special(n: NodePtr, own: bool, f: &mut dyn FnMut(&mut NodePtr)) {
    let u = node_u_mut::<node_special_struct>(n);
    f(&mut u.arg);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_internal(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_internal_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_self(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_self_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_lit(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_lit_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_float(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_float_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_str(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_str_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_str_chilled(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_str_chilled_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_str_frozen(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_str_frozen_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_str_freeze_lit(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_str_freeze_lit_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_dstr(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_dstr_struct>(n);

    for &x in u.parts.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_dsym(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_dsym_struct>(n);
    u.kslot = base as u16;
    f(u.s, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_regexp(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_regexp_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_regexp_dyn(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_regexp_dyn_struct>(n);
    u.kslot = base as u16;
    f(u.src, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_regexp_once(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_regexp_once_struct>(n);

    f(u.src, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_bignum(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_bignum_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_rational(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_rational_struct>(n);
    u.kslot = base as u16;
    f(u.num, base + 0);
    f(u.den, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_imaginary(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_imaginary_struct>(n);
    u.kslot = base as u16;
    f(u.im, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_end_block(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_end_block_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_ary_lit(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_ary_lit_struct>(n);

    for &x in u.elems.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_ary_build(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_ary_build_struct>(n);

    for &x in u.elems.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_hash(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_hash_struct>(n);

    for &x in u.items.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_range_new(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_range_new_struct>(n);
    u.kslot = base as u16;
    f(u.rbegin, base + 0);
    f(u.rend, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_range_lit(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_range_lit_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_lvar_get(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_lvar_get_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_lvar_set(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_lvar_set_struct>(n);
    u.kslot = base as u16;
    f(u.val, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_dvar_get(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_dvar_get_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_dvar_set(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_dvar_set_struct>(n);
    u.kslot = base as u16;
    f(u.val, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_ivar_get(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_ivar_get_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_ivar_set(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_ivar_set_struct>(n);
    u.kslot = base as u16;
    f(u.val, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_ivar_arith(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_ivar_arith_struct>(n);
    u.kslot = base as u16;
    f(u.rhs, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_gvar_get(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_gvar_get_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_gvar_set(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_gvar_set_struct>(n);
    u.kslot = base as u16;
    f(u.val, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_cvar_get(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_cvar_get_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_cvar_set(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_cvar_set_struct>(n);
    u.kslot = base as u16;
    f(u.val, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_const(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_const_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_const_path(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_const_path_struct>(n);
    u.kslot = base as u16;
    f(u.parent, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_top_const(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_top_const_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_const_set(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_const_set_struct>(n);
    u.kslot = base as u16;
    f(u.val, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_const_set_on(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_const_set_on_struct>(n);
    u.kslot = base as u16;
    f(u.parent, base + 0);
    f(u.val, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_errinfo(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_errinfo_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_nth_ref(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_nth_ref_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_backref(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_backref_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_block(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_block_struct>(n);

    for &x in u.stmts.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_line(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_line_struct>(n);

    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_trace(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_trace_struct>(n);

    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_poll(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_poll_struct>(n);

    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_cov(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_cov_struct>(n);

    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_if(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_if_struct>(n);

    f(u.cond, base + 0);
    f(u.then_b, base + 0);
    f(u.else_b, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_nil_guard(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_nil_guard_struct>(n);
    u.kslot = base as u16;
    f(u.cond, base + 0);
    f(u.body, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_and(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_and_struct>(n);

    f(u.lhs, base + 0);
    f(u.rhs, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_or(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_or_struct>(n);

    f(u.lhs, base + 0);
    f(u.rhs, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_newarray_minmax(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_newarray_minmax_struct>(n);
    u.kslot = base as u16;
    f(u.a, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_not(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_not_struct>(n);
    u.kslot = base as u16;
    f(u.v, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_while(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_while_struct>(n);

    f(u.cond, base + 0);
    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_post_while(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_post_while_struct>(n);

    f(u.cond, base + 0);
    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_while_sp(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_while_sp_struct>(n);

    f(u.cond, base + 0);
    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_post_while_sp(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_post_while_sp_struct>(n);

    f(u.cond, base + 0);
    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_loop_break(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_loop_break_struct>(n);
    u.kslot = base as u16;
    f(u.v, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_loop_next(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_loop_next_struct>(n);
    u.kslot = base as u16;
    f(u.v, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_block_break(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_block_break_struct>(n);
    u.kslot = base as u16;
    f(u.v, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_next(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_next_struct>(n);
    u.kslot = base as u16;
    f(u.v, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_return(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_return_struct>(n);
    u.kslot = base as u16;
    f(u.v, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_retry(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_retry_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_redo(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_redo_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_rescue(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_rescue_struct>(n);

    f(u.body, base + 0);
    for &x in u.clauses.iter() { f(x, base + 0); }
    f(u.else_b, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_resbody(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_resbody_struct>(n);

    for &x in u.classes.iter() { f(x, base + 0); }
    f(u.assign, base + 0);
    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_ensure(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_ensure_struct>(n);

    f(u.body, base + 0);
    f(u.ens, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_when(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_when_struct>(n);

    for &x in u.pats.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_when_lit(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_when_lit_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_defined(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_defined_struct>(n);

    f(u.recv, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_call(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_call_struct>(n);

    f(u.recv, base + 0);
    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_call_blk(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_call_blk_struct>(n);

    f(u.recv, base + 0);
    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_call_kw(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_call_kw_struct>(n);

    f(u.recv, base + 0);
    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_call_x(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_call_x_struct>(n);

    f(u.recv, base + 0);
    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_send_sym(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_send_sym_struct>(n);
    u.kslot = base as u16;
    f(u.recv, base + 0);
    f(u.call, base + 1);
    f(u.general, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_attrasgn(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_attrasgn_struct>(n);

    f(u.recv, base + 0);
    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_super(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_super_struct>(n);

    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_yield(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_yield_struct>(n);

    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_yield_x(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_yield_x_struct>(n);

    for &x in u.args.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_block_given(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_block_given_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_lambda(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_lambda_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_plus(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_plus_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_minus(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_minus_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_mul(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_mul_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_div(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_div_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_pow(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_pow_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_mod(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_mod_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_lt(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_lt_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_le(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_le_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_gt(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_gt_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_ge(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_ge_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_eq(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_eq_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_neq(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_neq_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_ltlt(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_ltlt_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_gtgt(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_gtgt_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_xor(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_xor_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_and(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_and_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_or(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_or_struct>(n);
    u.kslot = base as u16;
    f(u.lhs, base + 0);
    f(u.rhs, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_aref(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_aref_struct>(n);
    u.kslot = base as u16;
    f(u.recv, base + 0);
    f(u.idx, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_opt_aset(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_opt_aset_struct>(n);
    u.kslot = base as u16;
    f(u.recv, base + 0);
    f(u.idx, base + 1);
    f(u.val, base + 2);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_method_entry(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_method_entry_struct>(n);

    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_block_entry(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_block_entry_struct>(n);

    f(u.body, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_def(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_def_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_singleton_def(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_singleton_def_struct>(n);
    u.kslot = base as u16;
    f(u.recv, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_class(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_class_struct>(n);

    f(u.cpath, base + 0);
    f(u.superclass, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_module(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_module_struct>(n);

    f(u.cpath, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_sclass(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_sclass_struct>(n);
    u.kslot = base as u16;
    f(u.recv, base + 0);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_alias(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_alias_struct>(n);
    u.kslot = base as u16;
    f(u.newname, base + 0);
    f(u.oldname, base + 1);
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_gvar_alias(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_gvar_alias_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_undef(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_undef_struct>(n);

    for &x in u.names.iter() { f(x, base + 0); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_masgn(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_masgn_struct>(n);
    u.kslot = base as u16;
    f(u.rhs, base + 0);
    for &x in u.targets.iter() { f(x, base + 1); }
}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_masgn_elem(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_masgn_elem_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_unsupported(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_unsupported_struct>(n);


}

#[allow(non_snake_case, unused_variables)]
fn KSLOTS_node_special(n: NodePtr, base: u32, f: &mut dyn FnMut(NodePtr, u32)) {
    let u = node_u_mut::<node_special_struct>(n);

    f(u.arg, base + 0);
}

#[allow(non_upper_case_globals)]
pub static KIND_node_internal: NodeKind = NodeKind {
    name: "node_internal",
    default_dispatcher: DISPATCH_node_internal,
    hash_func: HASH_node_internal,
    profile: PROF_node_internal,
    holes: 0,
    specializer: SPECIALIZE_node_internal,
    dumper: DUMP_node_internal,
    replacer: REPLACE_node_internal,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_internal_struct>>(),
    children: CHILDREN_node_internal,
    nkept: 0,
    kslots: KSLOTS_node_internal,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_internal_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_internal_struct>>() <= 8);
impl NodeStruct for node_internal_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_internal } }

#[allow(non_upper_case_globals)]
pub static KIND_node_self: NodeKind = NodeKind {
    name: "node_self",
    default_dispatcher: DISPATCH_node_self,
    hash_func: HASH_node_self,
    profile: PROF_node_self,
    holes: 0,
    specializer: SPECIALIZE_node_self,
    dumper: DUMP_node_self,
    replacer: REPLACE_node_self,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_self_struct>>(),
    children: CHILDREN_node_self,
    nkept: 0,
    kslots: KSLOTS_node_self,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_self_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_self_struct>>() <= 8);
impl NodeStruct for node_self_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_self } }

#[allow(non_upper_case_globals)]
pub static KIND_node_lit: NodeKind = NodeKind {
    name: "node_lit",
    default_dispatcher: DISPATCH_node_lit,
    hash_func: HASH_node_lit,
    profile: PROF_node_lit,
    holes: 0,
    specializer: SPECIALIZE_node_lit,
    dumper: DUMP_node_lit,
    replacer: REPLACE_node_lit,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_lit_struct>>(),
    children: CHILDREN_node_lit,
    nkept: 0,
    kslots: KSLOTS_node_lit,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_lit_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_lit_struct>>() <= 8);
impl NodeStruct for node_lit_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_lit } }

#[allow(non_upper_case_globals)]
pub static KIND_node_float: NodeKind = NodeKind {
    name: "node_float",
    default_dispatcher: DISPATCH_node_float,
    hash_func: HASH_node_float,
    profile: PROF_node_float,
    holes: 0,
    specializer: SPECIALIZE_node_float,
    dumper: DUMP_node_float,
    replacer: REPLACE_node_float,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_float_struct>>(),
    children: CHILDREN_node_float,
    nkept: 0,
    kslots: KSLOTS_node_float,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_float_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_float_struct>>() <= 8);
impl NodeStruct for node_float_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_float } }

#[allow(non_upper_case_globals)]
pub static KIND_node_str: NodeKind = NodeKind {
    name: "node_str",
    default_dispatcher: DISPATCH_node_str,
    hash_func: HASH_node_str,
    profile: PROF_node_str,
    holes: 0,
    specializer: SPECIALIZE_node_str,
    dumper: DUMP_node_str,
    replacer: REPLACE_node_str,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_str_struct>>(),
    children: CHILDREN_node_str,
    nkept: 0,
    kslots: KSLOTS_node_str,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_str_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_str_struct>>() <= 8);
impl NodeStruct for node_str_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_str } }

#[allow(non_upper_case_globals)]
pub static KIND_node_str_chilled: NodeKind = NodeKind {
    name: "node_str_chilled",
    default_dispatcher: DISPATCH_node_str_chilled,
    hash_func: HASH_node_str_chilled,
    profile: PROF_node_str_chilled,
    holes: 0,
    specializer: SPECIALIZE_node_str_chilled,
    dumper: DUMP_node_str_chilled,
    replacer: REPLACE_node_str_chilled,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_str_chilled_struct>>(),
    children: CHILDREN_node_str_chilled,
    nkept: 0,
    kslots: KSLOTS_node_str_chilled,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_str_chilled_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_str_chilled_struct>>() <= 8);
impl NodeStruct for node_str_chilled_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_str_chilled } }

#[allow(non_upper_case_globals)]
pub static KIND_node_str_frozen: NodeKind = NodeKind {
    name: "node_str_frozen",
    default_dispatcher: DISPATCH_node_str_frozen,
    hash_func: HASH_node_str_frozen,
    profile: PROF_node_str_frozen,
    holes: 0,
    specializer: SPECIALIZE_node_str_frozen,
    dumper: DUMP_node_str_frozen,
    replacer: REPLACE_node_str_frozen,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_str_frozen_struct>>(),
    children: CHILDREN_node_str_frozen,
    nkept: 0,
    kslots: KSLOTS_node_str_frozen,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_str_frozen_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_str_frozen_struct>>() <= 8);
impl NodeStruct for node_str_frozen_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_str_frozen } }

#[allow(non_upper_case_globals)]
pub static KIND_node_str_freeze_lit: NodeKind = NodeKind {
    name: "node_str_freeze_lit",
    default_dispatcher: DISPATCH_node_str_freeze_lit,
    hash_func: HASH_node_str_freeze_lit,
    profile: PROF_node_str_freeze_lit,
    holes: 0,
    specializer: SPECIALIZE_node_str_freeze_lit,
    dumper: DUMP_node_str_freeze_lit,
    replacer: REPLACE_node_str_freeze_lit,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_str_freeze_lit_struct>>(),
    children: CHILDREN_node_str_freeze_lit,
    nkept: 0,
    kslots: KSLOTS_node_str_freeze_lit,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_str_freeze_lit_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_str_freeze_lit_struct>>() <= 8);
impl NodeStruct for node_str_freeze_lit_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_str_freeze_lit } }

#[allow(non_upper_case_globals)]
pub static KIND_node_dstr: NodeKind = NodeKind {
    name: "node_dstr",
    default_dispatcher: DISPATCH_node_dstr,
    hash_func: HASH_node_dstr,
    profile: PROF_node_dstr,
    holes: 0,
    specializer: SPECIALIZE_node_dstr,
    dumper: DUMP_node_dstr,
    replacer: REPLACE_node_dstr,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_dstr_struct>>(),
    children: CHILDREN_node_dstr,
    nkept: 0,
    kslots: KSLOTS_node_dstr,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_dstr_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_dstr_struct>>() <= 8);
impl NodeStruct for node_dstr_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_dstr } }

#[allow(non_upper_case_globals)]
pub static KIND_node_dsym: NodeKind = NodeKind {
    name: "node_dsym",
    default_dispatcher: DISPATCH_node_dsym,
    hash_func: HASH_node_dsym,
    profile: PROF_node_dsym,
    holes: 0,
    specializer: SPECIALIZE_node_dsym,
    dumper: DUMP_node_dsym,
    replacer: REPLACE_node_dsym,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_dsym_struct>>(),
    children: CHILDREN_node_dsym,
    nkept: 1,
    kslots: KSLOTS_node_dsym,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_dsym_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_dsym_struct>>() <= 8);
impl NodeStruct for node_dsym_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_dsym } }

#[allow(non_upper_case_globals)]
pub static KIND_node_regexp: NodeKind = NodeKind {
    name: "node_regexp",
    default_dispatcher: DISPATCH_node_regexp,
    hash_func: HASH_node_regexp,
    profile: PROF_node_regexp,
    holes: 0,
    specializer: SPECIALIZE_node_regexp,
    dumper: DUMP_node_regexp,
    replacer: REPLACE_node_regexp,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_regexp_struct>>(),
    children: CHILDREN_node_regexp,
    nkept: 0,
    kslots: KSLOTS_node_regexp,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_regexp_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_regexp_struct>>() <= 8);
impl NodeStruct for node_regexp_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_regexp } }

#[allow(non_upper_case_globals)]
pub static KIND_node_regexp_dyn: NodeKind = NodeKind {
    name: "node_regexp_dyn",
    default_dispatcher: DISPATCH_node_regexp_dyn,
    hash_func: HASH_node_regexp_dyn,
    profile: PROF_node_regexp_dyn,
    holes: 0,
    specializer: SPECIALIZE_node_regexp_dyn,
    dumper: DUMP_node_regexp_dyn,
    replacer: REPLACE_node_regexp_dyn,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_regexp_dyn_struct>>(),
    children: CHILDREN_node_regexp_dyn,
    nkept: 1,
    kslots: KSLOTS_node_regexp_dyn,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_regexp_dyn_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_regexp_dyn_struct>>() <= 8);
impl NodeStruct for node_regexp_dyn_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_regexp_dyn } }

#[allow(non_upper_case_globals)]
pub static KIND_node_regexp_once: NodeKind = NodeKind {
    name: "node_regexp_once",
    default_dispatcher: DISPATCH_node_regexp_once,
    hash_func: HASH_node_regexp_once,
    profile: PROF_node_regexp_once,
    holes: 0,
    specializer: SPECIALIZE_node_regexp_once,
    dumper: DUMP_node_regexp_once,
    replacer: REPLACE_node_regexp_once,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_regexp_once_struct>>(),
    children: CHILDREN_node_regexp_once,
    nkept: 0,
    kslots: KSLOTS_node_regexp_once,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_regexp_once_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_regexp_once_struct>>() <= 8);
impl NodeStruct for node_regexp_once_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_regexp_once } }

#[allow(non_upper_case_globals)]
pub static KIND_node_bignum: NodeKind = NodeKind {
    name: "node_bignum",
    default_dispatcher: DISPATCH_node_bignum,
    hash_func: HASH_node_bignum,
    profile: PROF_node_bignum,
    holes: 0,
    specializer: SPECIALIZE_node_bignum,
    dumper: DUMP_node_bignum,
    replacer: REPLACE_node_bignum,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_bignum_struct>>(),
    children: CHILDREN_node_bignum,
    nkept: 0,
    kslots: KSLOTS_node_bignum,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_bignum_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_bignum_struct>>() <= 8);
impl NodeStruct for node_bignum_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_bignum } }

#[allow(non_upper_case_globals)]
pub static KIND_node_rational: NodeKind = NodeKind {
    name: "node_rational",
    default_dispatcher: DISPATCH_node_rational,
    hash_func: HASH_node_rational,
    profile: PROF_node_rational,
    holes: 0,
    specializer: SPECIALIZE_node_rational,
    dumper: DUMP_node_rational,
    replacer: REPLACE_node_rational,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_rational_struct>>(),
    children: CHILDREN_node_rational,
    nkept: 2,
    kslots: KSLOTS_node_rational,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_rational_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_rational_struct>>() <= 8);
impl NodeStruct for node_rational_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_rational } }

#[allow(non_upper_case_globals)]
pub static KIND_node_imaginary: NodeKind = NodeKind {
    name: "node_imaginary",
    default_dispatcher: DISPATCH_node_imaginary,
    hash_func: HASH_node_imaginary,
    profile: PROF_node_imaginary,
    holes: 0,
    specializer: SPECIALIZE_node_imaginary,
    dumper: DUMP_node_imaginary,
    replacer: REPLACE_node_imaginary,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_imaginary_struct>>(),
    children: CHILDREN_node_imaginary,
    nkept: 1,
    kslots: KSLOTS_node_imaginary,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_imaginary_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_imaginary_struct>>() <= 8);
impl NodeStruct for node_imaginary_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_imaginary } }

#[allow(non_upper_case_globals)]
pub static KIND_node_end_block: NodeKind = NodeKind {
    name: "node_end_block",
    default_dispatcher: DISPATCH_node_end_block,
    hash_func: HASH_node_end_block,
    profile: PROF_node_end_block,
    holes: 0,
    specializer: SPECIALIZE_node_end_block,
    dumper: DUMP_node_end_block,
    replacer: REPLACE_node_end_block,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_end_block_struct>>(),
    children: CHILDREN_node_end_block,
    nkept: 0,
    kslots: KSLOTS_node_end_block,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_end_block_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_end_block_struct>>() <= 8);
impl NodeStruct for node_end_block_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_end_block } }

#[allow(non_upper_case_globals)]
pub static KIND_node_ary_lit: NodeKind = NodeKind {
    name: "node_ary_lit",
    default_dispatcher: DISPATCH_node_ary_lit,
    hash_func: HASH_node_ary_lit,
    profile: PROF_node_ary_lit,
    holes: 0,
    specializer: SPECIALIZE_node_ary_lit,
    dumper: DUMP_node_ary_lit,
    replacer: REPLACE_node_ary_lit,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_ary_lit_struct>>(),
    children: CHILDREN_node_ary_lit,
    nkept: 0,
    kslots: KSLOTS_node_ary_lit,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_ary_lit_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_ary_lit_struct>>() <= 8);
impl NodeStruct for node_ary_lit_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_ary_lit } }

#[allow(non_upper_case_globals)]
pub static KIND_node_ary_build: NodeKind = NodeKind {
    name: "node_ary_build",
    default_dispatcher: DISPATCH_node_ary_build,
    hash_func: HASH_node_ary_build,
    profile: PROF_node_ary_build,
    holes: 0,
    specializer: SPECIALIZE_node_ary_build,
    dumper: DUMP_node_ary_build,
    replacer: REPLACE_node_ary_build,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_ary_build_struct>>(),
    children: CHILDREN_node_ary_build,
    nkept: 0,
    kslots: KSLOTS_node_ary_build,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_ary_build_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_ary_build_struct>>() <= 8);
impl NodeStruct for node_ary_build_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_ary_build } }

#[allow(non_upper_case_globals)]
pub static KIND_node_hash: NodeKind = NodeKind {
    name: "node_hash",
    default_dispatcher: DISPATCH_node_hash,
    hash_func: HASH_node_hash,
    profile: PROF_node_hash,
    holes: 0,
    specializer: SPECIALIZE_node_hash,
    dumper: DUMP_node_hash,
    replacer: REPLACE_node_hash,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_hash_struct>>(),
    children: CHILDREN_node_hash,
    nkept: 0,
    kslots: KSLOTS_node_hash,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_hash_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_hash_struct>>() <= 8);
impl NodeStruct for node_hash_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_hash } }

#[allow(non_upper_case_globals)]
pub static KIND_node_range_new: NodeKind = NodeKind {
    name: "node_range_new",
    default_dispatcher: DISPATCH_node_range_new,
    hash_func: HASH_node_range_new,
    profile: PROF_node_range_new,
    holes: 0,
    specializer: SPECIALIZE_node_range_new,
    dumper: DUMP_node_range_new,
    replacer: REPLACE_node_range_new,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_range_new_struct>>(),
    children: CHILDREN_node_range_new,
    nkept: 2,
    kslots: KSLOTS_node_range_new,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_range_new_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_range_new_struct>>() <= 8);
impl NodeStruct for node_range_new_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_range_new } }

#[allow(non_upper_case_globals)]
pub static KIND_node_range_lit: NodeKind = NodeKind {
    name: "node_range_lit",
    default_dispatcher: DISPATCH_node_range_lit,
    hash_func: HASH_node_range_lit,
    profile: PROF_node_range_lit,
    holes: 0,
    specializer: SPECIALIZE_node_range_lit,
    dumper: DUMP_node_range_lit,
    replacer: REPLACE_node_range_lit,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_range_lit_struct>>(),
    children: CHILDREN_node_range_lit,
    nkept: 0,
    kslots: KSLOTS_node_range_lit,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_range_lit_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_range_lit_struct>>() <= 8);
impl NodeStruct for node_range_lit_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_range_lit } }

#[allow(non_upper_case_globals)]
pub static KIND_node_lvar_get: NodeKind = NodeKind {
    name: "node_lvar_get",
    default_dispatcher: DISPATCH_node_lvar_get,
    hash_func: HASH_node_lvar_get,
    profile: PROF_node_lvar_get,
    holes: 0,
    specializer: SPECIALIZE_node_lvar_get,
    dumper: DUMP_node_lvar_get,
    replacer: REPLACE_node_lvar_get,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_lvar_get_struct>>(),
    children: CHILDREN_node_lvar_get,
    nkept: 0,
    kslots: KSLOTS_node_lvar_get,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_lvar_get_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_lvar_get_struct>>() <= 8);
impl NodeStruct for node_lvar_get_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_lvar_get } }

#[allow(non_upper_case_globals)]
pub static KIND_node_lvar_set: NodeKind = NodeKind {
    name: "node_lvar_set",
    default_dispatcher: DISPATCH_node_lvar_set,
    hash_func: HASH_node_lvar_set,
    profile: PROF_node_lvar_set,
    holes: 0,
    specializer: SPECIALIZE_node_lvar_set,
    dumper: DUMP_node_lvar_set,
    replacer: REPLACE_node_lvar_set,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_lvar_set_struct>>(),
    children: CHILDREN_node_lvar_set,
    nkept: 1,
    kslots: KSLOTS_node_lvar_set,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_lvar_set_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_lvar_set_struct>>() <= 8);
impl NodeStruct for node_lvar_set_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_lvar_set } }

#[allow(non_upper_case_globals)]
pub static KIND_node_dvar_get: NodeKind = NodeKind {
    name: "node_dvar_get",
    default_dispatcher: DISPATCH_node_dvar_get,
    hash_func: HASH_node_dvar_get,
    profile: PROF_node_dvar_get,
    holes: 0,
    specializer: SPECIALIZE_node_dvar_get,
    dumper: DUMP_node_dvar_get,
    replacer: REPLACE_node_dvar_get,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_dvar_get_struct>>(),
    children: CHILDREN_node_dvar_get,
    nkept: 0,
    kslots: KSLOTS_node_dvar_get,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_dvar_get_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_dvar_get_struct>>() <= 8);
impl NodeStruct for node_dvar_get_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_dvar_get } }

#[allow(non_upper_case_globals)]
pub static KIND_node_dvar_set: NodeKind = NodeKind {
    name: "node_dvar_set",
    default_dispatcher: DISPATCH_node_dvar_set,
    hash_func: HASH_node_dvar_set,
    profile: PROF_node_dvar_set,
    holes: 0,
    specializer: SPECIALIZE_node_dvar_set,
    dumper: DUMP_node_dvar_set,
    replacer: REPLACE_node_dvar_set,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_dvar_set_struct>>(),
    children: CHILDREN_node_dvar_set,
    nkept: 1,
    kslots: KSLOTS_node_dvar_set,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_dvar_set_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_dvar_set_struct>>() <= 8);
impl NodeStruct for node_dvar_set_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_dvar_set } }

#[allow(non_upper_case_globals)]
pub static KIND_node_ivar_get: NodeKind = NodeKind {
    name: "node_ivar_get",
    default_dispatcher: DISPATCH_node_ivar_get,
    hash_func: HASH_node_ivar_get,
    profile: PROF_node_ivar_get,
    holes: 0,
    specializer: SPECIALIZE_node_ivar_get,
    dumper: DUMP_node_ivar_get,
    replacer: REPLACE_node_ivar_get,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_ivar_get_struct>>(),
    children: CHILDREN_node_ivar_get,
    nkept: 0,
    kslots: KSLOTS_node_ivar_get,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_ivar_get_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_ivar_get_struct>>() <= 8);
impl NodeStruct for node_ivar_get_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_ivar_get } }

#[allow(non_upper_case_globals)]
pub static KIND_node_ivar_set: NodeKind = NodeKind {
    name: "node_ivar_set",
    default_dispatcher: DISPATCH_node_ivar_set,
    hash_func: HASH_node_ivar_set,
    profile: PROF_node_ivar_set,
    holes: 0,
    specializer: SPECIALIZE_node_ivar_set,
    dumper: DUMP_node_ivar_set,
    replacer: REPLACE_node_ivar_set,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_ivar_set_struct>>(),
    children: CHILDREN_node_ivar_set,
    nkept: 1,
    kslots: KSLOTS_node_ivar_set,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_ivar_set_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_ivar_set_struct>>() <= 8);
impl NodeStruct for node_ivar_set_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_ivar_set } }

#[allow(non_upper_case_globals)]
pub static KIND_node_ivar_arith: NodeKind = NodeKind {
    name: "node_ivar_arith",
    default_dispatcher: DISPATCH_node_ivar_arith,
    hash_func: HASH_node_ivar_arith,
    profile: PROF_node_ivar_arith,
    holes: 1,
    specializer: SPECIALIZE_node_ivar_arith,
    dumper: DUMP_node_ivar_arith,
    replacer: REPLACE_node_ivar_arith,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_ivar_arith_struct>>(),
    children: CHILDREN_node_ivar_arith,
    nkept: 1,
    kslots: KSLOTS_node_ivar_arith,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_ivar_arith_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_ivar_arith_struct>>() <= 8);
impl NodeStruct for node_ivar_arith_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_ivar_arith } }

#[allow(non_upper_case_globals)]
pub static KIND_node_gvar_get: NodeKind = NodeKind {
    name: "node_gvar_get",
    default_dispatcher: DISPATCH_node_gvar_get,
    hash_func: HASH_node_gvar_get,
    profile: PROF_node_gvar_get,
    holes: 0,
    specializer: SPECIALIZE_node_gvar_get,
    dumper: DUMP_node_gvar_get,
    replacer: REPLACE_node_gvar_get,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_gvar_get_struct>>(),
    children: CHILDREN_node_gvar_get,
    nkept: 0,
    kslots: KSLOTS_node_gvar_get,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_gvar_get_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_gvar_get_struct>>() <= 8);
impl NodeStruct for node_gvar_get_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_gvar_get } }

#[allow(non_upper_case_globals)]
pub static KIND_node_gvar_set: NodeKind = NodeKind {
    name: "node_gvar_set",
    default_dispatcher: DISPATCH_node_gvar_set,
    hash_func: HASH_node_gvar_set,
    profile: PROF_node_gvar_set,
    holes: 0,
    specializer: SPECIALIZE_node_gvar_set,
    dumper: DUMP_node_gvar_set,
    replacer: REPLACE_node_gvar_set,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_gvar_set_struct>>(),
    children: CHILDREN_node_gvar_set,
    nkept: 1,
    kslots: KSLOTS_node_gvar_set,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_gvar_set_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_gvar_set_struct>>() <= 8);
impl NodeStruct for node_gvar_set_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_gvar_set } }

#[allow(non_upper_case_globals)]
pub static KIND_node_cvar_get: NodeKind = NodeKind {
    name: "node_cvar_get",
    default_dispatcher: DISPATCH_node_cvar_get,
    hash_func: HASH_node_cvar_get,
    profile: PROF_node_cvar_get,
    holes: 0,
    specializer: SPECIALIZE_node_cvar_get,
    dumper: DUMP_node_cvar_get,
    replacer: REPLACE_node_cvar_get,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_cvar_get_struct>>(),
    children: CHILDREN_node_cvar_get,
    nkept: 0,
    kslots: KSLOTS_node_cvar_get,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_cvar_get_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_cvar_get_struct>>() <= 8);
impl NodeStruct for node_cvar_get_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_cvar_get } }

#[allow(non_upper_case_globals)]
pub static KIND_node_cvar_set: NodeKind = NodeKind {
    name: "node_cvar_set",
    default_dispatcher: DISPATCH_node_cvar_set,
    hash_func: HASH_node_cvar_set,
    profile: PROF_node_cvar_set,
    holes: 0,
    specializer: SPECIALIZE_node_cvar_set,
    dumper: DUMP_node_cvar_set,
    replacer: REPLACE_node_cvar_set,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_cvar_set_struct>>(),
    children: CHILDREN_node_cvar_set,
    nkept: 1,
    kslots: KSLOTS_node_cvar_set,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_cvar_set_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_cvar_set_struct>>() <= 8);
impl NodeStruct for node_cvar_set_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_cvar_set } }

#[allow(non_upper_case_globals)]
pub static KIND_node_const: NodeKind = NodeKind {
    name: "node_const",
    default_dispatcher: DISPATCH_node_const,
    hash_func: HASH_node_const,
    profile: PROF_node_const,
    holes: 1,
    specializer: SPECIALIZE_node_const,
    dumper: DUMP_node_const,
    replacer: REPLACE_node_const,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_const_struct>>(),
    children: CHILDREN_node_const,
    nkept: 0,
    kslots: KSLOTS_node_const,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_const_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_const_struct>>() <= 8);
impl NodeStruct for node_const_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_const } }

#[allow(non_upper_case_globals)]
pub static KIND_node_const_path: NodeKind = NodeKind {
    name: "node_const_path",
    default_dispatcher: DISPATCH_node_const_path,
    hash_func: HASH_node_const_path,
    profile: PROF_node_const_path,
    holes: 1,
    specializer: SPECIALIZE_node_const_path,
    dumper: DUMP_node_const_path,
    replacer: REPLACE_node_const_path,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_const_path_struct>>(),
    children: CHILDREN_node_const_path,
    nkept: 1,
    kslots: KSLOTS_node_const_path,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_const_path_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_const_path_struct>>() <= 8);
impl NodeStruct for node_const_path_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_const_path } }

#[allow(non_upper_case_globals)]
pub static KIND_node_top_const: NodeKind = NodeKind {
    name: "node_top_const",
    default_dispatcher: DISPATCH_node_top_const,
    hash_func: HASH_node_top_const,
    profile: PROF_node_top_const,
    holes: 1,
    specializer: SPECIALIZE_node_top_const,
    dumper: DUMP_node_top_const,
    replacer: REPLACE_node_top_const,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_top_const_struct>>(),
    children: CHILDREN_node_top_const,
    nkept: 0,
    kslots: KSLOTS_node_top_const,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_top_const_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_top_const_struct>>() <= 8);
impl NodeStruct for node_top_const_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_top_const } }

#[allow(non_upper_case_globals)]
pub static KIND_node_const_set: NodeKind = NodeKind {
    name: "node_const_set",
    default_dispatcher: DISPATCH_node_const_set,
    hash_func: HASH_node_const_set,
    profile: PROF_node_const_set,
    holes: 1,
    specializer: SPECIALIZE_node_const_set,
    dumper: DUMP_node_const_set,
    replacer: REPLACE_node_const_set,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_const_set_struct>>(),
    children: CHILDREN_node_const_set,
    nkept: 1,
    kslots: KSLOTS_node_const_set,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_const_set_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_const_set_struct>>() <= 8);
impl NodeStruct for node_const_set_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_const_set } }

#[allow(non_upper_case_globals)]
pub static KIND_node_const_set_on: NodeKind = NodeKind {
    name: "node_const_set_on",
    default_dispatcher: DISPATCH_node_const_set_on,
    hash_func: HASH_node_const_set_on,
    profile: PROF_node_const_set_on,
    holes: 1,
    specializer: SPECIALIZE_node_const_set_on,
    dumper: DUMP_node_const_set_on,
    replacer: REPLACE_node_const_set_on,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_const_set_on_struct>>(),
    children: CHILDREN_node_const_set_on,
    nkept: 2,
    kslots: KSLOTS_node_const_set_on,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_const_set_on_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_const_set_on_struct>>() <= 8);
impl NodeStruct for node_const_set_on_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_const_set_on } }

#[allow(non_upper_case_globals)]
pub static KIND_node_errinfo: NodeKind = NodeKind {
    name: "node_errinfo",
    default_dispatcher: DISPATCH_node_errinfo,
    hash_func: HASH_node_errinfo,
    profile: PROF_node_errinfo,
    holes: 0,
    specializer: SPECIALIZE_node_errinfo,
    dumper: DUMP_node_errinfo,
    replacer: REPLACE_node_errinfo,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_errinfo_struct>>(),
    children: CHILDREN_node_errinfo,
    nkept: 0,
    kslots: KSLOTS_node_errinfo,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_errinfo_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_errinfo_struct>>() <= 8);
impl NodeStruct for node_errinfo_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_errinfo } }

#[allow(non_upper_case_globals)]
pub static KIND_node_nth_ref: NodeKind = NodeKind {
    name: "node_nth_ref",
    default_dispatcher: DISPATCH_node_nth_ref,
    hash_func: HASH_node_nth_ref,
    profile: PROF_node_nth_ref,
    holes: 0,
    specializer: SPECIALIZE_node_nth_ref,
    dumper: DUMP_node_nth_ref,
    replacer: REPLACE_node_nth_ref,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_nth_ref_struct>>(),
    children: CHILDREN_node_nth_ref,
    nkept: 0,
    kslots: KSLOTS_node_nth_ref,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_nth_ref_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_nth_ref_struct>>() <= 8);
impl NodeStruct for node_nth_ref_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_nth_ref } }

#[allow(non_upper_case_globals)]
pub static KIND_node_backref: NodeKind = NodeKind {
    name: "node_backref",
    default_dispatcher: DISPATCH_node_backref,
    hash_func: HASH_node_backref,
    profile: PROF_node_backref,
    holes: 0,
    specializer: SPECIALIZE_node_backref,
    dumper: DUMP_node_backref,
    replacer: REPLACE_node_backref,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_backref_struct>>(),
    children: CHILDREN_node_backref,
    nkept: 0,
    kslots: KSLOTS_node_backref,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_backref_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_backref_struct>>() <= 8);
impl NodeStruct for node_backref_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_backref } }

#[allow(non_upper_case_globals)]
pub static KIND_node_block: NodeKind = NodeKind {
    name: "node_block",
    default_dispatcher: DISPATCH_node_block,
    hash_func: HASH_node_block,
    profile: PROF_node_block,
    holes: 0,
    specializer: SPECIALIZE_node_block,
    dumper: DUMP_node_block,
    replacer: REPLACE_node_block,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_block_struct>>(),
    children: CHILDREN_node_block,
    nkept: 0,
    kslots: KSLOTS_node_block,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_block_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_block_struct>>() <= 8);
impl NodeStruct for node_block_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_block } }

#[allow(non_upper_case_globals)]
pub static KIND_node_line: NodeKind = NodeKind {
    name: "node_line",
    default_dispatcher: DISPATCH_node_line,
    hash_func: HASH_node_line,
    profile: PROF_node_line,
    holes: 1,
    specializer: SPECIALIZE_node_line,
    dumper: DUMP_node_line,
    replacer: REPLACE_node_line,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_line_struct>>(),
    children: CHILDREN_node_line,
    nkept: 0,
    kslots: KSLOTS_node_line,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_line_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_line_struct>>() <= 8);
impl NodeStruct for node_line_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_line } }

#[allow(non_upper_case_globals)]
pub static KIND_node_trace: NodeKind = NodeKind {
    name: "node_trace",
    default_dispatcher: DISPATCH_node_trace,
    hash_func: HASH_node_trace,
    profile: PROF_node_trace,
    holes: 1,
    specializer: SPECIALIZE_node_trace,
    dumper: DUMP_node_trace,
    replacer: REPLACE_node_trace,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_trace_struct>>(),
    children: CHILDREN_node_trace,
    nkept: 0,
    kslots: KSLOTS_node_trace,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_trace_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_trace_struct>>() <= 8);
impl NodeStruct for node_trace_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_trace } }

#[allow(non_upper_case_globals)]
pub static KIND_node_poll: NodeKind = NodeKind {
    name: "node_poll",
    default_dispatcher: DISPATCH_node_poll,
    hash_func: HASH_node_poll,
    profile: PROF_node_poll,
    holes: 1,
    specializer: SPECIALIZE_node_poll,
    dumper: DUMP_node_poll,
    replacer: REPLACE_node_poll,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_poll_struct>>(),
    children: CHILDREN_node_poll,
    nkept: 0,
    kslots: KSLOTS_node_poll,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_poll_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_poll_struct>>() <= 8);
impl NodeStruct for node_poll_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_poll } }

#[allow(non_upper_case_globals)]
pub static KIND_node_cov: NodeKind = NodeKind {
    name: "node_cov",
    default_dispatcher: DISPATCH_node_cov,
    hash_func: HASH_node_cov,
    profile: PROF_node_cov,
    holes: 0,
    specializer: SPECIALIZE_node_cov,
    dumper: DUMP_node_cov,
    replacer: REPLACE_node_cov,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_cov_struct>>(),
    children: CHILDREN_node_cov,
    nkept: 0,
    kslots: KSLOTS_node_cov,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_cov_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_cov_struct>>() <= 8);
impl NodeStruct for node_cov_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_cov } }

#[allow(non_upper_case_globals)]
pub static KIND_node_if: NodeKind = NodeKind {
    name: "node_if",
    default_dispatcher: DISPATCH_node_if,
    hash_func: HASH_node_if,
    profile: PROF_node_if,
    holes: 0,
    specializer: SPECIALIZE_node_if,
    dumper: DUMP_node_if,
    replacer: REPLACE_node_if,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_if_struct>>(),
    children: CHILDREN_node_if,
    nkept: 0,
    kslots: KSLOTS_node_if,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_if_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_if_struct>>() <= 8);
impl NodeStruct for node_if_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_if } }

#[allow(non_upper_case_globals)]
pub static KIND_node_nil_guard: NodeKind = NodeKind {
    name: "node_nil_guard",
    default_dispatcher: DISPATCH_node_nil_guard,
    hash_func: HASH_node_nil_guard,
    profile: PROF_node_nil_guard,
    holes: 0,
    specializer: SPECIALIZE_node_nil_guard,
    dumper: DUMP_node_nil_guard,
    replacer: REPLACE_node_nil_guard,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_nil_guard_struct>>(),
    children: CHILDREN_node_nil_guard,
    nkept: 1,
    kslots: KSLOTS_node_nil_guard,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_nil_guard_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_nil_guard_struct>>() <= 8);
impl NodeStruct for node_nil_guard_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_nil_guard } }

#[allow(non_upper_case_globals)]
pub static KIND_node_and: NodeKind = NodeKind {
    name: "node_and",
    default_dispatcher: DISPATCH_node_and,
    hash_func: HASH_node_and,
    profile: PROF_node_and,
    holes: 0,
    specializer: SPECIALIZE_node_and,
    dumper: DUMP_node_and,
    replacer: REPLACE_node_and,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_and_struct>>(),
    children: CHILDREN_node_and,
    nkept: 0,
    kslots: KSLOTS_node_and,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_and_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_and_struct>>() <= 8);
impl NodeStruct for node_and_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_and } }

#[allow(non_upper_case_globals)]
pub static KIND_node_or: NodeKind = NodeKind {
    name: "node_or",
    default_dispatcher: DISPATCH_node_or,
    hash_func: HASH_node_or,
    profile: PROF_node_or,
    holes: 0,
    specializer: SPECIALIZE_node_or,
    dumper: DUMP_node_or,
    replacer: REPLACE_node_or,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_or_struct>>(),
    children: CHILDREN_node_or,
    nkept: 0,
    kslots: KSLOTS_node_or,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_or_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_or_struct>>() <= 8);
impl NodeStruct for node_or_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_or } }

#[allow(non_upper_case_globals)]
pub static KIND_node_newarray_minmax: NodeKind = NodeKind {
    name: "node_newarray_minmax",
    default_dispatcher: DISPATCH_node_newarray_minmax,
    hash_func: HASH_node_newarray_minmax,
    profile: PROF_node_newarray_minmax,
    holes: 1,
    specializer: SPECIALIZE_node_newarray_minmax,
    dumper: DUMP_node_newarray_minmax,
    replacer: REPLACE_node_newarray_minmax,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_newarray_minmax_struct>>(),
    children: CHILDREN_node_newarray_minmax,
    nkept: 1,
    kslots: KSLOTS_node_newarray_minmax,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_newarray_minmax_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_newarray_minmax_struct>>() <= 8);
impl NodeStruct for node_newarray_minmax_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_newarray_minmax } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_not: NodeKind = NodeKind {
    name: "node_opt_not",
    default_dispatcher: DISPATCH_node_opt_not,
    hash_func: HASH_node_opt_not,
    profile: PROF_node_opt_not,
    holes: 0,
    specializer: SPECIALIZE_node_opt_not,
    dumper: DUMP_node_opt_not,
    replacer: REPLACE_node_opt_not,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_not_struct>>(),
    children: CHILDREN_node_opt_not,
    nkept: 1,
    kslots: KSLOTS_node_opt_not,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_not_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_not_struct>>() <= 8);
impl NodeStruct for node_opt_not_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_not } }

#[allow(non_upper_case_globals)]
pub static KIND_node_while: NodeKind = NodeKind {
    name: "node_while",
    default_dispatcher: DISPATCH_node_while,
    hash_func: HASH_node_while,
    profile: PROF_node_while,
    holes: 1,
    specializer: SPECIALIZE_node_while,
    dumper: DUMP_node_while,
    replacer: REPLACE_node_while,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_while_struct>>(),
    children: CHILDREN_node_while,
    nkept: 0,
    kslots: KSLOTS_node_while,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_while_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_while_struct>>() <= 8);
impl NodeStruct for node_while_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_while } }

#[allow(non_upper_case_globals)]
pub static KIND_node_post_while: NodeKind = NodeKind {
    name: "node_post_while",
    default_dispatcher: DISPATCH_node_post_while,
    hash_func: HASH_node_post_while,
    profile: PROF_node_post_while,
    holes: 1,
    specializer: SPECIALIZE_node_post_while,
    dumper: DUMP_node_post_while,
    replacer: REPLACE_node_post_while,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_post_while_struct>>(),
    children: CHILDREN_node_post_while,
    nkept: 0,
    kslots: KSLOTS_node_post_while,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_post_while_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_post_while_struct>>() <= 8);
impl NodeStruct for node_post_while_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_post_while } }

#[allow(non_upper_case_globals)]
pub static KIND_node_while_sp: NodeKind = NodeKind {
    name: "node_while_sp",
    default_dispatcher: DISPATCH_node_while_sp,
    hash_func: HASH_node_while_sp,
    profile: PROF_node_while_sp,
    holes: 1,
    specializer: SPECIALIZE_node_while_sp,
    dumper: DUMP_node_while_sp,
    replacer: REPLACE_node_while_sp,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_while_sp_struct>>(),
    children: CHILDREN_node_while_sp,
    nkept: 0,
    kslots: KSLOTS_node_while_sp,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_while_sp_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_while_sp_struct>>() <= 8);
impl NodeStruct for node_while_sp_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_while_sp } }

#[allow(non_upper_case_globals)]
pub static KIND_node_post_while_sp: NodeKind = NodeKind {
    name: "node_post_while_sp",
    default_dispatcher: DISPATCH_node_post_while_sp,
    hash_func: HASH_node_post_while_sp,
    profile: PROF_node_post_while_sp,
    holes: 1,
    specializer: SPECIALIZE_node_post_while_sp,
    dumper: DUMP_node_post_while_sp,
    replacer: REPLACE_node_post_while_sp,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_post_while_sp_struct>>(),
    children: CHILDREN_node_post_while_sp,
    nkept: 0,
    kslots: KSLOTS_node_post_while_sp,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_post_while_sp_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_post_while_sp_struct>>() <= 8);
impl NodeStruct for node_post_while_sp_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_post_while_sp } }

#[allow(non_upper_case_globals)]
pub static KIND_node_loop_break: NodeKind = NodeKind {
    name: "node_loop_break",
    default_dispatcher: DISPATCH_node_loop_break,
    hash_func: HASH_node_loop_break,
    profile: PROF_node_loop_break,
    holes: 0,
    specializer: SPECIALIZE_node_loop_break,
    dumper: DUMP_node_loop_break,
    replacer: REPLACE_node_loop_break,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_loop_break_struct>>(),
    children: CHILDREN_node_loop_break,
    nkept: 1,
    kslots: KSLOTS_node_loop_break,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_loop_break_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_loop_break_struct>>() <= 8);
impl NodeStruct for node_loop_break_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_loop_break } }

#[allow(non_upper_case_globals)]
pub static KIND_node_loop_next: NodeKind = NodeKind {
    name: "node_loop_next",
    default_dispatcher: DISPATCH_node_loop_next,
    hash_func: HASH_node_loop_next,
    profile: PROF_node_loop_next,
    holes: 0,
    specializer: SPECIALIZE_node_loop_next,
    dumper: DUMP_node_loop_next,
    replacer: REPLACE_node_loop_next,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_loop_next_struct>>(),
    children: CHILDREN_node_loop_next,
    nkept: 1,
    kslots: KSLOTS_node_loop_next,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_loop_next_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_loop_next_struct>>() <= 8);
impl NodeStruct for node_loop_next_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_loop_next } }

#[allow(non_upper_case_globals)]
pub static KIND_node_block_break: NodeKind = NodeKind {
    name: "node_block_break",
    default_dispatcher: DISPATCH_node_block_break,
    hash_func: HASH_node_block_break,
    profile: PROF_node_block_break,
    holes: 0,
    specializer: SPECIALIZE_node_block_break,
    dumper: DUMP_node_block_break,
    replacer: REPLACE_node_block_break,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_block_break_struct>>(),
    children: CHILDREN_node_block_break,
    nkept: 1,
    kslots: KSLOTS_node_block_break,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_block_break_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_block_break_struct>>() <= 8);
impl NodeStruct for node_block_break_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_block_break } }

#[allow(non_upper_case_globals)]
pub static KIND_node_next: NodeKind = NodeKind {
    name: "node_next",
    default_dispatcher: DISPATCH_node_next,
    hash_func: HASH_node_next,
    profile: PROF_node_next,
    holes: 0,
    specializer: SPECIALIZE_node_next,
    dumper: DUMP_node_next,
    replacer: REPLACE_node_next,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_next_struct>>(),
    children: CHILDREN_node_next,
    nkept: 1,
    kslots: KSLOTS_node_next,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_next_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_next_struct>>() <= 8);
impl NodeStruct for node_next_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_next } }

#[allow(non_upper_case_globals)]
pub static KIND_node_return: NodeKind = NodeKind {
    name: "node_return",
    default_dispatcher: DISPATCH_node_return,
    hash_func: HASH_node_return,
    profile: PROF_node_return,
    holes: 0,
    specializer: SPECIALIZE_node_return,
    dumper: DUMP_node_return,
    replacer: REPLACE_node_return,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_return_struct>>(),
    children: CHILDREN_node_return,
    nkept: 1,
    kslots: KSLOTS_node_return,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_return_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_return_struct>>() <= 8);
impl NodeStruct for node_return_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_return } }

#[allow(non_upper_case_globals)]
pub static KIND_node_retry: NodeKind = NodeKind {
    name: "node_retry",
    default_dispatcher: DISPATCH_node_retry,
    hash_func: HASH_node_retry,
    profile: PROF_node_retry,
    holes: 0,
    specializer: SPECIALIZE_node_retry,
    dumper: DUMP_node_retry,
    replacer: REPLACE_node_retry,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_retry_struct>>(),
    children: CHILDREN_node_retry,
    nkept: 0,
    kslots: KSLOTS_node_retry,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_retry_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_retry_struct>>() <= 8);
impl NodeStruct for node_retry_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_retry } }

#[allow(non_upper_case_globals)]
pub static KIND_node_redo: NodeKind = NodeKind {
    name: "node_redo",
    default_dispatcher: DISPATCH_node_redo,
    hash_func: HASH_node_redo,
    profile: PROF_node_redo,
    holes: 0,
    specializer: SPECIALIZE_node_redo,
    dumper: DUMP_node_redo,
    replacer: REPLACE_node_redo,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_redo_struct>>(),
    children: CHILDREN_node_redo,
    nkept: 0,
    kslots: KSLOTS_node_redo,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_redo_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_redo_struct>>() <= 8);
impl NodeStruct for node_redo_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_redo } }

#[allow(non_upper_case_globals)]
pub static KIND_node_rescue: NodeKind = NodeKind {
    name: "node_rescue",
    default_dispatcher: DISPATCH_node_rescue,
    hash_func: HASH_node_rescue,
    profile: PROF_node_rescue,
    holes: 0,
    specializer: SPECIALIZE_node_rescue,
    dumper: DUMP_node_rescue,
    replacer: REPLACE_node_rescue,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_rescue_struct>>(),
    children: CHILDREN_node_rescue,
    nkept: 0,
    kslots: KSLOTS_node_rescue,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_rescue_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_rescue_struct>>() <= 8);
impl NodeStruct for node_rescue_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_rescue } }

#[allow(non_upper_case_globals)]
pub static KIND_node_resbody: NodeKind = NodeKind {
    name: "node_resbody",
    default_dispatcher: DISPATCH_node_resbody,
    hash_func: HASH_node_resbody,
    profile: PROF_node_resbody,
    holes: 0,
    specializer: SPECIALIZE_node_resbody,
    dumper: DUMP_node_resbody,
    replacer: REPLACE_node_resbody,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_resbody_struct>>(),
    children: CHILDREN_node_resbody,
    nkept: 0,
    kslots: KSLOTS_node_resbody,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_resbody_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_resbody_struct>>() <= 8);
impl NodeStruct for node_resbody_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_resbody } }

#[allow(non_upper_case_globals)]
pub static KIND_node_ensure: NodeKind = NodeKind {
    name: "node_ensure",
    default_dispatcher: DISPATCH_node_ensure,
    hash_func: HASH_node_ensure,
    profile: PROF_node_ensure,
    holes: 0,
    specializer: SPECIALIZE_node_ensure,
    dumper: DUMP_node_ensure,
    replacer: REPLACE_node_ensure,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_ensure_struct>>(),
    children: CHILDREN_node_ensure,
    nkept: 0,
    kslots: KSLOTS_node_ensure,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_ensure_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_ensure_struct>>() <= 8);
impl NodeStruct for node_ensure_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_ensure } }

#[allow(non_upper_case_globals)]
pub static KIND_node_when: NodeKind = NodeKind {
    name: "node_when",
    default_dispatcher: DISPATCH_node_when,
    hash_func: HASH_node_when,
    profile: PROF_node_when,
    holes: 1,
    specializer: SPECIALIZE_node_when,
    dumper: DUMP_node_when,
    replacer: REPLACE_node_when,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_when_struct>>(),
    children: CHILDREN_node_when,
    nkept: 0,
    kslots: KSLOTS_node_when,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_when_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_when_struct>>() <= 8);
impl NodeStruct for node_when_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_when } }

#[allow(non_upper_case_globals)]
pub static KIND_node_when_lit: NodeKind = NodeKind {
    name: "node_when_lit",
    default_dispatcher: DISPATCH_node_when_lit,
    hash_func: HASH_node_when_lit,
    profile: PROF_node_when_lit,
    holes: 1,
    specializer: SPECIALIZE_node_when_lit,
    dumper: DUMP_node_when_lit,
    replacer: REPLACE_node_when_lit,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_when_lit_struct>>(),
    children: CHILDREN_node_when_lit,
    nkept: 0,
    kslots: KSLOTS_node_when_lit,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_when_lit_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_when_lit_struct>>() <= 8);
impl NodeStruct for node_when_lit_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_when_lit } }

#[allow(non_upper_case_globals)]
pub static KIND_node_defined: NodeKind = NodeKind {
    name: "node_defined",
    default_dispatcher: DISPATCH_node_defined,
    hash_func: HASH_node_defined,
    profile: PROF_node_defined,
    holes: 0,
    specializer: SPECIALIZE_node_defined,
    dumper: DUMP_node_defined,
    replacer: REPLACE_node_defined,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_defined_struct>>(),
    children: CHILDREN_node_defined,
    nkept: 0,
    kslots: KSLOTS_node_defined,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_defined_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_defined_struct>>() <= 8);
impl NodeStruct for node_defined_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_defined } }

#[allow(non_upper_case_globals)]
pub static KIND_node_call: NodeKind = NodeKind {
    name: "node_call",
    default_dispatcher: DISPATCH_node_call,
    hash_func: HASH_node_call,
    profile: PROF_node_call,
    holes: 1,
    specializer: SPECIALIZE_node_call,
    dumper: DUMP_node_call,
    replacer: REPLACE_node_call,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_call_struct>>(),
    children: CHILDREN_node_call,
    nkept: 0,
    kslots: KSLOTS_node_call,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_call_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_call_struct>>() <= 8);
impl NodeStruct for node_call_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_call } }

#[allow(non_upper_case_globals)]
pub static KIND_node_call_blk: NodeKind = NodeKind {
    name: "node_call_blk",
    default_dispatcher: DISPATCH_node_call_blk,
    hash_func: HASH_node_call_blk,
    profile: PROF_node_call_blk,
    holes: 1,
    specializer: SPECIALIZE_node_call_blk,
    dumper: DUMP_node_call_blk,
    replacer: REPLACE_node_call_blk,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_call_blk_struct>>(),
    children: CHILDREN_node_call_blk,
    nkept: 0,
    kslots: KSLOTS_node_call_blk,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_call_blk_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_call_blk_struct>>() <= 8);
impl NodeStruct for node_call_blk_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_call_blk } }

#[allow(non_upper_case_globals)]
pub static KIND_node_call_kw: NodeKind = NodeKind {
    name: "node_call_kw",
    default_dispatcher: DISPATCH_node_call_kw,
    hash_func: HASH_node_call_kw,
    profile: PROF_node_call_kw,
    holes: 1,
    specializer: SPECIALIZE_node_call_kw,
    dumper: DUMP_node_call_kw,
    replacer: REPLACE_node_call_kw,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_call_kw_struct>>(),
    children: CHILDREN_node_call_kw,
    nkept: 0,
    kslots: KSLOTS_node_call_kw,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_call_kw_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_call_kw_struct>>() <= 8);
impl NodeStruct for node_call_kw_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_call_kw } }

#[allow(non_upper_case_globals)]
pub static KIND_node_call_x: NodeKind = NodeKind {
    name: "node_call_x",
    default_dispatcher: DISPATCH_node_call_x,
    hash_func: HASH_node_call_x,
    profile: PROF_node_call_x,
    holes: 1,
    specializer: SPECIALIZE_node_call_x,
    dumper: DUMP_node_call_x,
    replacer: REPLACE_node_call_x,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_call_x_struct>>(),
    children: CHILDREN_node_call_x,
    nkept: 0,
    kslots: KSLOTS_node_call_x,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_call_x_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_call_x_struct>>() <= 8);
impl NodeStruct for node_call_x_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_call_x } }

#[allow(non_upper_case_globals)]
pub static KIND_node_send_sym: NodeKind = NodeKind {
    name: "node_send_sym",
    default_dispatcher: DISPATCH_node_send_sym,
    hash_func: HASH_node_send_sym,
    profile: PROF_node_send_sym,
    holes: 0,
    specializer: SPECIALIZE_node_send_sym,
    dumper: DUMP_node_send_sym,
    replacer: REPLACE_node_send_sym,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_send_sym_struct>>(),
    children: CHILDREN_node_send_sym,
    nkept: 1,
    kslots: KSLOTS_node_send_sym,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_send_sym_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_send_sym_struct>>() <= 8);
impl NodeStruct for node_send_sym_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_send_sym } }

#[allow(non_upper_case_globals)]
pub static KIND_node_attrasgn: NodeKind = NodeKind {
    name: "node_attrasgn",
    default_dispatcher: DISPATCH_node_attrasgn,
    hash_func: HASH_node_attrasgn,
    profile: PROF_node_attrasgn,
    holes: 1,
    specializer: SPECIALIZE_node_attrasgn,
    dumper: DUMP_node_attrasgn,
    replacer: REPLACE_node_attrasgn,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_attrasgn_struct>>(),
    children: CHILDREN_node_attrasgn,
    nkept: 0,
    kslots: KSLOTS_node_attrasgn,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_attrasgn_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_attrasgn_struct>>() <= 8);
impl NodeStruct for node_attrasgn_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_attrasgn } }

#[allow(non_upper_case_globals)]
pub static KIND_node_super: NodeKind = NodeKind {
    name: "node_super",
    default_dispatcher: DISPATCH_node_super,
    hash_func: HASH_node_super,
    profile: PROF_node_super,
    holes: 1,
    specializer: SPECIALIZE_node_super,
    dumper: DUMP_node_super,
    replacer: REPLACE_node_super,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_super_struct>>(),
    children: CHILDREN_node_super,
    nkept: 0,
    kslots: KSLOTS_node_super,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_super_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_super_struct>>() <= 8);
impl NodeStruct for node_super_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_super } }

#[allow(non_upper_case_globals)]
pub static KIND_node_yield: NodeKind = NodeKind {
    name: "node_yield",
    default_dispatcher: DISPATCH_node_yield,
    hash_func: HASH_node_yield,
    profile: PROF_node_yield,
    holes: 0,
    specializer: SPECIALIZE_node_yield,
    dumper: DUMP_node_yield,
    replacer: REPLACE_node_yield,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_yield_struct>>(),
    children: CHILDREN_node_yield,
    nkept: 0,
    kslots: KSLOTS_node_yield,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_yield_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_yield_struct>>() <= 8);
impl NodeStruct for node_yield_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_yield } }

#[allow(non_upper_case_globals)]
pub static KIND_node_yield_x: NodeKind = NodeKind {
    name: "node_yield_x",
    default_dispatcher: DISPATCH_node_yield_x,
    hash_func: HASH_node_yield_x,
    profile: PROF_node_yield_x,
    holes: 0,
    specializer: SPECIALIZE_node_yield_x,
    dumper: DUMP_node_yield_x,
    replacer: REPLACE_node_yield_x,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_yield_x_struct>>(),
    children: CHILDREN_node_yield_x,
    nkept: 0,
    kslots: KSLOTS_node_yield_x,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_yield_x_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_yield_x_struct>>() <= 8);
impl NodeStruct for node_yield_x_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_yield_x } }

#[allow(non_upper_case_globals)]
pub static KIND_node_block_given: NodeKind = NodeKind {
    name: "node_block_given",
    default_dispatcher: DISPATCH_node_block_given,
    hash_func: HASH_node_block_given,
    profile: PROF_node_block_given,
    holes: 0,
    specializer: SPECIALIZE_node_block_given,
    dumper: DUMP_node_block_given,
    replacer: REPLACE_node_block_given,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_block_given_struct>>(),
    children: CHILDREN_node_block_given,
    nkept: 0,
    kslots: KSLOTS_node_block_given,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_block_given_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_block_given_struct>>() <= 8);
impl NodeStruct for node_block_given_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_block_given } }

#[allow(non_upper_case_globals)]
pub static KIND_node_lambda: NodeKind = NodeKind {
    name: "node_lambda",
    default_dispatcher: DISPATCH_node_lambda,
    hash_func: HASH_node_lambda,
    profile: PROF_node_lambda,
    holes: 0,
    specializer: SPECIALIZE_node_lambda,
    dumper: DUMP_node_lambda,
    replacer: REPLACE_node_lambda,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_lambda_struct>>(),
    children: CHILDREN_node_lambda,
    nkept: 0,
    kslots: KSLOTS_node_lambda,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_lambda_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_lambda_struct>>() <= 8);
impl NodeStruct for node_lambda_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_lambda } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_plus: NodeKind = NodeKind {
    name: "node_opt_plus",
    default_dispatcher: DISPATCH_node_opt_plus,
    hash_func: HASH_node_opt_plus,
    profile: PROF_node_opt_plus,
    holes: 1,
    specializer: SPECIALIZE_node_opt_plus,
    dumper: DUMP_node_opt_plus,
    replacer: REPLACE_node_opt_plus,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_plus_struct>>(),
    children: CHILDREN_node_opt_plus,
    nkept: 2,
    kslots: KSLOTS_node_opt_plus,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_plus_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_plus_struct>>() <= 8);
impl NodeStruct for node_opt_plus_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_plus } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_minus: NodeKind = NodeKind {
    name: "node_opt_minus",
    default_dispatcher: DISPATCH_node_opt_minus,
    hash_func: HASH_node_opt_minus,
    profile: PROF_node_opt_minus,
    holes: 1,
    specializer: SPECIALIZE_node_opt_minus,
    dumper: DUMP_node_opt_minus,
    replacer: REPLACE_node_opt_minus,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_minus_struct>>(),
    children: CHILDREN_node_opt_minus,
    nkept: 2,
    kslots: KSLOTS_node_opt_minus,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_minus_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_minus_struct>>() <= 8);
impl NodeStruct for node_opt_minus_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_minus } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_mul: NodeKind = NodeKind {
    name: "node_opt_mul",
    default_dispatcher: DISPATCH_node_opt_mul,
    hash_func: HASH_node_opt_mul,
    profile: PROF_node_opt_mul,
    holes: 1,
    specializer: SPECIALIZE_node_opt_mul,
    dumper: DUMP_node_opt_mul,
    replacer: REPLACE_node_opt_mul,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_mul_struct>>(),
    children: CHILDREN_node_opt_mul,
    nkept: 2,
    kslots: KSLOTS_node_opt_mul,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_mul_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_mul_struct>>() <= 8);
impl NodeStruct for node_opt_mul_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_mul } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_div: NodeKind = NodeKind {
    name: "node_opt_div",
    default_dispatcher: DISPATCH_node_opt_div,
    hash_func: HASH_node_opt_div,
    profile: PROF_node_opt_div,
    holes: 1,
    specializer: SPECIALIZE_node_opt_div,
    dumper: DUMP_node_opt_div,
    replacer: REPLACE_node_opt_div,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_div_struct>>(),
    children: CHILDREN_node_opt_div,
    nkept: 2,
    kslots: KSLOTS_node_opt_div,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_div_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_div_struct>>() <= 8);
impl NodeStruct for node_opt_div_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_div } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_pow: NodeKind = NodeKind {
    name: "node_opt_pow",
    default_dispatcher: DISPATCH_node_opt_pow,
    hash_func: HASH_node_opt_pow,
    profile: PROF_node_opt_pow,
    holes: 1,
    specializer: SPECIALIZE_node_opt_pow,
    dumper: DUMP_node_opt_pow,
    replacer: REPLACE_node_opt_pow,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_pow_struct>>(),
    children: CHILDREN_node_opt_pow,
    nkept: 2,
    kslots: KSLOTS_node_opt_pow,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_pow_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_pow_struct>>() <= 8);
impl NodeStruct for node_opt_pow_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_pow } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_mod: NodeKind = NodeKind {
    name: "node_opt_mod",
    default_dispatcher: DISPATCH_node_opt_mod,
    hash_func: HASH_node_opt_mod,
    profile: PROF_node_opt_mod,
    holes: 1,
    specializer: SPECIALIZE_node_opt_mod,
    dumper: DUMP_node_opt_mod,
    replacer: REPLACE_node_opt_mod,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_mod_struct>>(),
    children: CHILDREN_node_opt_mod,
    nkept: 2,
    kslots: KSLOTS_node_opt_mod,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_mod_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_mod_struct>>() <= 8);
impl NodeStruct for node_opt_mod_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_mod } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_lt: NodeKind = NodeKind {
    name: "node_opt_lt",
    default_dispatcher: DISPATCH_node_opt_lt,
    hash_func: HASH_node_opt_lt,
    profile: PROF_node_opt_lt,
    holes: 1,
    specializer: SPECIALIZE_node_opt_lt,
    dumper: DUMP_node_opt_lt,
    replacer: REPLACE_node_opt_lt,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_lt_struct>>(),
    children: CHILDREN_node_opt_lt,
    nkept: 2,
    kslots: KSLOTS_node_opt_lt,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_lt_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_lt_struct>>() <= 8);
impl NodeStruct for node_opt_lt_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_lt } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_le: NodeKind = NodeKind {
    name: "node_opt_le",
    default_dispatcher: DISPATCH_node_opt_le,
    hash_func: HASH_node_opt_le,
    profile: PROF_node_opt_le,
    holes: 1,
    specializer: SPECIALIZE_node_opt_le,
    dumper: DUMP_node_opt_le,
    replacer: REPLACE_node_opt_le,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_le_struct>>(),
    children: CHILDREN_node_opt_le,
    nkept: 2,
    kslots: KSLOTS_node_opt_le,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_le_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_le_struct>>() <= 8);
impl NodeStruct for node_opt_le_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_le } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_gt: NodeKind = NodeKind {
    name: "node_opt_gt",
    default_dispatcher: DISPATCH_node_opt_gt,
    hash_func: HASH_node_opt_gt,
    profile: PROF_node_opt_gt,
    holes: 1,
    specializer: SPECIALIZE_node_opt_gt,
    dumper: DUMP_node_opt_gt,
    replacer: REPLACE_node_opt_gt,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_gt_struct>>(),
    children: CHILDREN_node_opt_gt,
    nkept: 2,
    kslots: KSLOTS_node_opt_gt,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_gt_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_gt_struct>>() <= 8);
impl NodeStruct for node_opt_gt_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_gt } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_ge: NodeKind = NodeKind {
    name: "node_opt_ge",
    default_dispatcher: DISPATCH_node_opt_ge,
    hash_func: HASH_node_opt_ge,
    profile: PROF_node_opt_ge,
    holes: 1,
    specializer: SPECIALIZE_node_opt_ge,
    dumper: DUMP_node_opt_ge,
    replacer: REPLACE_node_opt_ge,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_ge_struct>>(),
    children: CHILDREN_node_opt_ge,
    nkept: 2,
    kslots: KSLOTS_node_opt_ge,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_ge_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_ge_struct>>() <= 8);
impl NodeStruct for node_opt_ge_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_ge } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_eq: NodeKind = NodeKind {
    name: "node_opt_eq",
    default_dispatcher: DISPATCH_node_opt_eq,
    hash_func: HASH_node_opt_eq,
    profile: PROF_node_opt_eq,
    holes: 1,
    specializer: SPECIALIZE_node_opt_eq,
    dumper: DUMP_node_opt_eq,
    replacer: REPLACE_node_opt_eq,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_eq_struct>>(),
    children: CHILDREN_node_opt_eq,
    nkept: 2,
    kslots: KSLOTS_node_opt_eq,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_eq_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_eq_struct>>() <= 8);
impl NodeStruct for node_opt_eq_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_eq } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_neq: NodeKind = NodeKind {
    name: "node_opt_neq",
    default_dispatcher: DISPATCH_node_opt_neq,
    hash_func: HASH_node_opt_neq,
    profile: PROF_node_opt_neq,
    holes: 1,
    specializer: SPECIALIZE_node_opt_neq,
    dumper: DUMP_node_opt_neq,
    replacer: REPLACE_node_opt_neq,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_neq_struct>>(),
    children: CHILDREN_node_opt_neq,
    nkept: 2,
    kslots: KSLOTS_node_opt_neq,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_neq_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_neq_struct>>() <= 8);
impl NodeStruct for node_opt_neq_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_neq } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_ltlt: NodeKind = NodeKind {
    name: "node_opt_ltlt",
    default_dispatcher: DISPATCH_node_opt_ltlt,
    hash_func: HASH_node_opt_ltlt,
    profile: PROF_node_opt_ltlt,
    holes: 1,
    specializer: SPECIALIZE_node_opt_ltlt,
    dumper: DUMP_node_opt_ltlt,
    replacer: REPLACE_node_opt_ltlt,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_ltlt_struct>>(),
    children: CHILDREN_node_opt_ltlt,
    nkept: 2,
    kslots: KSLOTS_node_opt_ltlt,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_ltlt_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_ltlt_struct>>() <= 8);
impl NodeStruct for node_opt_ltlt_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_ltlt } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_gtgt: NodeKind = NodeKind {
    name: "node_opt_gtgt",
    default_dispatcher: DISPATCH_node_opt_gtgt,
    hash_func: HASH_node_opt_gtgt,
    profile: PROF_node_opt_gtgt,
    holes: 1,
    specializer: SPECIALIZE_node_opt_gtgt,
    dumper: DUMP_node_opt_gtgt,
    replacer: REPLACE_node_opt_gtgt,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_gtgt_struct>>(),
    children: CHILDREN_node_opt_gtgt,
    nkept: 2,
    kslots: KSLOTS_node_opt_gtgt,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_gtgt_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_gtgt_struct>>() <= 8);
impl NodeStruct for node_opt_gtgt_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_gtgt } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_xor: NodeKind = NodeKind {
    name: "node_opt_xor",
    default_dispatcher: DISPATCH_node_opt_xor,
    hash_func: HASH_node_opt_xor,
    profile: PROF_node_opt_xor,
    holes: 1,
    specializer: SPECIALIZE_node_opt_xor,
    dumper: DUMP_node_opt_xor,
    replacer: REPLACE_node_opt_xor,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_xor_struct>>(),
    children: CHILDREN_node_opt_xor,
    nkept: 2,
    kslots: KSLOTS_node_opt_xor,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_xor_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_xor_struct>>() <= 8);
impl NodeStruct for node_opt_xor_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_xor } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_and: NodeKind = NodeKind {
    name: "node_opt_and",
    default_dispatcher: DISPATCH_node_opt_and,
    hash_func: HASH_node_opt_and,
    profile: PROF_node_opt_and,
    holes: 1,
    specializer: SPECIALIZE_node_opt_and,
    dumper: DUMP_node_opt_and,
    replacer: REPLACE_node_opt_and,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_and_struct>>(),
    children: CHILDREN_node_opt_and,
    nkept: 2,
    kslots: KSLOTS_node_opt_and,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_and_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_and_struct>>() <= 8);
impl NodeStruct for node_opt_and_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_and } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_or: NodeKind = NodeKind {
    name: "node_opt_or",
    default_dispatcher: DISPATCH_node_opt_or,
    hash_func: HASH_node_opt_or,
    profile: PROF_node_opt_or,
    holes: 1,
    specializer: SPECIALIZE_node_opt_or,
    dumper: DUMP_node_opt_or,
    replacer: REPLACE_node_opt_or,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_or_struct>>(),
    children: CHILDREN_node_opt_or,
    nkept: 2,
    kslots: KSLOTS_node_opt_or,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_or_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_or_struct>>() <= 8);
impl NodeStruct for node_opt_or_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_or } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_aref: NodeKind = NodeKind {
    name: "node_opt_aref",
    default_dispatcher: DISPATCH_node_opt_aref,
    hash_func: HASH_node_opt_aref,
    profile: PROF_node_opt_aref,
    holes: 1,
    specializer: SPECIALIZE_node_opt_aref,
    dumper: DUMP_node_opt_aref,
    replacer: REPLACE_node_opt_aref,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_aref_struct>>(),
    children: CHILDREN_node_opt_aref,
    nkept: 2,
    kslots: KSLOTS_node_opt_aref,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_aref_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_aref_struct>>() <= 8);
impl NodeStruct for node_opt_aref_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_aref } }

#[allow(non_upper_case_globals)]
pub static KIND_node_opt_aset: NodeKind = NodeKind {
    name: "node_opt_aset",
    default_dispatcher: DISPATCH_node_opt_aset,
    hash_func: HASH_node_opt_aset,
    profile: PROF_node_opt_aset,
    holes: 1,
    specializer: SPECIALIZE_node_opt_aset,
    dumper: DUMP_node_opt_aset,
    replacer: REPLACE_node_opt_aset,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_opt_aset_struct>>(),
    children: CHILDREN_node_opt_aset,
    nkept: 3,
    kslots: KSLOTS_node_opt_aset,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_opt_aset_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_opt_aset_struct>>() <= 8);
impl NodeStruct for node_opt_aset_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_opt_aset } }

#[allow(non_upper_case_globals)]
pub static KIND_node_method_entry: NodeKind = NodeKind {
    name: "node_method_entry",
    default_dispatcher: DISPATCH_node_method_entry,
    hash_func: HASH_node_method_entry,
    profile: PROF_node_method_entry,
    holes: 1,
    specializer: SPECIALIZE_node_method_entry,
    dumper: DUMP_node_method_entry,
    replacer: REPLACE_node_method_entry,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_method_entry_struct>>(),
    children: CHILDREN_node_method_entry,
    nkept: 0,
    kslots: KSLOTS_node_method_entry,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_method_entry_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_method_entry_struct>>() <= 8);
impl NodeStruct for node_method_entry_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_method_entry } }

#[allow(non_upper_case_globals)]
pub static KIND_node_block_entry: NodeKind = NodeKind {
    name: "node_block_entry",
    default_dispatcher: DISPATCH_node_block_entry,
    hash_func: HASH_node_block_entry,
    profile: PROF_node_block_entry,
    holes: 1,
    specializer: SPECIALIZE_node_block_entry,
    dumper: DUMP_node_block_entry,
    replacer: REPLACE_node_block_entry,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_block_entry_struct>>(),
    children: CHILDREN_node_block_entry,
    nkept: 0,
    kslots: KSLOTS_node_block_entry,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_block_entry_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_block_entry_struct>>() <= 8);
impl NodeStruct for node_block_entry_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_block_entry } }

#[allow(non_upper_case_globals)]
pub static KIND_node_def: NodeKind = NodeKind {
    name: "node_def",
    default_dispatcher: DISPATCH_node_def,
    hash_func: HASH_node_def,
    profile: PROF_node_def,
    holes: 0,
    specializer: SPECIALIZE_node_def,
    dumper: DUMP_node_def,
    replacer: REPLACE_node_def,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_def_struct>>(),
    children: CHILDREN_node_def,
    nkept: 0,
    kslots: KSLOTS_node_def,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_def_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_def_struct>>() <= 8);
impl NodeStruct for node_def_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_def } }

#[allow(non_upper_case_globals)]
pub static KIND_node_singleton_def: NodeKind = NodeKind {
    name: "node_singleton_def",
    default_dispatcher: DISPATCH_node_singleton_def,
    hash_func: HASH_node_singleton_def,
    profile: PROF_node_singleton_def,
    holes: 0,
    specializer: SPECIALIZE_node_singleton_def,
    dumper: DUMP_node_singleton_def,
    replacer: REPLACE_node_singleton_def,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_singleton_def_struct>>(),
    children: CHILDREN_node_singleton_def,
    nkept: 1,
    kslots: KSLOTS_node_singleton_def,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_singleton_def_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_singleton_def_struct>>() <= 8);
impl NodeStruct for node_singleton_def_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_singleton_def } }

#[allow(non_upper_case_globals)]
pub static KIND_node_class: NodeKind = NodeKind {
    name: "node_class",
    default_dispatcher: DISPATCH_node_class,
    hash_func: HASH_node_class,
    profile: PROF_node_class,
    holes: 0,
    specializer: SPECIALIZE_node_class,
    dumper: DUMP_node_class,
    replacer: REPLACE_node_class,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_class_struct>>(),
    children: CHILDREN_node_class,
    nkept: 0,
    kslots: KSLOTS_node_class,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_class_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_class_struct>>() <= 8);
impl NodeStruct for node_class_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_class } }

#[allow(non_upper_case_globals)]
pub static KIND_node_module: NodeKind = NodeKind {
    name: "node_module",
    default_dispatcher: DISPATCH_node_module,
    hash_func: HASH_node_module,
    profile: PROF_node_module,
    holes: 0,
    specializer: SPECIALIZE_node_module,
    dumper: DUMP_node_module,
    replacer: REPLACE_node_module,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_module_struct>>(),
    children: CHILDREN_node_module,
    nkept: 0,
    kslots: KSLOTS_node_module,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_module_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_module_struct>>() <= 8);
impl NodeStruct for node_module_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_module } }

#[allow(non_upper_case_globals)]
pub static KIND_node_sclass: NodeKind = NodeKind {
    name: "node_sclass",
    default_dispatcher: DISPATCH_node_sclass,
    hash_func: HASH_node_sclass,
    profile: PROF_node_sclass,
    holes: 0,
    specializer: SPECIALIZE_node_sclass,
    dumper: DUMP_node_sclass,
    replacer: REPLACE_node_sclass,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_sclass_struct>>(),
    children: CHILDREN_node_sclass,
    nkept: 1,
    kslots: KSLOTS_node_sclass,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_sclass_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_sclass_struct>>() <= 8);
impl NodeStruct for node_sclass_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_sclass } }

#[allow(non_upper_case_globals)]
pub static KIND_node_alias: NodeKind = NodeKind {
    name: "node_alias",
    default_dispatcher: DISPATCH_node_alias,
    hash_func: HASH_node_alias,
    profile: PROF_node_alias,
    holes: 0,
    specializer: SPECIALIZE_node_alias,
    dumper: DUMP_node_alias,
    replacer: REPLACE_node_alias,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_alias_struct>>(),
    children: CHILDREN_node_alias,
    nkept: 2,
    kslots: KSLOTS_node_alias,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_alias_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_alias_struct>>() <= 8);
impl NodeStruct for node_alias_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_alias } }

#[allow(non_upper_case_globals)]
pub static KIND_node_gvar_alias: NodeKind = NodeKind {
    name: "node_gvar_alias",
    default_dispatcher: DISPATCH_node_gvar_alias,
    hash_func: HASH_node_gvar_alias,
    profile: PROF_node_gvar_alias,
    holes: 0,
    specializer: SPECIALIZE_node_gvar_alias,
    dumper: DUMP_node_gvar_alias,
    replacer: REPLACE_node_gvar_alias,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_gvar_alias_struct>>(),
    children: CHILDREN_node_gvar_alias,
    nkept: 0,
    kslots: KSLOTS_node_gvar_alias,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_gvar_alias_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_gvar_alias_struct>>() <= 8);
impl NodeStruct for node_gvar_alias_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_gvar_alias } }

#[allow(non_upper_case_globals)]
pub static KIND_node_undef: NodeKind = NodeKind {
    name: "node_undef",
    default_dispatcher: DISPATCH_node_undef,
    hash_func: HASH_node_undef,
    profile: PROF_node_undef,
    holes: 0,
    specializer: SPECIALIZE_node_undef,
    dumper: DUMP_node_undef,
    replacer: REPLACE_node_undef,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_undef_struct>>(),
    children: CHILDREN_node_undef,
    nkept: 0,
    kslots: KSLOTS_node_undef,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_undef_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_undef_struct>>() <= 8);
impl NodeStruct for node_undef_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_undef } }

#[allow(non_upper_case_globals)]
pub static KIND_node_masgn: NodeKind = NodeKind {
    name: "node_masgn",
    default_dispatcher: DISPATCH_node_masgn,
    hash_func: HASH_node_masgn,
    profile: PROF_node_masgn,
    holes: 0,
    specializer: SPECIALIZE_node_masgn,
    dumper: DUMP_node_masgn,
    replacer: REPLACE_node_masgn,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_masgn_struct>>(),
    children: CHILDREN_node_masgn,
    nkept: 1,
    kslots: KSLOTS_node_masgn,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_masgn_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_masgn_struct>>() <= 8);
impl NodeStruct for node_masgn_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_masgn } }

#[allow(non_upper_case_globals)]
pub static KIND_node_masgn_elem: NodeKind = NodeKind {
    name: "node_masgn_elem",
    default_dispatcher: DISPATCH_node_masgn_elem,
    hash_func: HASH_node_masgn_elem,
    profile: PROF_node_masgn_elem,
    holes: 0,
    specializer: SPECIALIZE_node_masgn_elem,
    dumper: DUMP_node_masgn_elem,
    replacer: REPLACE_node_masgn_elem,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_masgn_elem_struct>>(),
    children: CHILDREN_node_masgn_elem,
    nkept: 0,
    kslots: KSLOTS_node_masgn_elem,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_masgn_elem_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_masgn_elem_struct>>() <= 8);
impl NodeStruct for node_masgn_elem_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_masgn_elem } }

#[allow(non_upper_case_globals)]
pub static KIND_node_unsupported: NodeKind = NodeKind {
    name: "node_unsupported",
    default_dispatcher: DISPATCH_node_unsupported,
    hash_func: HASH_node_unsupported,
    profile: PROF_node_unsupported,
    holes: 0,
    specializer: SPECIALIZE_node_unsupported,
    dumper: DUMP_node_unsupported,
    replacer: REPLACE_node_unsupported,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_unsupported_struct>>(),
    children: CHILDREN_node_unsupported,
    nkept: 0,
    kslots: KSLOTS_node_unsupported,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_unsupported_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_unsupported_struct>>() <= 8);
impl NodeStruct for node_unsupported_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_unsupported } }

#[allow(non_upper_case_globals)]
pub static KIND_node_special: NodeKind = NodeKind {
    name: "node_special",
    default_dispatcher: DISPATCH_node_special,
    hash_func: HASH_node_special,
    profile: PROF_node_special,
    holes: 0,
    specializer: SPECIALIZE_node_special,
    dumper: DUMP_node_special,
    replacer: REPLACE_node_special,
    no_inline: false,
    size: std::mem::size_of::<NodeOf<node_special_struct>>(),
    children: CHILDREN_node_special,
    nkept: 0,
    kslots: KSLOTS_node_special,
};
const _: () = assert!(std::mem::size_of::<NodeOf<node_special_struct>>() % 8 == 0 && std::mem::align_of::<NodeOf<node_special_struct>>() <= 8);
impl NodeStruct for node_special_struct { #[inline(always)] fn kind() -> &'static NodeKind { &KIND_node_special } }

