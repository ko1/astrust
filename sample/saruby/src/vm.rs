// VM core: execution context, frames, blocks, methods, classes, calls, exceptions.
#![allow(clippy::missing_safety_doc)]
use crate::heap::{obj_flags, obj_klass, obj_set_flags, obj_set_klass, Member, MemberOps};
use crate::gc::{EdgeVisitor, Saruby, RootVisitor};
use crate::node::{NodePtr, DispatchFn};
use crate::object::*;
#[allow(unused_imports)]
use crate::heap::no_legacy_body::*;   // no object accessor (docs/safe_heap.md)
use crate::symbol::{intern, intern_str, s, sym_str};
use crate::value::*;
pub use crate::stack::*;
use crate::fxhash::HashMap;
use std::cell::{Cell, OnceCell, RefCell};

// ---- non-local exits -----------------------------------------------------------

/// The error side of RV carries no data: the kind and payload are in the Ctx, so
/// `Result<Value, Esc>` is one register (Value is never 0, Err is the 0 niche).
#[derive(Debug, Clone, Copy)]
pub struct Esc;
pub type RV = Result<Value, Esc>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum EscKind { None, Raise, Break, Next, Return, LoopBreak, LoopNext, Retry, Throw, Redo, Exit }

// ---- code descriptors --------------------------------------------------------------

/// nid: the prism node id of the definition (error_highlight of an ArgumentError at the callee)
pub struct CodeInfo { pub file: &'static str, pub label: String, pub line: u32, pub end_line: u32, pub nid: u32 }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IseqKind { Method, Block, Lambda, Class, Top, Eval, Main }

pub struct KwParam { pub name: Sym, pub slot: u32, pub default: Option<NodePtr>, pub required: bool, pub static_default: bool }

#[derive(Default)]
pub struct Params {
    pub lead: Vec<u32>,
    pub opt: Vec<(u32, NodePtr)>,      // (slot, assignment node evaluated when the arg is missing)
    pub rest: Option<u32>,
    pub post: Vec<u32>,
    pub kw: Vec<KwParam>,
    pub kwrest: Option<u32>,
    pub no_kw: bool,                    // **nil
    pub block: Option<u32>,
    pub destructure: Vec<NodePtr>,      // run after setup: ((a, b)) params
    pub forwarding: bool,               // (...)
    pub has_trailing_comma: bool,       // |a,| in blocks
    pub anon_rest: bool,
    pub anon_kwrest: bool,
    pub anon_block: bool,
    pub slot_names: Vec<(u32, Sym)>,    // parameter slot -> name
}

pub struct Iseq {
    pub body: NodePtr,
    pub entry: NodePtr,                 // node_method_entry over body (required-params-only methods), else null
    pub bentry: NodePtr,                // node_block_entry over body (required-params-only blocks), else null
    pub kentry: NodePtr,                // dense keyword method: entry taking lead + every keyword in order, else null
    pub dentry: NodePtr,                // dense keyword method without required keywords: entry taking lead only (defaults run)
    pub body_used: std::cell::Cell<bool>, // a block with bentry (method with kentry) was also run through its body: bake the body too
    pub nlocals: u32,                   // frame size including self (0) and env (1)
    pub params: Params,
    pub env_size: u32,
    pub env_params: Vec<(u32, u32)>,    // captured params: (slot, env index)
    pub info: CodeInfo,
    pub kind: IseqKind,
    pub simple: bool,                   // lead-only params at slots 2.. and no env
    pub lead_only: bool,                // only lead params (env allowed)
    pub name: Sym,
    pub local_names: Vec<(Sym, i32, i32)>, // (name, slot or -1, env index or -1)
    pub arity: i32,
    pub uses_block: bool,
    pub parent: std::cell::Cell<*const Iseq>,          // lexically enclosing iseq (set when it is finished)
    pub outer_names: Vec<(Sym, u32, u32)>,             // eval: the binding's names (name, hops, idx)
    pub outer_vars: Vec<Sym>,                          // block: outer variables it uses, `yield` if it yields (Ractor.new)
    pub ruby2_keywords: std::cell::Cell<bool>,         // Module#ruby2_keywords: flag a trailing keyword Hash in *rest
    pub traced: bool,                                  // compiled with trace points (TRACE_COMPILE)
    pub arrow: std::cell::Cell<bool>,                  // a `->` literal's (never a Kernel#lambda call)
    pub end_once: std::cell::Cell<u8>,                 // END { }'s body: 1, 2 once registered (it registers once)
}

impl Iseq {
    /// The entry a call with lead positional arguments and no keywords may take (null: none).
    #[inline(always)]
    pub fn plain_entry(&self) -> NodePtr { if self.entry.is_null() { self.dentry } else { self.entry } }
}

// ---- blocks ---------------------------------------------------------------------------

/// (the data as `recv()` and the block's arguments as slots, the block passed to this block, `outer`: the block this one was made for, or null).
/// A builtin reaches its caller's block only through `outer`: capturing the Cfunc block promotes it with it.
pub type CBlockFn = for<'a> fn(&mut Ctx, crate::args::Args<'a>, Blk<'a>, Blk<'a>) -> RV;

/// The block a builtin was given (H4 as a type): valid for the call `'a` only, so the compiler rejects
/// keeping it in anything that outlives the call, and it has no conversion to an integer. To keep a
/// block, make it a Proc (`block_to_proc`), which copies it to the heap with its outer blocks.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Blk<'a>(*const Block, std::marker::PhantomData<&'a Block>);
impl<'a> Blk<'a> {
    pub const NONE: Blk<'static> = Blk(std::ptr::null(), std::marker::PhantomData);
    #[inline(always)] pub fn is_null(self) -> bool { self.0.is_null() }
    #[inline(always)] pub fn of(b: &'a Block) -> Blk<'a> { Blk(b, std::marker::PhantomData) }
}
/// The VM's side of H4: a frame's or a call's block pointer, alive while the callee runs.
/// heap_audit.rb keeps it out of builtins (a builtin must not turn an address into a block).
#[inline(always)]
pub(crate) fn vm_blk<'a>(p: *const Block) -> Blk<'a> { Blk(p, std::marker::PhantomData) }

/// A call's block as a reference.
#[inline(always)]
fn blk_ref<'a>(p: *const Block) -> &'a Block {
    // SAFETY: a frame's or a call's block (vm_blk), alive while the callee runs
    unsafe { &*p }
}

/// What the block-taking VM entry points accept: a builtin's `Blk`, or the VM's own pointer.
pub trait BlkArg: Copy { fn ptr(self) -> *const Block; }
impl BlkArg for *const Block { #[inline(always)] fn ptr(self) -> *const Block { self } }
impl BlkArg for Blk<'_> { #[inline(always)] fn ptr(self) -> *const Block { self.0 } }
impl BlkArg for &Block { #[inline(always)] fn ptr(self) -> *const Block { self } }

/// Method / Cfunc / Proc keep their Value in `Block.data`.
#[derive(Clone, Copy)]
pub enum BlockKind { Iseq(*const Iseq), Sym(Sym), Method, Cfunc(CBlockFn), Proc }

/// Value fields are Members: the collector updates them through the shared pointers frames hold (Frame.blk).
/// A Block is heap-owned only as ProcData.blk, written through proc_data_mut (barriered); elsewhere it is on a
/// machine stack (main's: a root; a fiber's: the Fiber is kept remembered).  A store through `&` needs a `Wb`.
pub struct Block {
    pub kind: BlockKind,
    pub data: Member,   // Method: the Method object; Cfunc: its data; Proc: the Proc (NIL otherwise)
    pub self_: Member,
    pub env: Member,
    pub me: *const MethodEntry,
    pub outer_blk: *const Block,
    pub cref: *const Cref,
    pub home_id: u64,
    pub tag: u64,
    pub proc_val: Member,
    pub defined_class: Member,
}
impl Clone for Block {
    /// A bitwise copy, as when Block was Copy: field by field, LLVM no longer copies it with wide moves (closures +2-4 %).
    #[inline(always)]
    fn clone(&self) -> Block {
        // SAFETY: no drop glue; every field is plain data or a Member (a Cell of a Copy Value: what Cell::get reads); single-threaded
        unsafe { std::ptr::read(self) }
    }
}
// the bitwise clone above is sound only while Block has no drop glue
const _: () = assert!(!std::mem::needs_drop::<Block>());

impl Block {
    /// The block's Iseq (never freed: iseqs are leaked).
    #[inline(always)]
    pub fn iseq_ref(&self) -> Option<&'static Iseq> {
        // SAFETY: a BlockKind::Iseq pointer comes from a leaked Iseq
        if let BlockKind::Iseq(is) = self.kind { Some(unsafe { &*is }) } else { None }
    }
    pub fn cfunc(c: &mut Ctx, f: CBlockFn, data: Value) -> Block {
        let tag = c.next_serial();
        Block { kind: BlockKind::Cfunc(f), data: Member::new(data), self_: Member::new(NIL), env: Member::new(NIL), me: std::ptr::null(), outer_blk: std::ptr::null(),
                cref: std::ptr::null(), home_id: 0, tag, proc_val: Member::new(UNDEF), defined_class: Member::new(NIL) }
    }
    /// A Cfunc block that runs `outer` (the builtin's own block): `f` gets it as its last argument.
    pub fn cfunc_for(c: &mut Ctx, f: CBlockFn, data: Value, outer: impl BlkArg) -> Block {
        let mut b = Block::cfunc(c, f, data);
        b.outer_blk = outer.ptr();
        b
    }
}

// ---- methods ------------------------------------------------------------------------------

/// A builtin's entry: `(c, receiver slot, argument slots, block)` (the slots convention, docs/gc_moving_1c.md).
pub type CFunc = for<'a> fn(&mut Ctx, &'a crate::slots::Slot, &'a [crate::slots::Slot], Blk<'a>) -> RV;

pub const VISI_PUBLIC: u8 = 0;
pub const VISI_PRIVATE: u8 = 1;
pub const VISI_PROTECTED: u8 = 2;
pub const VISI_MODFUNC: u8 = 3;

#[derive(Clone, Copy)]
pub enum MKind { Iseq(*const Iseq), Cfunc(CFunc, i32), AttrReader(Sym), AttrWriter(Sym), Bmethod, Undef, ZSuper }

/// `body`: a Bmethod's Proc (NIL otherwise), a Member so the collector updates it through a shared reference.
/// It is written only before the entry is published (a class table's insert, which barriers the class): its
/// setters pass that class's `Wb`.  `owner` / `orig_owner` are classes (non-moving) in Cells the collector can still update.
pub struct MethodEntry { pub name: Sym, pub owner: std::cell::Cell<Value>, pub visi: std::cell::Cell<u8>, pub kind: MKind, pub orig_owner: std::cell::Cell<Value>, pub cref: *const Cref, pub body: MeBody }   // wb-audit: owner / orig_owner are classes, never young (alloc_fixed)
/// MethodEntry.body: given when the entry is made; no setter outside this file, and the one here restores a parked
/// copy (the same Proc) in an entry not yet published.
#[repr(transparent)]
pub struct MeBody(Member);
impl MeBody {
    #[inline(always)] pub const fn new(v: Value) -> MeBody { MeBody(Member::new(v)) }
    #[inline(always)] pub fn get(&self) -> Value { self.0.get() }
    #[inline(always)] fn restore_parked(&self, w: crate::heap::Wb<'_>, v: Value) { self.0.set_wb(w, v) }
}
impl MethodEntry {
    /// A copy for another owner (alias, visibility change, class dup ...): kind, cref and body carried over.
    pub fn derive(&self, owner: Value, visi: u8, orig_owner: Value) -> MethodEntry {
        MethodEntry { name: self.name, owner: owner.into(), visi: visi.into(), kind: self.kind, orig_owner: orig_owner.into(), cref: self.cref, body: MeBody::new(self.body.get()) }
    }
    /// The Proc of a Bmethod entry.
    #[inline] pub fn bmethod(&self) -> Option<Value> { matches!(self.kind, MKind::Bmethod).then(|| self.body.get()) }
}

pub fn new_me(name: Sym, owner: Value, visi: u8, kind: MKind) -> *const MethodEntry {
    Box::into_raw(Box::new(MethodEntry { name, owner: owner.into(), visi: visi.into(), kind, orig_owner: owner.into(), cref: std::ptr::null(), body: MeBody::new(NIL) }))
}
pub fn new_me_cref(name: Sym, owner: Value, visi: u8, kind: MKind, cref: *const Cref) -> *const MethodEntry {
    Box::into_raw(Box::new(MethodEntry { name, owner: owner.into(), visi: visi.into(), kind, orig_owner: owner.into(), cref, body: MeBody::new(NIL) }))
}
/// new_me_cref with a body (Refinement#import_methods' copies).
pub fn new_me_cref_body(name: Sym, owner: Value, visi: u8, kind: MKind, cref: *const Cref, body: Value) -> *const MethodEntry {
    Box::into_raw(Box::new(MethodEntry { name, owner: owner.into(), visi: visi.into(), kind, orig_owner: owner.into(), cref, body: MeBody::new(body) }))
}
/// A define_method entry whose body is Proc `p`.
pub fn new_bmethod_me(name: Sym, owner: Value, visi: u8, p: Value) -> *const MethodEntry {
    Box::into_raw(Box::new(MethodEntry { name, owner: owner.into(), visi: visi.into(), kind: MKind::Bmethod, orig_owner: owner.into(), cref: std::ptr::null(), body: MeBody::new(p) }))
}

// ---- lexical scope -------------------------------------------------------------------------

/// def_target: where a `def` in this scope defines (instance_eval / class_exec's target; NIL: klass).
/// Value fields are Cells: written in place (refinements) and by the GC through shared references.  No barrier:
/// every Cref is in vm.crefs, a root of each minor; `_rooted` keeps construction in this file, where it is pushed.
pub struct Cref { pub klass: Cell<Value>, pub prev: *const Cref, pub refinements: Cell<Value>, pub def_target: Cell<Value>, _rooted: () }   // wb-audit: a root (vm.crefs)

pub fn new_cref(klass: Value, prev: *const Cref) -> *const Cref { new_cref_target(klass, prev, NIL) }
/// instance_eval(String) on an object that had no singleton class pushes its class, with the object as
/// def_target: `def` / constant definitions make the singleton class (CRuby 4.0's lazy singleton cref).
#[inline] pub fn lazy_target(t: Value) -> bool { t.is_heap() && !is_class_or_module(t) }
/// The class of a lexical scope for constants: a lazy cref's singleton class counts once it exists.
pub fn cref_klass(c: &Ctx, cr: &Cref) -> Value {
    let o = cr.def_target.get();
    if !lazy_target(o) { return cr.klass.get(); }
    let k = class_of(o);
    if c.class(k).is_singleton && c.class(k).attached == o { k } else { cr.klass.get() }
}
pub fn new_cref_target(klass: Value, prev: *const Cref, def_target: Value) -> *const Cref {
    let p = Box::into_raw(Box::new(Cref { klass: Cell::new(klass), prev, refinements: Cell::new(NIL), def_target: Cell::new(def_target), _rooted: () })) as *const Cref;
    vm().crefs.borrow_mut().push(p);
    p
}
/// `cur` with `def` going to `t` (a method defined in instance_eval / class_exec keeps it for nested defs);
/// constants still resolve through cur's chain.
pub fn cref_with_def_target(c: &Ctx, cur: *const Cref, t: Value) -> *const Cref {
    let (klass, prev, refinements) = c.cref_ref(cur).map_or((vm().c_object.get(), std::ptr::null(), NIL), |x| (x.klass.get(), x.prev, x.refinements.get()));
    let found = vm().crefs.borrow().iter().rev().copied().find(|&p| c.cref_ref(p).is_some_and(|x|
        x.def_target.get() == t && x.klass.get() == klass && std::ptr::eq(x.prev, prev) && x.refinements.get() == refinements));
    if let Some(p) = found { return p; }
    let p = Box::into_raw(Box::new(Cref { klass: Cell::new(klass), prev, refinements: Cell::new(refinements), def_target: Cell::new(t), _rooted: () })) as *const Cref;
    vm().crefs.borrow_mut().push(p);
    p
}

// ---- inline caches -------------------------------------------------------------------------

// Bumped when a method table, a visibility or the hierarchy changes; call caches compare it.
// A static (not a Vm field): one load in baked code, and no `static mut` on the call path.
static METHOD_SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
#[inline(always)]
pub fn method_serial() -> u64 { METHOD_SERIAL.load(std::sync::atomic::Ordering::Relaxed) }
pub fn bump_method_serial() { METHOD_SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
// The serial's top bit is the pending-interrupt flag (CRuby's ec->interrupt_flag): set by the timer
// thread, a signal or handle_interrupt, it makes every cache compare miss, and the miss paths poll
// (thread::poll).  A cache filled while it is set holds the same method state, so stays valid.
const INT_BIT: u64 = 1 << 63;
#[inline(always)]
pub fn ints_pending() -> bool { (method_serial() as i64) < 0 }
/// Async-signal-safe (one atomic RMW).
pub fn set_ints() { METHOD_SERIAL.fetch_or(INT_BIT, std::sync::atomic::Ordering::Relaxed); }
pub fn clear_ints() { METHOD_SERIAL.fetch_and(!INT_BIT, std::sync::atomic::Ordering::Relaxed); }

// ---- tracing (TracePoint, set_trace_func; builtins/tracepoint.rs) --------------------------------
// Event bits as CRuby's RUBY_EVENT_*.  The mask is the union of the enabled hooks' events; it is
// read only on slow paths and in trace points that compile.rs puts into code compiled for tracing.
pub const EV_LINE: u32 = 0x1;
pub const EV_CLASS: u32 = 0x2;
pub const EV_END: u32 = 0x4;
pub const EV_CALL: u32 = 0x8;
pub const EV_RETURN: u32 = 0x10;
pub const EV_C_CALL: u32 = 0x20;
pub const EV_C_RETURN: u32 = 0x40;
pub const EV_RAISE: u32 = 0x80;
pub const EV_B_CALL: u32 = 0x100;
pub const EV_B_RETURN: u32 = 0x200;
pub const EV_THREAD_BEGIN: u32 = 0x400;
pub const EV_THREAD_END: u32 = 0x800;
pub const EV_SCRIPT_COMPILED: u32 = 0x2000;
pub const EV_RESCUE: u32 = 0x4000;
// EV_RAISE too: a builtin's raise names the builtin (tracepoint::invoke_cfunc_raise)
pub const EV_CALLS: u32 = EV_CALL | EV_RETURN | EV_C_CALL | EV_C_RETURN | EV_B_CALL | EV_B_RETURN | EV_RAISE;
static TRACE_MASK: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
#[inline(always)]
pub fn trace_mask() -> u32 { TRACE_MASK.load(std::sync::atomic::Ordering::Relaxed) }
/// While call events are traced, caches keep no fast path (fill_cc), so every call reaches invoke.
pub fn set_trace_mask(m: u32) {
    let old = TRACE_MASK.swap(m, std::sync::atomic::Ordering::Relaxed);
    if (old ^ m) & EV_CALLS != 0 { bump_method_serial(); }
    update_raise_hooks();
}
/// Code compiled from now on gets trace points (compile.rs); set by the first source that names
/// TracePoint or set_trace_func, or by creating a hook.
pub static TRACE_COMPILE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

// Inline caches (node @ref operands) keep their state in Cells: a site re-entered by recursion while it
// calls holds only `&` to its cache, so the callee's fills alias nothing.
#[derive(Default)]
// spec_klass: cc.klass while the entry it holds is the one baked into the site (call_spec_out); every
// write of fast clears it, since the baked callee reads that entry's nodes by its own layout
// bi: which inlinable builtin it holds, and for which receivers (inline_builtin::cache_key)
// poly: the other classes of a polymorphic site (call_slow)
pub struct CallCache {
    pub klass: Cell<u64>, pub serial: Cell<u64>, pub me: Cell<usize>, pub fast: Cell<usize>, pub fast_hash: Cell<u64>,
    pub fast_argc: Cell<u32>, pub poly_next: Cell<u32>, pub poly: OnceCell<Box<[CallCache; POLY_WAYS]>>,
    pub cfunc: Cell<Option<CFunc>>, pub arity: Cell<i32>, pub bi: Cell<u32>, pub spec_klass: Cell<u64>,
}
/// An operator site's call cache, made when the site first calls a method: most sites stay on
/// their Integer / Float / Array paths, and a node holding one word keeps the tree dense.
#[derive(Default)]
pub struct OpCc(OnceCell<Box<CallCache>>);
impl OpCc {
    #[inline(always)] pub fn get(&self) -> &CallCache { self.0.get_or_init(Default::default) }
    #[inline(always)] pub fn peek(&self) -> Option<&CallCache> { self.0.get().map(|b| &**b) }
}
/// A `yield` site: `seen` = the block iseq it ran (1: several), what the bake speculates on;
/// `fast` = the iseq whose entry is compiled into the site, set once its hash was checked.
#[derive(Default)]
pub struct YieldCache { pub fast: Cell<usize>, pub seen: Cell<usize> }
impl YieldCache {
    #[inline(always)]
    pub fn note(&self, is: usize) { let s = self.seen.get(); if s != is && s != 1 { self.seen.set(if s == 0 { is } else { 1 }); } }
}
#[derive(Default)]
pub struct ConstCache { pub serial: Cell<u64>, pub cref: Cell<usize>, pub val: Cell<u64> }
impl ConstCache {
    /// Unfilled and unregistered (serial 0 is never a live const_serial).
    pub fn reset(&self) { self.serial.set(0); }
}
#[derive(Default)]
pub struct IvarCache { pub klass: Cell<u64>, pub idx: Cell<u32> }
/// `when Klass` site: the class tested (pat), kind_serial then, and subject classes asked with the answer in bit 0
#[derive(Default)]
pub struct KindMemo { pub pat: Cell<u64>, pub ser: Cell<u64>, pub memo: [Cell<u64>; KIND_WAYS] }
pub const KIND_WAYS: usize = 8;
/// The memo entry of a subject class (classes sit 56 bytes apart: multiply to spread them).
#[inline(always)]
pub fn kind_way(k: u64) -> usize { (k.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 61) as usize }
/// Changes whenever a method or an ancestry does (both counters only grow).
#[inline(always)]
pub fn kind_serial() -> u64 { method_serial() + vm().hierarchy_serial.get() }

// ---- frames ---------------------------------------------------------------------------------

// node_method_entry flags
pub const ME_ENV: u32 = 1;    // the frame has a heap env
pub const ME_ID: u32 = 2;     // the frame needs an id: a block literal (or eval) in the body can return to it
pub const ME_LEAF: u32 = 4;   // the body cannot call, raise or observe a frame: no frame is made
pub const ME_LAMBDA: u32 = 8; // node_block_entry of a `->` literal: lambda frame (own return target)
pub const ME_NOCALL: u32 = 16; // the body has no call site: the entry restores c.frame from a register, not from the frame

pub const FK_METHOD: u8 = 0;
pub const FK_BLOCK: u8 = 1;
pub const FK_LAMBDA: u8 = 2;
pub const FK_TOP: u8 = 3;
pub const FK_CLASS: u8 = 4;
pub const FK_CFUNC: u8 = 5;
pub const FK_EVAL: u8 = 6;

#[repr(C)]
/// The part of a frame every call writes.  A `lite` frame (node_method_entry) is only this;
/// any other frame is the head of a FrameFull.
/// (blk, id) at 16: see FrameA16.
#[repr(C)]
pub struct Frame {
    pub prev: *mut Frame,
    pub me: *const MethodEntry,
    pub blk: *const Block,
    pub id: u64,          // return target: method frame id (blocks: the home method's; lambdas: own)
    pub fp: FpHead,       // the frame's self and env slots
    pub pos: Pos,         // the current line: where it is kept (a node's), read only when it is needed
    pub kind: u8,
    pub visi: u8,
    pub lite: bool,
    pub pad: std::cell::Cell<u8>,   // written with kind..lite as one word; bit 0: svar.rs
}

/// node_method_entry's frame, 16-aligned: (blk, id), which LLVM stores as one 16-byte word (0, 0 on a plain
/// call), cannot cross a cache line.  Crossing, on Zen 4 it costs a store slot (~1 cycle per call) in a
/// quarter of the stack positions, which the callers' frame sizes set.
#[repr(C, align(16))]
pub struct FrameA16 { pub f: Frame }

/// A source line as a frame keeps it: a reference to the line operand of the node being run (or of an
/// iseq), not the number.  A site then stores its own address, which specialized code shared by sites
/// at other lines computes from the tree's root, and no line number enters specialized code or its hash.
/// Tags: `i << 1 | 1`, a body's patch-bound copy (aot.rs): entry i of BOUND, a node's line; bit 1, a line
/// that is not a node's (an iseq's, LINE_0/1).  An untagged Pos is a node's: where error_highlight looks.
#[derive(Clone, Copy)]
#[repr(transparent)]
pub struct Pos(*const u32);
/// The node lines of bound line holes, by the index their code stores: chunks that never move, so a read is
/// two loads and no lock (a raise reads one per bound frame).  Written by the interpreter thread only.
const BOUND_CHUNK: usize = 1 << 12;
static BOUND: [std::sync::OnceLock<Box<[std::sync::atomic::AtomicPtr<u32>]>>; 4096] = [const { std::sync::OnceLock::new() }; 4096];
static BOUND_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
impl Pos {
    /// A node's line hole: `l` is the line field of its head.
    #[inline(always)] pub fn at(l: &'static u32) -> Pos { Pos(l) }
    /// A line that is not a node's (folds into the address computation: no extra instruction).
    #[inline(always)] pub fn info(l: &'static u32) -> Pos { Pos((l as *const u32).wrapping_byte_add(2)) }
    /// # Safety
    /// `p` is `i << 1 | 1` from `bind` (a hole the loader bound: aot.rs `hole_value`).
    #[inline(always)] pub const unsafe fn bound(p: *const u8) -> Pos { Pos(p as *const u32) }
    /// The immediate a bound copy stores for the line hole `l` of a node (None: the table is full).
    pub fn bind(l: &'static u32) -> Option<u64> {
        use std::sync::atomic::{AtomicPtr, Ordering::Relaxed};
        let i = BOUND_LEN.load(Relaxed);
        let chunk = BOUND.get(i / BOUND_CHUNK)?.get_or_init(|| (0..BOUND_CHUNK).map(|_| AtomicPtr::new(std::ptr::null_mut())).collect());
        chunk[i % BOUND_CHUNK].store((l as *const u32).cast_mut(), Relaxed);
        BOUND_LEN.store(i + 1, Relaxed);
        Some((i as u64) << 1 | 1)
    }
    fn cell(self) -> &'static u32 {
        let a = self.0.addr();
        let p = if a & 1 != 0 {
            let i = a >> 1;
            BOUND[i / BOUND_CHUNK].get().expect("bound line").get(i % BOUND_CHUNK).expect("bound line").load(std::sync::atomic::Ordering::Relaxed).cast_const()
        } else { self.0.map_addr(|a| a & !2) };
        // SAFETY: an untagged Pos is made only by `at`, a 2-tagged one by `info`, from a &'static u32; a bound one
        // names a BOUND entry, stored by `bind` from a &'static u32.
        unsafe { &*p }
    }
    #[inline]
    pub fn line(self) -> u32 { *self.cell() }
    /// The line, and the node at this position (its line is at offset 0 of the head; None: not a node's line).
    pub fn line_node(self) -> (u32, Option<NodePtr>) {
        let l = self.cell();
        (*l, if self.0.addr() & 3 == 2 { None } else { Some(l as *const u32 as NodePtr) })
    }
    /// At the line `l` (not a node's)?
    pub fn is_info(self, l: &u32) -> bool { self.0.addr() & 3 == 2 && std::ptr::eq(self.cell(), l) }
}
pub static LINE_0: u32 = 0;
pub static LINE_1: u32 = 1;

/// A node's line as its body gets it (@hole `line`): `LineAt` reads the node, a bound copy's unit
/// struct (aot.rs, generated per hole) is the number, stored with one instruction.
pub trait LineHole: Copy {
    fn pos(self) -> Pos;
    /// The frame is at the current line.
    fn store(self, f: &mut Frame);
}
/// Where a builtin stores the caller's line before it raises or runs Ruby code: an operator node's
/// line, or `()` when the method call stored it already.
pub trait AtLine: Copy { fn at(self, c: &mut Ctx); }
impl AtLine for () { #[inline(always)] fn at(self, _: &mut Ctx) {} }
impl<L: LineHole> AtLine for L { #[inline(always)] fn at(self, c: &mut Ctx) { self.store(c.frame_mut()) } }
#[derive(Clone, Copy)]
pub struct LineAt(pub &'static u32);
impl LineHole for LineAt {
    #[inline(always)] fn pos(self) -> Pos { Pos::at(self.0) }
    #[inline(always)] fn store(self, f: &mut Frame) { f.pos = Pos::at(self.0); }
}

#[repr(C)]
pub struct FrameFull {
    pub h: Frame,
    pub cref: *const Cref,
    pub iseq: *const Iseq,
    pub self_blk: *const Block, // for block frames: the block being run
    pub defined_class: Value,
}
impl std::ops::Deref for FrameFull { type Target = Frame; #[inline(always)] fn deref(&self) -> &Frame { &self.h } }
impl std::ops::DerefMut for FrameFull { #[inline(always)] fn deref_mut(&mut self) -> &mut Frame { &mut self.h } }

impl Frame {
    #[inline] pub fn line(&self) -> u32 { self.pos.line() }
    pub fn empty(st: Stk) -> FrameFull {
        FrameFull {
            h: Frame { prev: std::ptr::null_mut(), fp: head(st), me: std::ptr::null(), blk: std::ptr::null(),
                       id: 0, pos: Pos::info(&LINE_0), kind: FK_TOP, visi: VISI_PRIVATE, lite: false, pad: std::cell::Cell::new(0) },
            cref: std::ptr::null(), iseq: std::ptr::null(), self_blk: std::ptr::null(), defined_class: NIL,
        }
    }
    #[inline(always)]
    fn full(&self) -> Option<&FrameFull> {
        if self.lite { None } else { Some(unsafe { &*(self as *const Frame as *const FrameFull) }) }
    }
    // a lite frame is a method's (these come from its entry) or a cfunc's (its caller's)
    #[inline] pub fn cref(&self) -> *const Cref {
        match self.full() {
            Some(x) => x.cref,
            None => unsafe { if self.kind == FK_CFUNC { (*self.prev).cref() } else { (*self.me).cref } },
        }
    }
    #[inline] pub fn iseq(&self) -> *const Iseq {
        match self.full() {
            // a frame made by node_block_entry leaves it to the block
            Some(x) if x.iseq.is_null() && !x.self_blk.is_null() => match unsafe { (*x.self_blk).kind } { BlockKind::Iseq(is) => is, _ => std::ptr::null() },
            Some(x) => x.iseq,
            None if self.kind == FK_CFUNC => unsafe { (*self.prev).iseq() },
            None => match unsafe { (*self.me).kind } { MKind::Iseq(is) => is, _ => std::ptr::null() },
        }
    }
    /// The frame of a cfunc called from frame `pf`.
    #[inline(always)]
    pub fn cfunc(pf: *mut Frame, me: *const MethodEntry, blk: *const Block) -> Frame {
        unsafe { Frame { prev: pf, fp: (*pf).fp, me, blk, id: (*pf).id, pos: (*pf).pos, kind: FK_CFUNC, visi: (*pf).visi, lite: true, pad: std::cell::Cell::new(0) } }
    }
    /// Replace the lexical scope (`using`): of the frame that owns one.
    pub fn set_cref(&mut self, cr: *const Cref) {
        if !self.lite { unsafe { (*(self as *mut Frame as *mut FrameFull)).cref = cr; } }
        else if self.kind == FK_CFUNC && !self.prev.is_null() { unsafe { (*self.prev).set_cref(cr) } }
    }
    #[inline] pub fn self_blk(&self) -> *const Block { match self.full() { Some(x) => x.self_blk, None => std::ptr::null() } }
    #[inline] pub fn defined_class(&self) -> Value { match self.full() { Some(x) => x.defined_class, None => NIL } }
}

// ---- execution context ---------------------------------------------------------------------

#[repr(C)]
pub struct Ctx {
    pub sp: Sp,           // the stack pointer, as the stack backend keeps it (stack.rs / stack_raw.rs)
    pub frame: *mut Frame,
    pub serial: u64,
    // arguments of node_method_entry.  Not adjacent: written as two words and copied into a frame's
    // (me, blk) pair, they would be read back as one 16-byte load that cannot be store-forwarded.
    pub call_me: *const MethodEntry,
    pub native_limit: usize,
    pub call_blk: *const Block,
    pub stk: StackRef,    // this context's value stack
    pub esc: EscKind,
    pub esc_val: Value,
    pub esc_tag: u64,
    pub esc_tag_v: Value,
    pub errinfo: Value,
    pub last_match: Value,
    pub in_ensure: u32,
    // a Cfunc block (CBlockFn) was called with keywords: read once by block_kw at its entry
    pub cblk_kw: bool,
    // copy of rt::REDEF, so that baked code tests it from the (noalias) context: rt::note_redefinition, fiber::leave
    pub redef: u64,
    pub tok: crate::heap::Token,   // makes this the heap token (heap.rs)
    // feature precise: stack Blocks on no frame that a collection must visit (with_block_held)
    pub held_blks: Vec<*const Block>,
}

/// What an entry node takes from its caller: in registers when the caller compiled the entry in
/// (EVAL_SPEC!) or calls it directly (a recursive site: as a CallPass), else through c.call_me / c.call_blk.
/// `shared`: the entry runs in its caller's frame (a compiled-in self call of a method without
/// parameters, locals, env or block literal).  `inl`: the entry is compiled into its caller (a constant there).
#[derive(Clone, Copy)]
pub struct CallArgs { pub me: *const MethodEntry, pub blk: *const Block, pub shared: bool, pub inl: bool }
impl CallArgs {
    #[inline(always)] pub fn new(me: *const MethodEntry, blk: *const Block) -> CallArgs { CallArgs { me, blk, shared: false, inl: false } }
    /// From a site that compiled the entry in (EVAL_SPEC): the entry's body is part of the caller's function.
    #[inline(always)] pub fn inline(me: *const MethodEntry, blk: *const Block) -> CallArgs { CallArgs { me, blk, shared: false, inl: true } }
    #[inline(always)] pub fn load(c: &Ctx) -> CallArgs { CallArgs::new(c.call_me, c.call_blk) }
    #[inline(always)] pub fn store(self, c: &mut Ctx) {
        // a shared frame cannot go through the context: spec_shared only offers it to specialized entries
        assert!(!self.shared, "shared frame passed to an entry out of line");
        c.call_me = self.me; c.call_blk = self.blk;
    }
    #[inline(always)] pub fn pass(self) -> CallPass { CallPass { me: self.me, bs: self.blk as usize | self.shared as usize } }
}
/// CallArgs as two words (shared in bit 0 of the block's), for a call that is not inlined: S_<hash>::run.
#[derive(Clone, Copy)]
pub struct CallPass { me: *const MethodEntry, bs: usize }
impl CallPass {
    #[inline(always)] pub fn unpass(self) -> CallArgs { CallArgs { me: self.me, blk: (self.bs & !1) as *const Block, shared: self.bs & 1 != 0, inl: false } }
}

/// Can the self call at a site run its compiled-in callee `p` in the caller's frame?
pub fn spec_shared(recv: NodePtr, argc: usize, p: NodePtr) -> u32 {
    if argc != 0 || p.is_null() || recv.is_null() || !crate::node::node_laid(p) { return 0; }
    if !std::ptr::eq(unsafe { (*recv).head.kind }, &crate::node::KIND_node_self) { return 0; }
    if !std::ptr::eq(unsafe { (*p).head.kind }, &crate::node::KIND_node_method_entry) { return 0; }
    let u = unsafe { &(*(p as *mut crate::node::NodeOf<crate::node::node_method_entry_struct>)).u };
    // 2: a leaf, which cannot raise or look at a frame (no line needed)
    if !shareable(u.nlocals, u.nparams, u.flags) { 0 } else if u.flags & ME_LEAF != 0 { 2 } else { 1 }
}

/// Can a method entry with these (baked) operands run in its caller's frame (spec_shared)?
#[inline(always)]
pub fn shareable(nlocals: u32, nparams: u32, flags: u32) -> bool { nparams == 0 && nlocals == 2 && flags & (ME_ID | ME_ENV) == 0 }

impl Ctx {
    #[inline(always)] pub fn next_serial(&mut self) -> u64 { self.serial += 1; self.serial }
    /// Is any of Integer's basic operators redefined (rt::R_INT_ALL)?
    #[inline(always)] pub fn int_redef(&self) -> bool { self.redef & crate::rt::R_INT_ALL != 0 }
    /// Is any of the basic operations in `f` (rt::R_*) redefined?  From the context's copy, as int_redef.
    #[inline(always)] pub fn redef_any(&self, f: u64) -> bool { self.redef & f != 0 }
    // SAFETY: H5; the borrow of the context excludes every call that pushes, pops or switches frames
    #[inline(always)] pub fn frame(&self) -> &Frame { unsafe { &*self.frame } }
    #[inline(always)] pub fn frame_mut(&mut self) -> &mut Frame { unsafe { &mut *self.frame } }
    #[inline(always)] pub fn self_val(&self) -> Value { let fp = unsafe { (*self.frame).fp }; fp[0].get() }
}

// ---- global VM state ------------------------------------------------------------------------

#[repr(C)]
pub struct Vm {
    pub c_basic_object: Cell<Value>, pub c_object: Cell<Value>, pub c_module: Cell<Value>, pub c_class: Cell<Value>,
    pub m_kernel: Cell<Value>, pub m_comparable: Cell<Value>, pub m_enumerable: Cell<Value>,
    pub c_nil: Cell<Value>, pub c_true: Cell<Value>, pub c_false: Cell<Value>,
    pub c_numeric: Cell<Value>, pub c_integer: Cell<Value>, pub c_float: Cell<Value>,
    pub c_string: Cell<Value>, pub c_symbol: Cell<Value>, pub c_array: Cell<Value>, pub c_hash: Cell<Value>, pub c_range: Cell<Value>,
    pub c_proc: Cell<Value>, pub c_method: Cell<Value>, pub c_unbound_method: Cell<Value>, pub c_env: Cell<Value>,
    pub c_exception: Cell<Value>, pub c_standard_error: Cell<Value>, pub c_runtime_error: Cell<Value>, pub c_argument_error: Cell<Value>,
    pub c_type_error: Cell<Value>, pub c_name_error: Cell<Value>, pub c_no_method_error: Cell<Value>, pub c_zero_div_error: Cell<Value>,
    pub c_index_error: Cell<Value>, pub c_key_error: Cell<Value>, pub c_range_error: Cell<Value>, pub c_stop_iteration: Cell<Value>,
    pub c_frozen_error: Cell<Value>, pub c_local_jump_error: Cell<Value>, pub c_float_domain_error: Cell<Value>, pub c_io_error: Cell<Value>,
    pub c_eof_error: Cell<Value>, pub c_system_exit: Cell<Value>, pub c_script_error: Cell<Value>, pub c_load_error: Cell<Value>,
    pub c_not_impl_error: Cell<Value>, pub c_syntax_error: Cell<Value>, pub c_system_stack_error: Cell<Value>,
    pub c_no_matching_pattern_error: Cell<Value>, pub c_no_matching_pattern_key_error: Cell<Value>, pub c_fiber_error: Cell<Value>,
    pub c_uncaught_throw_error: Cell<Value>, pub c_regexp_error: Cell<Value>, pub c_encoding_error: Cell<Value>, pub c_math_domain_error: Cell<Value>,
    pub c_system_call_error: Cell<Value>, pub c_interrupt: Cell<Value>, pub c_signal_exception: Cell<Value>, pub c_security_error: Cell<Value>,
    pub c_thread_error: Cell<Value>, pub c_closed_queue_error: Cell<Value>, pub c_no_memory_error: Cell<Value>, pub c_compat_error: Cell<Value>,
    pub c_invalid_byte_seq_error: Cell<Value>, pub c_undef_conv_error: Cell<Value>, pub c_converter_not_found_error: Cell<Value>,
    pub c_struct: Cell<Value>, pub c_regexp: Cell<Value>, pub c_match_data: Cell<Value>, pub c_time: Cell<Value>, pub c_io: Cell<Value>, pub c_file: Cell<Value>,
    pub c_enumerator: Cell<Value>, pub c_lazy: Cell<Value>, pub c_yielder: Cell<Value>, pub c_generator: Cell<Value>, pub c_random: Cell<Value>, pub c_encoding: Cell<Value>,
    pub c_rational: Cell<Value>, pub c_complex: Cell<Value>, pub c_binding: Cell<Value>, pub c_data: Cell<Value>, pub c_set: Cell<Value>,
    pub c_fiber: Cell<Value>, pub c_thread: Cell<Value>, pub c_mutex: Cell<Value>, pub c_queue: Cell<Value>, pub c_arith_seq: Cell<Value>, pub c_chain: Cell<Value>,
    pub c_object_space_weak_map: Cell<Value>, pub c_string_io: Cell<Value>, pub c_dir: Cell<Value>, pub c_stat: Cell<Value>, pub c_monitor: Cell<Value>,
    pub m_errno: Cell<Value>, pub m_math: Cell<Value>, pub m_process: Cell<Value>, pub m_gc: Cell<Value>, pub m_object_space: Cell<Value>, pub m_marshal: Cell<Value>,
    pub m_signal: Cell<Value>, pub m_warning: Cell<Value>, pub m_file_test: Cell<Value>,
    pub c_string_scanner: Cell<Value>, pub c_string_scanner_error: Cell<Value>, pub c_econv: Cell<Value>, pub c_tracepoint: Cell<Value>, pub trace_list: Cell<Value>,
    pub c_location: Cell<Value>,
    /// Random::DEFAULT (the generator of Kernel#rand); a class-field root like the ones above.
    pub default_random: Cell<Value>,
    /// The prelude's helper module: no constant names it; prelude code reaches it as `__saruby__` (node_internal).
    pub m_internal: Cell<Value>,
    pub main_obj: Cell<Value>,
    pub stdout: Cell<Value>, pub stderr: Cell<Value>, pub stdin: Cell<Value>,
    pub globals: RefCell<HashMap<Sym, Value>>,
    pub global_aliases: RefCell<HashMap<Sym, Sym>>,
    pub const_serial: Cell<u64>,
    pub hierarchy_serial: Cell<u64>,
    pub mcache: RefCell<HashMap<(u64, Sym), *const MethodEntry>>,
    /// Direct-mapped front of mcache: (class raw, mid, method serial it was filled at, entry).  Every mcache clear bumps the serial, so a stale line just misses.
    pub mcache_front: Box<[Cell<(u64, u32, u64, *const MethodEntry)>]>,
    pub gen_ivars: RefCell<HashMap<usize, Vec<(Sym, Value)>>>,
    pub node_values: RefCell<Vec<Value>>,
    /// Filled ConstCaches (nodes are never freed): `val` is a root slot under gc-copy (visit_roots).
    pub const_caches: RefCell<Vec<*const ConstCache>>,
    pub crefs: RefCell<Vec<*const Cref>>,
    pub top_cref: Cell<*const Cref>,
    pub loaded_features: Cell<Value>,
    pub load_path: Cell<Value>,
    pub script_name: RefCell<String>,
    pub at_exit: Cell<Value>,
    pub object_ids: RefCell<HashMap<u64, u64>>,
    pub next_object_id: Cell<u64>,
    pub sources: RefCell<Vec<&'static str>>,
    pub verbose: Cell<Value>,
    pub debug_flag: Cell<bool>,
    pub raise_hooks: Cell<bool>,   // debug_flag, or a hook on raise events (update_raise_hooks)
    pub aot_entries: RefCell<Vec<NodePtr>>,
    pub aot_collect: Cell<bool>,
    pub code_store: RefCell<Option<crate::astrust::CodeStore>>,
    pub sd_hits: Cell<usize>,
    pub frozen_lits: RefCell<HashMap<Vec<u8>, Value>>,
    pub symproc_cache: RefCell<HashMap<Sym, Value>>,
    /// Symbol#name: one frozen String per symbol, as in CRuby.
    pub sym_names: RefCell<HashMap<Sym, Value>>,
    /// __callee__ of entries made by alias / define_method(name, method): entry address -> name.
    pub alias_names: RefCell<HashMap<usize, Sym>>,
    pub data_free_hooks: RefCell<Vec<fn(*mut RObj)>>,
    pub pinned: RefCell<Vec<Value>>,
    /// Encoding objects by encoding id (kept alive by `pinned`).
    pub enc_objs: RefCell<Vec<Value>>,
    pub recursive_guard: RefCell<crate::legacy::RecGuard>,   // (v, UNDEF) or a pair; visited as roots
    /// A Vec whose Values become an Array: a root while the Array is allocated (array.rs ary_from_vec).
    pub pending_vals: RefCell<Vec<Value>>,
    pub argv: Cell<Value>,
    pub warn_disabled: Cell<bool>,
    pub exit_status: Cell<i32>,
    pub main_file: RefCell<String>,
    pub dollar_zero: Cell<Value>,
    pub rand_state: Cell<u64>,
    pub fiber_roots: RefCell<Vec<Value>>,
    /// green-thread waits in flight (builtins/blop.rs); made at the first wait
    pub blop: RefCell<Option<Box<crate::builtins::blop::Blop>>>,
    pub ids: MethodIds,
    pub send_cache: Box<[Cell<SendWay>; SEND_WAYS]>,
    pub main_ctx: Cell<*mut Ctx>,   // the main thread's context, for the root scan
}

/// Builtin methods the VM recognizes by identity (set once at boot).
pub struct MethodIds {
    pub bo_eq: Cell<*const MethodEntry>, pub bo_init: Cell<*const MethodEntry>, pub c_new: Cell<*const MethodEntry>,
    pub m_eqq: Cell<*const MethodEntry>, pub kernel_hash: Cell<*const MethodEntry>, pub r_each: Cell<*const MethodEntry>,
    pub io_write: Cell<*const MethodEntry>,
}

pub static mut VM: Option<Box<Vm>> = None;

/// The VM, shared: every field is a `Cell` / `RefCell`, so no `&mut Vm` exists.
#[allow(static_mut_refs)]
#[inline(always)]
pub fn vm() -> &'static Vm { unsafe { VM.as_deref().unwrap_unchecked() } }   // SAFETY: written once by heap::boot_vm before any use

// ---- class model --------------------------------------------------------------------------

#[inline]
pub fn class_of(v: Value) -> Value {
    if v.is_heap() { return obj_klass(v); }
    let vm = vm();
    if v.is_fixnum() { vm.c_integer.get() }
    else if v.is_flonum() { vm.c_float.get() }
    else if v.is_sym() { vm.c_symbol.get() }
    else if v == NIL { vm.c_nil.get() }
    else if v == TRUE { vm.c_true.get() }
    else { vm.c_false.get() }
}

/// The non-singleton class of v.
pub fn real_class_of(c: &Ctx, v: Value) -> Value {
    let mut k = class_of(v);
    while c.class(k).is_singleton { k = c.class(k).superclass; }
    k
}

pub fn alloc_class(c: &mut Ctx, meta: Value, superclass: Value, is_module: bool, alloc: AllocKind) -> Value {
    let k = c.alloc(meta, Body::Class(Box::new(ClassData::new(superclass, is_module, alloc))));
    vm().hierarchy_serial.set(vm().hierarchy_serial.get() + 1);
    k
}

/// Create a class with its metaclass (superclass's metaclass as the metaclass's super).
pub fn new_class(c: &mut Ctx, superclass: Value) -> Value {
    let superclass = crate::args::Fixed::class(superclass).get();   // classes never move
    let vm = vm();
    let alloc = if superclass == NIL { AllocKind::Object } else { c.class(superclass).alloc };
    let k = alloc_class(c, vm.c_class.get(), superclass, false, alloc);
    if superclass != NIL {
        c.class_mut(superclass).subclasses.push(k);
        let sm = singleton_class(c, superclass);
        let cm = singleton_class(c, vm.c_class.get());
        let meta = alloc_class(c, cm, sm, false, AllocKind::Class);
        let md = c.class_mut(meta);
        md.is_singleton = true;
        md.attached = k;
        obj_set_klass(k, meta);
    }
    k
}

/// A class allocated without a superclass (Class.allocate) gets `superclass` and its metaclass, as new_class makes them.
pub fn init_class(c: &mut Ctx, k: Value, superclass: Value) {
    let alloc = c.class(superclass).alloc;
    { let cd = c.class_mut(k); cd.superclass = superclass; cd.alloc = alloc; *cd.ancestors.borrow_mut() = None; }
    c.class_mut(superclass).subclasses.push(k);
    let sm = singleton_class(c, superclass);
    let cm = singleton_class(c, c.vm().c_class.get());
    let meta = alloc_class(c, cm, sm, false, AllocKind::Class);
    let md = c.class_mut(meta);
    md.is_singleton = true;
    md.attached = k;
    obj_set_klass(k, meta);
}

pub fn new_module(c: &mut Ctx) -> Value { alloc_class(c, vm().c_module.get(), NIL, true, AllocKind::None) }

pub fn singleton_class(c: &mut Ctx, v: Value) -> Value {
    if !v.is_heap() {
        if v == NIL || v == TRUE || v == FALSE { return class_of(v); }
        return NIL;
    }
    let k = obj_klass(v);
    if c.class(k).is_singleton && c.class(k).attached == v { return k; }
    // v in a slot: making the classes below may collect and v may move (classes do not)
    c.park_low(1, |c, p| { p.set(0, v); singleton_class_new(c, p, k) })
}
fn singleton_class_new(c: &mut Ctx, p: crate::gc::Park<'_>, k: Value) -> Value {
    let k = crate::args::Fixed::class(k).get();   // classes never move
    let v = p.get(0);
    let vm = vm();
    let is_class = is_class_or_module(v) && !c.class(v).is_module;
    // make_metaclass: the superclass's metaclass (Class for a root); an object's: its class
    let superclass = if is_class {
        let sup = c.class(v).superclass;
        if sup == NIL { vm.c_class.get() } else { singleton_class(c, sup) }
    } else { k };
    // the metaclass's own class: the next level of Class's metaclass chain (self for the top one),
    // an object's singleton class: its class's metaclass (CRuby's METACLASS_OF).  Made first: the new
    // metaclass is referred to by nothing until v's klass is set
    let mk = if is_class {
        if k == v { NIL } else { singleton_class(c, k) }
    } else { let r = real_class_of(c, p.get(0)); singleton_class(c, r) };
    let a = c.class(superclass).alloc;
    let meta = alloc_class(c, vm.c_class.get(), superclass, false, a);
    let v = p.get(0);   // no GC point from here on
    c.class_mut(meta).is_singleton = true;
    c.class_mut(meta).attached = v;
    let mk = if is_class && k == v { meta } else { mk };
    obj_set_klass(meta, mk);
    obj_set_klass(v, meta);
    if is_frozen(v) { obj_set_flags(meta, obj_flags(meta) | crate::object::FL_FROZEN); }
    bump_method_serial();
    vm.mcache.borrow_mut().clear();
    meta
}

/// rb_singleton_class: a class's metaclass, once exposed, gets its own metaclass (ENSURE_EIGENCLASS).
pub fn singleton_class_exposed(c: &mut Ctx, v: Value) -> Value {
    // read before the classes are made: v may move
    let is_class = v.is_heap() && is_class_or_module(v) && !c.class(v).is_module;
    let k = singleton_class(c, v);
    if k != NIL && is_class { singleton_class(c, k); }
    k
}

pub fn class_name_sym(c: &Ctx, k: Value) -> Option<Value> { c.class(k).name }

pub fn define_class_under(c: &mut Ctx, outer: Value, name: &str, superclass: Value) -> Value {
    let k = new_class(c, superclass);
    name_and_set(c, k, outer, name)
}
// k parked while its name is made (nothing refers to it before the constant)
fn name_and_set(c: &mut Ctx, k: Value, outer: Value, name: &str) -> Value {
    c.park_low(1, |c, p| {
        p.set(0, k);
        name_class(c, k, outer, intern_str(name));
        const_set(c, outer, intern_str(name), p.get(0));
        p.get(0)
    })
}
/// How instances of class `k` are allocated (boot-time setup of builtin classes).
pub fn class_set_alloc(c: &mut Ctx, k: Value, a: AllocKind) { c.class_mut(k).alloc = a; }
pub fn define_class(c: &mut Ctx, name: &str, superclass: Value) -> Value { define_class_under(c, vm().c_object.get(), name, superclass) }
pub fn define_module_under(c: &mut Ctx, outer: Value, name: &str) -> Value {
    let m = new_module(c);
    name_and_set(c, m, outer, name)
}
pub fn define_module(c: &mut Ctx, name: &str) -> Value { define_module_under(c, vm().c_object.get(), name) }

/// The class has a permanent name (not none, not a temporary one).
#[inline] pub fn has_perm_name(c: &Ctx, k: Value) -> bool { let cd = c.class(k); cd.name.is_some() && !cd.temp_name }

/// k is assigned to outer::name: a permanent path under a named outer (and its nested modules with it),
/// else a temporary one "#<Module:0x...>::name" unless it has a name already.
// k parked: a new class is referred to by nothing yet; its nested modules are in its table, so the recursion
// (name_class_in) parks nothing more: one park_low however deep the nesting
pub fn name_class(c: &mut Ctx, k: Value, outer: Value, name: Sym) {
    if has_perm_name(c, k) { return; }
    c.park_low(1, |c, p| { p.set(0, k); name_class_in(c, k, outer, name) })
}
fn name_class_in(c: &mut Ctx, k: Value, outer: Value, name: Sym) {
    let outer = crate::args::Fixed::class(outer).get();   // classes never move
    let k = crate::args::Fixed::class(k).get();   // classes never move
    if has_perm_name(c, k) { return; }
    let vm = vm();
    let perm = outer == vm.c_object.get() || outer == NIL || has_perm_name(c, outer);
    if !perm && c.class(k).name.is_some() { return; }
    let path = if outer == vm.c_object.get() || outer == NIL { sym_str(name).to_string() } else {
        match c.class(outer).name { Some(n) => format!("{}::{}", String::from_utf8_lossy(c.str_bytes(n)), sym_str(name)), None => format!("{}::{}", class_path(c, outer), sym_str(name)) }
    };
    let s = c.str_new_frozen(path.as_bytes());
    let cd = c.class_mut(k);
    cd.name = Some(s);
    cd.temp_name = !perm;
    cd.base_name = name;
    cd.lexical_parent = outer;
    if !perm { return; }
    // name nested modules too (each read from the table when its turn comes: the names allocate)
    let names: Vec<Sym> = cd.consts.keys().copied().collect();
    for cn in names {
        let Some(&cv) = c.class(k).consts.get(&cn) else { continue };
        if is_class_or_module(cv) && !has_perm_name(c, cv) { name_class_in(c, cv, k, cn); }
    }
}

pub fn class_path(c: &Ctx, k: Value) -> String {
    let cd = c.class(k);
    if let Some(n) = cd.name { return String::from_utf8_lossy(c.str_bytes(n)).into_owned(); }
    if cd.is_singleton {
        let a = cd.attached;
        let inner = if is_class_or_module(a) { class_path(c, a) } else { crate::builtins::kernel::any_to_s_str(c, a) };
        return format!("#<Class:{}>", inner);
    }
    format!("#<{}:{:#018x}>", if cd.is_module { "Module" } else { "Class" }, k.raw())
}

/// Include without a context (class setup): must not redefine a basic operation after boot.
pub fn include_module(c: &mut Ctx, klass: Value, m: Value) {
    assert!(!include_module_raw(c, klass, m), "include changed a basic operation without a context");
}
pub fn include_module_c(c: &mut Ctx, klass: Value, m: Value) {
    if include_module_raw(c, klass, m) { c.redef = crate::rt::redef_word(); }
}
fn include_module_raw(c: &mut Ctx, klass: Value, m: Value) -> bool {
    if c.class(klass).includes.contains(&m) { return false; }
    if ancestors(c, klass).contains(&m) { return false; }
    // an included method shadows an inherited one (e.g. NilClass's ==): operator fast paths must notice
    let mut changed = false;
    for &am in ancestors(c, m).iter() {
        let mids: Vec<Sym> = c.class(am).mtbl.keys().copied().collect();
        for mid in mids { changed |= crate::rt::redef_note(c, klass, mid); }
    }
    c.class_mut(klass).includes.push(m);
    bump_hierarchy();
    changed
}
pub fn prepend_module(c: &mut Ctx, klass: Value, m: Value) {
    if c.class(klass).prepends.contains(&m) { return; }
    // a prepended method overrides the class's own: operator fast paths must notice
    for &am in ancestors(c, m).iter() {
        let mids: Vec<Sym> = c.class(am).mtbl.keys().copied().collect();
        for mid in mids { crate::rt::note_redefinition(c, klass, mid); }
    }
    c.class_mut(klass).prepends.push(m);
    bump_hierarchy();
}
/// A class dies (GC finalize): its slot may next hold another class, so no cache keyed by its address
/// may hit again.  CRuby clears cc->klass, a weak reference; here the serial every inline cache compares.
pub fn class_freed(cd: &ClassData) {
    // IvarCache keys by class without a serial: it holds only real classes, which subclasses keeps alive.
    // An uninitialized class (Class.allocate, a Class.new that raised) is in no subclasses list and has no instances.
    assert!(cd.is_singleton || cd.is_module || cd.superclass == NIL, "a real class died");
    bump_method_serial();
    let mut m = vm().mcache.borrow_mut();
    if !m.is_empty() { m.clear(); }
}
pub fn bump_hierarchy() {
    let vm = vm();
    vm.hierarchy_serial.set(vm.hierarchy_serial.get() + 1);
    bump_method_serial();
    vm.const_serial.set(vm.const_serial.get() + 1);
    vm.mcache.borrow_mut().clear();
}

fn module_chain(c: &Ctx, m: Value, out: &mut Vec<Value>) {
    let cd = c.class(m);
    for &p in cd.prepends.iter().rev() { module_chain(c, p, out); }
    out.push(m);
    // in include order: a later include goes in front, minus what an earlier one already brought in
    let mut chain: Vec<Value> = vec![];
    for &i in cd.includes.iter() {
        let mut new = vec![];
        module_chain(c, i, &mut new);
        new.retain(|x| !chain.contains(x));
        new.extend(chain);
        chain = new;
    }
    out.extend(chain);
}

/// Method resolution order (cached per class). An Rc: callers iterate it while using the context.
pub fn ancestors(c: &Ctx, klass: Value) -> std::rc::Rc<[Value]> {
    let ser = vm().hierarchy_serial.get();
    if let Some((s, a)) = &*c.class(klass).ancestors.borrow() { if *s == ser { return a.clone(); } }
    let mut out = vec![];
    let mut k = klass;
    while k != NIL {
        let mut part = vec![];
        module_chain(c, k, &mut part);
        for x in part {
            if !out.contains(&x) { out.push(x); }
        }
        k = c.class(k).superclass;
    }
    let a: std::rc::Rc<[Value]> = out.into();
    *c.class(klass).ancestors.borrow_mut() = Some((ser, a.clone()));
    a
}

/// Module#ancestors: a module prepended to a class may repeat one included above it (CRuby keeps
/// both iclasses). Lookup and super use `ancestors`, where each module appears once.
pub fn ancestors_listed(c: &Ctx, klass: Value) -> Vec<Value> {
    let mut out = vec![];
    let mut seen: Vec<Value> = vec![];   // entries other than prepended ones
    let mut k = klass;
    while k != NIL {
        let mut part = vec![];
        module_chain(c, k, &mut part);
        let np = part.iter().position(|&x| x == k).unwrap_or(0);
        for (i, x) in part.into_iter().enumerate() {
            if i < np { if !out[out.len() - out.len().min(i)..].contains(&x) { out.push(x); } continue; }
            if !seen.contains(&x) { seen.push(x); out.push(x); }
        }
        k = c.class(k).superclass;
    }
    out
}

pub fn define_method_me(c: &mut Ctx, klass: Value, name: Sym, me: *const MethodEntry) {
    c.class_mut(klass).mtbl.insert(name, me);
    let vm = vm();
    bump_method_serial();
    vm.mcache.borrow_mut().clear();
}
/// define_method_me for several entries with one cache clear (a boot-time definition run after the cache has grown).
pub fn define_methods_me(c: &mut Ctx, klass: Value, ents: &[(Sym, *const MethodEntry)]) {
    for &(name, me) in ents { c.class_mut(klass).mtbl.insert(name, me); }
    bump_method_serial();
    vm().mcache.borrow_mut().clear();
}
/// define_method_me for a definition made by Ruby code (def, alias, attr_*, define_method, module_function,
/// import_methods): the redefinition warning and Coverage's method entries (boot definitions skip both).
/// Some Ruby code defined a respond_to?: conversions (String(), Integer()) then ask it as rb_check_funcall does.
pub static RESPOND_TO_USER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The entry is in the table before a redefinition warning runs: a Warning.warn that raises leaves the new definition in place (as CRuby).
pub fn define_user_method(c: &mut Ctx, klass: Value, name: Sym, me: *const MethodEntry) -> Result<(), Esc> {
    if name == s::respond_to_p { RESPOND_TO_USER.store(true, std::sync::atomic::Ordering::Relaxed); }
    let mut pending = Ok(());
    if crate::builtins::misc::warning_category_enabled(2) {
        // the warning allocates before `me` is in a table the collector visits: its body (a Proc) is parked meanwhile
        let body = c.me_ref(me).map_or(NIL, |m| m.body.get());
        pending = c.park(1, |c, p| {
            p.set(0, body);
            let r = warn_opt_redefinition(c, klass, name, me);
            if let Some(m) = c.me_ref(me) { m.body.restore_parked(c.wb(klass), p.get(0)); }
            r
        });
    }
    let old = c.class_mut(klass).mtbl.insert(name, me);
    if crate::builtins::coverage::setup() { crate::builtins::coverage::on_me(c, me); }
    let vm = vm();
    bump_method_serial();
    vm.mcache.borrow_mut().clear();
    if let Some(old) = old { if pending.is_ok() && vm.verbose.get() == TRUE { pending = warn_redefined(c, klass, name, old, me); } }
    pending
}

/// CRuby's vm_opt_method_def_table (4.0.10, probed by `def`): [class, its operators that warn on redefinition].
const OPT_METHODS: &[(&str, &[&str])] = &[
    ("Integer", &["-@", "<=>", "<=", "===", ">=", "==", "<<", ">>", "[]", "%", "&", "*", "+", "-", "/", "<", ">", "size", "succ", "|"]),
    ("Float", &["-@", "<=>", "<=", ">=", "==", "===", "%", "*", "+", "-", "hash", "/", "<", ">"]),
    ("String", &["%", "*", "+", "-@", "<=>", "<<", "==", "===", "=~", "[]", "[]=", "empty?", "hash", "freeze", "length", "size", "succ"]),
    ("Array", &["&", "*", "+", "-", "|", "<=>", "<<", "==", "[]", "[]=", "include?", "empty?", "max", "hash", "freeze", "min", "length", "size", "pack"]),
    ("Hash", &["==", "[]", "[]=", "<=", ">=", "empty?", "hash", "freeze", "<", "length", "size", ">", "default"]),
    ("Symbol", &["succ", "size", "<=>", "==", "===", "=~", "[]", "empty?", "length"]),
    ("Regexp", &["==", "===", "hash", "=~"]),
    ("NilClass", &["&", "===", "=~", "nil?", "|"]),
    ("TrueClass", &["|", "===", "&"]),
    ("FalseClass", &["|", "===", "&"]),
    ("Proc", &["<<", "===", "hash", "==", "[]", "call"]),
];
/// rb_vm_check_redefinition_opt_method's performance warning, before klass's own entry for `name` (the one that
/// came with the class, a cfunc or a prelude stub) is replaced, undefined or removed.  Cold: def-time only.
pub fn warn_opt_redefinition(c: &mut Ctx, klass: Value, name: Sym, new: *const MethodEntry) -> Result<(), Esc> {
    if !crate::rt::booted() { return Ok(()); }
    let vm = vm();
    let kinds = [vm.c_integer.get(), vm.c_float.get(), vm.c_string.get(), vm.c_array.get(), vm.c_hash.get(), vm.c_symbol.get(), vm.c_regexp.get(),
        vm.c_nil.get(), vm.c_true.get(), vm.c_false.get(), vm.c_proc.get()];
    let Some(i) = kinds.iter().position(|&k| k == klass) else { return Ok(()) };
    if !OPT_METHODS[i].1.iter().any(|m| m.as_bytes() == crate::symbol::sym_bytes(name)) { return Ok(()); }
    let Some(&old) = c.class(klass).mtbl.get(&name) else { return Ok(()) };
    let Some(o) = c.me_ref(old) else { return Ok(()) };
    let orig = match o.kind { MKind::Cfunc(..) => true, MKind::Iseq(is) => c.iseq_ref(is).is_some_and(|i| i.info.file.starts_with("<internal:")), _ => false };
    // the same cfunc under both names is one def (rb_define_alias): nothing is redefined
    if let (MKind::Cfunc(f, _), Some(n)) = (o.kind, c.me_ref(new)) { if matches!(n.kind, MKind::Cfunc(g, _) if g as usize == f as usize) { return Ok(()); } }
    if !orig { return Ok(()); }
    crate::builtins::kernel::category_warn(c, &format!("Redefining '{}#{}' disables interpreter and JIT optimizations", OPT_METHODS[i].0, sym_str(name)), 2, "performance")
}

/// rb_method_entry_make's "method redefined" warning: not for an alias, an aliased body, undef / ZSuper.
#[inline(never)]
fn warn_redefined(c: &mut Ctx, klass: Value, name: Sym, old: *const MethodEntry, new: *const MethodEntry) -> Result<(), Esc> {
    let (Some(o), Some(n)) = (c.me_ref(old), c.me_ref(new)) else { return Ok(()) };
    if matches!(n.kind, MKind::Undef) || matches!(o.kind, MKind::Undef | MKind::ZSuper) || vm().alias_names.borrow().contains_key(&(old as usize)) { return Ok(()); }
    let (ok, obody) = (o.kind, o.body.get());
    let shared = |x: &MethodEntry| match (x.kind, ok) { (MKind::Iseq(a), MKind::Iseq(b)) => std::ptr::eq(a, b), (MKind::Bmethod, MKind::Bmethod) => x.body.get() == obody, _ => false };
    if c.class(klass).mtbl.iter().any(|(&m, &e)| m != name && c.me_ref(e).is_some_and(|x| shared(x))) { return Ok(()); }
    let prev = match ok {
        MKind::Iseq(is) => c.iseq_ref(is).map(|i| (i.info.file, i.info.line)),
        MKind::Bmethod => match c.proc_data(obody).blk.kind { BlockKind::Iseq(is) => c.iseq_ref(is).map(|i| (i.info.file, i.info.line)), _ => None },
        _ => None,
    };
    // saruby's own lazy stubs replacing themselves
    let internal = |k: MKind| matches!(k, MKind::Iseq(is) if c.iseq_ref(is).is_some_and(|i| i.info.file.starts_with("<internal:")));
    if internal(ok) || internal(n.kind) { return Ok(()); }
    // one message, as rb_method_entry_make's two warnings reach Warning.warn
    let tail = prev.map_or(String::new(), |(f, l)| format!("{}:{}: warning: previous definition of {} was here\n", f, l, sym_str(name)));
    crate::builtins::kernel::warn_with_tail(c, &format!("method redefined; discarding old {}", sym_str(name)), &tail)
}
pub fn define_cfunc(c: &mut Ctx, klass: Value, name: &str, f: CFunc, arity: i32) {
    let s = intern_str(name);
    define_method_me(c, klass, s, new_me(s, klass, VISI_PUBLIC, MKind::Cfunc(f, arity)));
}
pub fn define_private_cfunc(c: &mut Ctx, klass: Value, name: &str, f: CFunc, arity: i32) {
    let s = intern_str(name);
    define_method_me(c, klass, s, new_me(s, klass, VISI_PRIVATE, MKind::Cfunc(f, arity)));
}
pub fn define_singleton_cfunc(c: &mut Ctx, v: Value, name: &str, f: CFunc, arity: i32) {
    let k = singleton_class(c, v);
    define_cfunc(c, k, name, f, arity);
}
pub fn define_module_function(c: &mut Ctx, m: Value, name: &str, f: CFunc, arity: i32) {
    define_private_cfunc(c, m, name, f, arity);
    define_singleton_cfunc(c, m, name, f, arity);
}

pub fn search_method(c: &Ctx, klass: Value, mid: Sym) -> *const MethodEntry {
    let mut zs: *const MethodEntry = std::ptr::null();
    for &k in ancestors(c, klass).iter() {
        if let Some(&me) = c.class(k).mtbl.get(&mid) {
            if let MKind::ZSuper = unsafe { (*me).kind } { if zs.is_null() { zs = me; } continue; }
            if !zs.is_null() && !matches!(c.me_ref(me).map(|m| m.kind), Some(MKind::Undef)) { return zsuper_me(c, zs, me); }
            return me;
        }
    }
    // a refinement's superclass is the class it refines
    if c.class(klass).refined { return search_method(c, c.class(klass).attached, mid); }
    std::ptr::null()
}
/// search_method in a refinement's own table and modules (not the refined class).
fn search_refinement(c: &Ctx, r: Value, mid: Sym) -> *const MethodEntry {
    ancestors(c, r).iter().find_map(|&k| c.class(k).mtbl.get(&mid).copied().filter(|&me| !matches!(c.me_ref(me).map(|m| m.kind), Some(MKind::ZSuper)))).unwrap_or(std::ptr::null())
}
thread_local! {
    static ZSUPER_MES: RefCell<HashMap<(usize, usize, u8), usize>> = RefCell::new(HashMap::default());
    static ZSUPER_OWNER: RefCell<HashMap<usize, Value>> = RefCell::new(HashMap::default());
}
/// GC roots: the entries zsuper_me made (in no class table) and their owners.
pub(crate) fn visit_zsuper<V: EdgeVisitor<Saruby> + ?Sized>(m: &mut V) {
    ZSUPER_MES.with_borrow(|t| for &p in t.values() { visit_me(m, p as *const MethodEntry); });
    ZSUPER_OWNER.with_borrow_mut(|t| for v in t.values_mut() { m.visit(v); });
}
/// Method#owner of an entry reached through a ZSuper one: the class of the ZSuper entry (CRuby 4.0).
pub fn zsuper_owner(me: *const MethodEntry) -> Option<Value> { ZSUPER_OWNER.with(|t| t.borrow().get(&(me as usize)).copied()) }
/// A method reached through a ZSuper entry (visibility changed in a subclass): the method found above it
/// with the entry's visibility, one per pair (the lookup follows a later redefinition above).
#[inline(never)]
fn zsuper_me(c: &Ctx, zs: *const MethodEntry, me: *const MethodEntry) -> *const MethodEntry {
    let (Some(z), Some(m)) = (c.me_ref(zs), c.me_ref(me)) else { return me };
    let key = (zs as usize, me as usize, z.visi.get());   // visibility: the ZSuper entry may change in place
    if let Some(p) = ZSUPER_MES.with(|t| t.borrow().get(&key).copied()) { return p as *const MethodEntry; }
    let p = Box::into_raw(Box::new(m.derive(m.owner.get(), z.visi.get(), m.orig_owner.get()))) as *const MethodEntry;
    ZSUPER_MES.with(|t| t.borrow_mut().insert(key, p as usize));
    ZSUPER_OWNER.with(|t| t.borrow_mut().insert(p as usize, z.owner.get()));
    p
}

/// Lookup with the global method cache; undefined entries come back null.
#[inline(always)]
pub fn lookup_method(c: &Ctx, klass: Value, mid: Sym) -> *const MethodEntry {
    let vm = vm();
    let k = klass.raw();
    let line = &vm.mcache_front[((k >> 4) as usize ^ (mid.0 as usize).wrapping_mul(0x9E37)) & (MCACHE_FRONT_N - 1)];
    let (lk, lm, ls, lme) = line.get();
    if lk == k && lm == mid.0 && ls == method_serial() { return lme; }
    lookup_method_slow(c, klass, mid)
}
#[inline(never)]
fn lookup_method_slow(c: &Ctx, klass: Value, mid: Sym) -> *const MethodEntry {
    let vm = vm();
    let k = klass.raw();
    let ser = method_serial();
    let line = &vm.mcache_front[((k >> 4) as usize ^ (mid.0 as usize).wrapping_mul(0x9E37)) & (MCACHE_FRONT_N - 1)];
    if let Some(&me) = vm.mcache.borrow().get(&(k, mid)) { line.set((k, mid.0, ser, me)); return me; }
    let mut me = search_method(c, klass, mid);
    if !me.is_null() { if let MKind::Undef = unsafe { (*me).kind } { me = std::ptr::null(); } }
    vm.mcache.borrow_mut().insert((k, mid), me);
    line.set((k, mid.0, ser, me));
    me
}
pub const MCACHE_FRONT_N: usize = 1024;

// ---- refinements ----------------------------------------------------------------------------
// A refinement is a Module (ClassData.refined, attached = the refined class) outside every
// ancestry.  `using` puts it on the caller's cref; call sites under that cref look there first.

/// Set by the first `using`: call-site lookups consult the frame's cref from then on.
pub static REFINEMENTS_ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
#[inline(always)] pub fn refinements_on() -> bool { REFINEMENTS_ON.load(std::sync::atomic::Ordering::Relaxed) }

/// The refinements active for a cref (Array, later entries win) or NIL.
pub fn cref_refinements(mut cr: *const Cref) -> Value {
    unsafe {
        while !cr.is_null() {
            if (*cr).refinements.get() != NIL { return (*cr).refinements.get(); }
            cr = (*cr).prev;
        }
    }
    NIL
}

/// Method lookup at a call site whose cref may have refinements activated.
#[inline(never)]
pub fn lookup_method_refined(c: &Ctx, cref: *const Cref, klass: Value, mid: Sym) -> *const MethodEntry {
    let refs = cref_refinements(cref);
    if refs == NIL { return lookup_method(c, klass, mid); }
    let n = c.ary(refs).len();
    for &k in ancestors(c, klass).iter() {
        for i in (0..n).rev() {
            let r = c.ary(refs)[i];
            if c.class(r).attached != k { continue; }
            let me = search_refinement(c, r, mid);
            if me.is_null() { continue; }
            // `undef` in the refine block hides the method
            return if matches!(unsafe { (*me).kind }, MKind::Undef) { std::ptr::null() } else { me };
        }
        if c.class(k).mtbl.contains_key(&mid) { break; }
    }
    lookup_method(c, klass, mid)
}

/// Next method after `owner` in klass's ancestors (super).
pub fn super_method(c: &Ctx, klass: Value, owner: Value, mid: Sym) -> *const MethodEntry {
    let anc = ancestors(c, klass);
    let mut found = false;
    // super from a refined method: the refined class's own method comes next
    let (owner, refined) = if c.class(owner).refined { (c.class(owner).attached, true) } else { (owner, false) };
    for &k in anc.iter() {
        if refined && k == owner { found = true; }
        if found {
            if let Some(&me) = c.class(k).mtbl.get(&mid) {
                if let MKind::ZSuper = unsafe { (*me).kind } { continue; }
                if let MKind::Undef = unsafe { (*me).kind } { return std::ptr::null(); }
                return me;
            }
        } else if k == owner { found = true; }
    }
    // a module method bound to an object without that module (bind's temporary iclass): klass's chain
    if !found && is_class_or_module(owner) && c.class(owner).is_module {
        for &k in anc.iter() {
            if let Some(&me) = c.class(k).mtbl.get(&mid) {
                match c.me_ref(me).map(|m| m.kind) { Some(MKind::ZSuper) => continue, Some(MKind::Undef) => return std::ptr::null(), _ => return me }
            }
        }
    }
    std::ptr::null()
}

pub fn respond_to(c: &Ctx, v: Value, mid: Sym, include_private: bool) -> bool {
    let me = lookup_method(c, class_of(v), mid);
    if me.is_null() { return false; }
    include_private || unsafe { (*me).visi.get() } == VISI_PUBLIC
}

// ---- instance variables --------------------------------------------------------------------

pub fn ivar_get(c: &Ctx, v: Value, name: Sym) -> Value {
    if v.is_heap() {
        if let Some(ivs) = c.obj_ivars(v) {
            let k = real_class_of(c, v);
            if let Some(&i) = c.class(k).ivar_index.get(&name) {
                if let Some(x) = ivs.get(i as usize) { if x != UNDEF { return x; } }
            }
            return NIL;
        }
        if obj_flags(v) & FL_EXIVAR != 0 {
            if let Some(iv) = vm().gen_ivars.borrow().get(&(v.raw() as usize)) {
                for (n, x) in iv { if *n == name { return *x; } }
            }
        }
    }
    NIL
}

pub fn ivar_defined(c: &Ctx, v: Value, name: Sym) -> bool {
    if v.is_heap() {
        if let Some(ivs) = c.obj_ivars(v) {
            let k = real_class_of(c, v);
            if let Some(&i) = c.class(k).ivar_index.get(&name) {
                return ivs.get(i as usize).map(|x| x != UNDEF).unwrap_or(false);
            }
            return false;
        }
        if let Some(iv) = vm().gen_ivars.borrow().get(&(v.raw() as usize)) { return iv.iter().any(|(n, _)| *n == name); }
    }
    false
}

pub fn ivar_index_for(c: &mut Ctx, k: Value, name: Sym) -> u32 {
    let cd = c.class_mut(k);
    if let Some(&i) = cd.ivar_index.get(&name) { return i; }
    let i = cd.ivar_names.len() as u32;
    cd.ivar_names.push(name);
    cd.ivar_index.insert(name, i);
    i
}

pub fn ivar_set(c: &mut Ctx, v: Value, name: Sym, val: Value) -> RV {
    if !v.is_heap() || obj_flags(v) & (FL_FROZEN | FL_CHILLED_ANY) != 0 { return ivar_set_slow(c, v, name, val); }
    ivar_set_raw(c, v, name, val);
    Ok(val)
}
/// ivar_set of a frozen or chilled object: the chilled-string warning allocates, so v and val are parked.
#[cold]
#[inline(never)]
fn ivar_set_slow(c: &mut Ctx, v: Value, name: Sym, val: Value) -> RV {
    c.park(2, |c, p| {
        p.set(0, v); p.set(1, val);
        modify_check_slow(c, v)?;
        ivar_set_raw(c, p.get(0), name, p.get(1));
        Ok(p.get(1))
    })
}

pub fn ivar_set_raw(c: &mut Ctx, v: Value, name: Sym, val: Value) {
    crate::gc::live(v, "ivar_set_raw: the object"); crate::gc::live(val, "ivar_set_raw: the value");
    if is_object(v) {
        let k = real_class_of(c, v);
        let i = ivar_index_for(c, k, name) as usize;
        let n = c.class(k).ivar_names.len();
        let ivs = c.ivars_mut(v);
        // room for every ivar the class knows: later sets of this object hit
        if ivs.len() <= i { ivs.resize(n); }
        ivs.set(i, val);
        return;
    }
    ivar_set_generic(v, name, val);
}

/// An ivar of an object that is not a plain object (a class, a String, ..): the generic table and
/// the header only, so no context is needed (boot-time setup uses it).
pub fn ivar_set_generic(v: Value, name: Sym, val: Value) {
    assert!(!is_object(v), "ivar_set_generic on a plain object");
    obj_set_flags(v, FL_EXIVAR);
    // the table is visited by the owner's scan_edges
    crate::gc::wb(v);
    let mut g = vm().gen_ivars.borrow_mut();
    let e = g.entry(v.raw() as usize).or_default();
    for (n, x) in e.iter_mut() { if *n == name { *x = val; return; } }
    e.push((name, val));
}

pub fn ivar_remove(c: &mut Ctx, v: Value, name: Sym) -> Option<Value> {
    if !v.is_heap() { return None; }
    if is_object(v) {
        let k = real_class_of(c, v);
        if let Some(&i) = c.class(k).ivar_index.get(&name) {
            let ivs = c.ivars_mut(v);
            if let Some(old) = ivs.get(i as usize) { if old != UNDEF { ivs.set(i as usize, UNDEF); return Some(old); } }
        }
        return None;
    }
    if let Some(iv) = vm().gen_ivars.borrow_mut().get_mut(&(v.raw() as usize)) {
        if let Some(p) = iv.iter().position(|(n, _)| *n == name) { return Some(iv.remove(p).1); }
    }
    None
}

/// (name, value) of the set ivars in definition order.
pub fn ivar_list(c: &Ctx, v: Value) -> Vec<(Sym, Value)> {
    let mut out = vec![];
    if !v.is_heap() { return out; }
    if let Some(ivs) = c.obj_ivars(v) {
        let k = real_class_of(c, v);
        let names = &c.class(k).ivar_names;
        for (i, x) in ivs.iter().enumerate() { if x != UNDEF { out.push((names[i], x)); } }
        return out;
    }
    if let Some(iv) = vm().gen_ivars.borrow().get(&(v.raw() as usize)) { out.extend(iv.iter().cloned()); }
    out
}

// ---- constants -----------------------------------------------------------------------------

pub fn const_set(c: &mut Ctx, klass: Value, name: Sym, val: Value) { const_set_at(c, klass, name, val, None) }
/// const_set from Ruby code: remembers where (Module#const_source_location), warns on a redefinition.
pub fn const_set_here(c: &mut Ctx, klass: Value, name: Sym, val: Value) -> Result<(), Esc> {
    let klass = crate::args::Fixed::class(klass).get();   // classes never move
    let loc = if crate::rt::booted() { source_location(c) } else { None };
    if c.class(klass).consts.contains_key(&name) && vm().verbose.get() != NIL {
        let at = |l: Option<SrcLoc>| l.map_or(String::new(), |(f, n)| format!("{}:{}: ", f, n));
        let path = if klass == vm().c_object.get() { sym_str(name).to_string() } else { format!("{}::{}", class_path(c, klass), sym_str(name)) };
        let mut msg = format!("{}warning: already initialized constant {}\n", at(loc), path);
        if let Some(prev) = c.class(klass).const_loc_of(name) {
            msg.push_str(&format!("{}warning: previous definition of {} was here\n", at(Some(prev)), sym_str(name)));
        }
        // the value rooted across Warning.warn; a Warning.warn that raises leaves the constant assigned (as CRuby)
        let (v, warned) = crate::args::rooted(c, val, |c, v| { let r = crate::builtins::kernel::warning_write(c, msg.as_bytes()); Ok((v.get(), r)) })?;
        const_set_at(c, klass, name, v, loc);
        warned?;
        return call_const_added(c, klass, name);
    }
    const_set_at(c, klass, name, val, loc);
    call_const_added(c, klass, name)
}
/// klass.const_added(name), unless it is Module's own (empty) one.
pub fn call_const_added(c: &mut Ctx, klass: Value, name: Sym) -> Result<(), Esc> {
    let mid = intern(b"const_added");
    let me = lookup_method(c, class_of(klass), mid);
    match c.me_ref(me) {
        Some(m) if !(m.owner.get() == vm().c_module.get() && matches!(m.kind, MKind::Cfunc(..))) => { funcall(c, klass, mid, &[Value::sym(name)], std::ptr::null())?; Ok(()) }
        _ => Ok(()),
    }
}
fn const_set_at(c: &mut Ctx, klass: Value, name: Sym, val: Value, loc: Option<SrcLoc>) {
    let cd = c.class_mut(klass);
    if loc.is_some() || cd.cx.is_some() { return const_set_extra(c, klass, name, val, loc); }
    if cd.consts.insert(name, val).is_none() { cd.const_order.push(name); }
    cd.autoload.remove(&name);
    vm().const_serial.set(vm().const_serial.get() + 1);
    if is_class_or_module(val) && !has_perm_name(c, val) { name_class(c, val, klass, name); }
}
/// const_set_at with a location to record, or a class with constant bookkeeping (ClassData::cx).
#[inline(never)]
fn const_set_extra(c: &mut Ctx, klass: Value, name: Sym, val: Value, loc: Option<SrcLoc>) {
    if !c.class(klass).autoload_runs().is_empty() {
        let me = crate::builtins::thread::current_thread(c);
        if let Some(r) = c.class_mut(klass).cx_mut().autoloading.iter_mut().find(|r| r.name == name && r.thread == me) {
            // published when the autoload's require ends (other threads keep waiting on it)
            r.value = val; r.loc = loc;
            vm().const_serial.set(vm().const_serial.get() + 1);
            if is_class_or_module(val) && !has_perm_name(c, val) { name_class(c, val, klass, name); }
            return;
        }
    }
    let cd = c.class_mut(klass);
    if cd.consts.insert(name, val).is_none() { cd.const_order.push(name); }
    cd.autoload.remove(&name);
    match loc { Some(l) => { cd.cx_mut().const_loc.insert(name, l); } None => { if let Some(x) = cd.cx.as_mut() { x.const_loc.remove(&name); } } }
    vm().const_serial.set(vm().const_serial.get() + 1);
    if is_class_or_module(val) && !has_perm_name(c, val) { name_class(c, val, klass, name); }
}

/// File and line of the innermost Ruby-level frame (rb_source_location).
pub fn source_location(c: &Ctx) -> Option<SrcLoc> {
    let mut f = c.cur_frame();
    while let Some(fr) = f {
        if fr.kind != FK_CFUNC && !fr.iseq().is_null() { return Some((frame_file(fr), fr.line())); }
        f = c.prev_frame(fr);
    }
    None
}

pub fn const_get_at(c: &Ctx, klass: Value, name: Sym) -> Option<Value> { c.class(klass).consts.get(&name).copied() }

/// `klass::Name`: klass's ancestors, but one found in Object itself is not found unless klass is Object
/// (rb_const_search_from, exclude).
pub fn const_get_scoped(c: &mut Ctx, klass: Value, name: Sym) -> Result<Option<Value>, Esc> {
    let klass = crate::args::Fixed::class(klass).get();   // classes never move
    let o = vm().c_object.get();
    for &k in ancestors(c, klass).iter() {
        if k == o && klass != o { if has_const(c, o, name) { return Ok(None); } continue; }
        if let Some(v) = const_get_at(c, k, name) { return Ok(Some(v)); }
        if c.class(k).autoload.contains_key(&name) { if let Some(v) = do_autoload(c, k, name)? { return Ok(Some(v)); } }
    }
    Ok(None)
}
/// The ancestor of klass that holds `name` as `klass::Name` sees it.
pub fn const_owner_scoped(c: &Ctx, klass: Value, name: Sym) -> Option<Value> {
    let o = vm().c_object.get();
    ancestors(c, klass).iter().copied().find(|&k| has_const(c, k, name)).filter(|&k| k != o || klass == o)
}
pub fn const_get_inherit(c: &mut Ctx, klass: Value, name: Sym) -> Result<Option<Value>, Esc> {
    let klass = crate::args::Fixed::class(klass).get();   // classes never move
    for &k in ancestors(c, klass).iter() {
        if let Some(v) = const_get_at(c, k, name) { return Ok(Some(v)); }
        if c.class(k).autoload.contains_key(&name) { if let Some(v) = do_autoload(c, k, name)? { return Ok(Some(v)); } }
    }
    if c.class(klass).is_module {
        let o = vm().c_object.get();
        if let Some(v) = const_get_at(c, o, name) { return Ok(Some(v)); }
        if c.class(o).autoload.contains_key(&name) { return do_autoload(c, o, name); }
    }
    Ok(None)
}

/// An autoload constant as the running thread sees it (rb_autoloading_value / check_autoload_required).
pub enum Autoload {
    /// no autoload entry
    Absent,
    /// would load `path` (or waits for another thread loading it)
    Ready(Value),
    /// this thread is loading it: the value it assigned so far (None: still undefined)
    Own(Option<Value>, Option<SrcLoc>),
    /// its feature is already loaded: the constant is undefined
    Done,
}
pub fn autoload_state(c: &Ctx, k: Value, name: Sym) -> Autoload {
    let Some(&path) = c.class(k).autoload.get(&name) else { return Autoload::Absent };
    let me = crate::builtins::thread::current_thread(c);
    if let Some(r) = c.class(k).autoload_runs().iter().find(|r| r.name == name) {
        return if r.thread == me { Autoload::Own((r.value != UNDEF).then_some(r.value), r.loc) } else { Autoload::Ready(path) };
    }
    match crate::builtins::kernel::feature_state(c, path) {
        crate::builtins::kernel::FeatureState::LoadingByMe => Autoload::Own(None, None),
        crate::builtins::kernel::FeatureState::Provided => Autoload::Done,
        _ => Autoload::Ready(path),
    }
}
/// The constant is defined for `defined?` / const_defined? (an autoload counts until it is known to fail).
pub fn autoload_defined(c: &Ctx, k: Value, name: Sym) -> bool {
    match autoload_state(c, k, name) { Autoload::Ready(_) => true, Autoload::Own(v, _) => v.is_some(), _ => false }
}
/// k has constant `name` itself, a live autoload counting.
pub fn has_const(c: &Ctx, k: Value, name: Sym) -> bool {
    let cd = c.class(k);
    cd.consts.contains_key(&name) || (cd.autoload.contains_key(&name) && autoload_defined(c, k, name))
}

fn autoload_key(k: Value, name: Sym) -> u64 { (k.raw() as u64) ^ ((name.0 as u64) << 1) ^ 0x5a5a_0000_0000_0001 }

/// Run the autoload of k::name (rb_autoload_load): one thread loads, the others wait for it.
pub fn do_autoload(c: &mut Ctx, k: Value, name: Sym) -> Result<Option<Value>, Esc> {
    let k = crate::args::Fixed::class(k).get();   // classes never move
    let path = loop {
        // the thread is read again each round: waiting runs other threads and may collect
        let me = crate::builtins::thread::current_thread(c);
        if c.class(k).autoload_runs().iter().any(|r| r.name == name && r.thread != me) {
            let key = autoload_key(k, name);
            crate::builtins::thread::block_on(c, |c| Ok(!c.class(k).autoload_runs().iter().any(|r| r.name == name)), Some(key), None, true)?;
            continue;
        }
        match autoload_state(c, k, name) {
            Autoload::Ready(p) => break p,
            Autoload::Own(v, _) => return Ok(v),
            Autoload::Absent | Autoload::Done => return Ok(const_get_at(c, k, name)),
        }
    };
    // saruby's own lazy features define their constants directly (several per feature, by name)
    if c.str_bytes(path).starts_with(b"saruby/") {
        c.class_mut(k).autoload.remove(&name);
        crate::builtins::kernel::autoload_require(c, path)?;
        return Ok(const_get_at(c, k, name));
    }
    let me = crate::builtins::thread::current_thread(c);
    c.class_mut(k).cx_mut().autoloading.push(AutoloadRun { name, thread: me, value: UNDEF, loc: None });
    // path parked across the require (it runs Ruby code); the thread is read again after it
    c.park(1, |c, pp| {
    pp.set(0, path);
    let r = crate::builtins::kernel::autoload_require(c, pp.get(0));
    let me = crate::builtins::thread::current_thread(c);
    let path = pp.get(0);
    let runs = &mut c.class_mut(k).cx_mut().autoloading;
    let run = runs.iter().position(|r| r.name == name && r.thread == me).map(|i| runs.remove(i));
    crate::builtins::blop::notify(c, autoload_key(k, name));
    r?;
    match run {
        Some(run) if run.value != UNDEF => const_set_at(c, k, name, run.value, run.loc),
        // loaded without defining it: the autoload is gone
        _ => if const_get_at(c, k, name).is_none() && c.class_mut(k).autoload.remove(&name).is_some() {
            if let Some(x) = c.class_mut(k).cx.as_mut() { x.const_loc.remove(&name); }
            if vm().verbose.get() == TRUE {
                let f = String::from_utf8_lossy(c.str_bytes(path)).into_owned();
                let what = if k == vm().c_object.get() { sym_str(name).to_string() } else { format!("{}::{}", class_path(c, k), sym_str(name)) };
                crate::builtins::kernel::gvar_warn(c, &format!("Expected {} to define {} but it didn't", f, what), false)?;
            }
        },
    }
    Ok(const_get_at(c, k, name))
    })
}

/// Some constant was made private or deprecated (const_access_check has work to do).
pub static CONST_VIS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// `parent::name` (scoped) or const_get found a constant: a private one is an error when scoped, a deprecated one warns.
#[inline]
/// Some(v): a private constant was replaced by const_missing's value.
pub fn const_access_check(c: &mut Ctx, parent: Value, name: Sym, scoped: bool) -> Result<Option<Value>, Esc> {
    if !CONST_VIS.load(std::sync::atomic::Ordering::Relaxed) { return Ok(None); }
    const_access_slow(c, parent, name, scoped)
}
#[cold]
fn const_access_slow(c: &mut Ctx, parent: Value, name: Sym, scoped: bool) -> Result<Option<Value>, Esc> {
    let o = vm().c_object.get();
    let owner = ancestors(c, parent).iter().copied().find(|&k| c.class(k).consts.contains_key(&name))
        .or_else(|| (c.class(parent).is_module && c.class(o).consts.contains_key(&name)).then_some(o));
    let Some(owner) = owner else { return Ok(None) };
    if scoped && c.class(owner).private_consts.contains(&name) {
        // parent.const_missing(name); Module's own raises the private-constant error naming the owner
        crate::builtins::object::PRIVATE_REF.set(Some((owner, name)));
        let r = const_missing(c, parent, name);
        crate::builtins::object::PRIVATE_REF.set(None);
        return r.map(Some);
    }
    if c.class(owner).is_deprecated(name) { warn_deprecated_const(c, owner, name)?; }
    Ok(None)
}
pub fn warn_deprecated_const(c: &mut Ctx, owner: Value, name: Sym) -> Result<(), Esc> {
    let path = if owner == vm().c_object.get() { sym_str(name).to_string() } else { format!("{}::{}", class_path(c, owner), sym_str(name)) };
    crate::builtins::kernel::category_warn(c, &format!("constant {} is deprecated", path), 0, "deprecated")
}

/// Lexical scope first (not including the top level), then the cref class's ancestors, then Object.
pub fn const_lookup(c: &mut Ctx, cref: *const Cref, name: Sym) -> RV {
    let vm = vm();
    let mut cr = cref;
    unsafe {
        while !cr.is_null() && !(*cr).prev.is_null() {
            let k = cref_klass(c, &*cr);
            if let Some(v) = const_get_at(c, k, name) { return Ok(v); }
            if c.class(k).autoload.contains_key(&name) { if let Some(v) = do_autoload(c, k, name)? { return Ok(v); } }
            cr = (*cr).prev;
        }
    }
    let start = if cref.is_null() { vm.c_object.get() } else { cref_klass(c, unsafe { &*cref }) };
    if let Some(v) = const_get_inherit(c, start, name)? { return Ok(v); }
    if c.class(start).is_module { if let Some(v) = const_get_inherit(c, vm.c_object.get(), name)? { return Ok(v); } }
    const_missing(c, start, name)
}

pub fn const_missing(c: &mut Ctx, klass: Value, name: Sym) -> RV {
    let me = lookup_method(c, class_of(klass), s::const_missing);
    if !me.is_null() && !matches!(unsafe { (*me).kind }, MKind::Cfunc(..)) {
        return funcall(c, klass, s::const_missing, &[Value::sym(name)], std::ptr::null());
    }
    if let Some(e) = crate::builtins::object::private_ref_error(c, name)? { return Err(e); }
    let msg = if klass == vm().c_object.get() { format!("uninitialized constant {}", sym_str(name)) }
              else { format!("uninitialized constant {}::{}", crate::builtins::object::mesg_receiver_name(c, klass), sym_str(name)) };
    let e = make_name_error(c, vm().c_name_error.get(), &msg, Value::sym(name), klass)?;
    Err(raise_exc(c, e))
}

// ---- object allocation helpers ------------------------------------------------------------

#[inline]
pub fn new_object(c: &mut Ctx, klass: Value) -> Value {
    // slots for every ivar an instance of the class has had: initialize never grows it
    let n = c.class(klass).ivar_names.len();
    c.alloc_with(klass, move || Body::Object(crate::ivbuf::IvBuf::filled(n)))
}
#[cold]
#[inline(never)]
fn new_object_held(c: &mut Ctx, klass: Value, blk: *const Block) -> Value { with_block_held(c, blk, |c| new_object(c, klass)) }

pub fn object_id(v: Value) -> u64 {
    if v.is_fixnum() { return (v.as_fix() as u64).wrapping_mul(2).wrapping_add(1); }
    if !v.is_heap() { return v.raw(); }
    let vm = vm();
    let key = v.raw();
    if let Some(&id) = vm.object_ids.borrow().get(&key) { return id; }
    vm.next_object_id.set(vm.next_object_id.get() + 8);
    let id = vm.next_object_id.get();
    vm.object_ids.borrow_mut().insert(key, id);
    // the entry goes when the object does (gc.rs forget): its address may hold another object later
    obj_set_flags(v, FL_HAS_ID);
    id
}

/// The address #inspect / #to_s print: derived from the object id, so a moving GC does not change it (as koruby).
pub fn inspect_addr(v: Value) -> u64 { if v.is_heap() { 0x0000_7a00_0000_0000 + object_id(v) } else { v.raw() } }

pub fn on_free_data(p: *mut RObj) {
    let vm = vm();
    let hooks = vm.data_free_hooks.borrow().clone();
    for f in hooks { f(p); }
}

// ---- exceptions -----------------------------------------------------------------------------

// the backtrace, cause and hooks of a raise; e parked: they allocate (docs/gc_moving.md 2.2)
#[cold]
#[inline(never)]
pub fn raise_exc(c: &mut Ctx, e: Value) -> Esc {
    match raise_prepare(c, e) { Ok(e) => { c.esc = EscKind::Raise; c.esc_val = e; Esc } Err(x) => x }
}

#[inline(always)]
fn raise_prepare(c: &mut Ctx, e: Value) -> RV {
    c.park(1, |c, p| {
        p.set(0, e);
        if ivar_get(c, e, s::bt) == NIL && is_exception(c, e) {
            let bt = make_backtrace_lazy(c, 0);
            ivar_set_raw(c, p.get(0), s::bt, bt);
            if user_set_backtrace(c, p.get(0)) { call_set_backtrace(c, p.get(0)); }
        }
        let e = p.get(0);
        if c.errinfo != NIL && c.errinfo != e && is_exception(c, e) { implicit_cause(c, e); }
        // $DEBUG or a raise hook
        if vm().raise_hooks.get() && is_exception(c, e) { raise_hooks(c, e); }
        Ok(p.get(0))
    })
}

/// Some method named set_backtrace was defined after boot (raise then looks for a user-defined one).
pub static SET_BACKTRACE_DEFINED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A #set_backtrace other than Exception's own (setup_exception calls it with the captured lines).
pub fn user_set_backtrace(c: &Ctx, e: Value) -> bool {
    if !SET_BACKTRACE_DEFINED.load(std::sync::atomic::Ordering::Relaxed) { return false; }
    let me = lookup_method(c, class_of(e), s::set_backtrace);
    match c.me_ref(me).map(|m| m.kind) {
        Some(MKind::Cfunc(f, _)) => f as *const () as usize != crate::builtins::exception::exc_set_backtrace as *const () as usize,
        Some(_) => true,
        None => false,
    }
}
/// The escape state saved by with_esc_saved: its Values (esc_val, esc_tag_v, errinfo) in park slots, and one
/// slot for the caller (keep / kept).
pub struct EscSaved<'p, 's> { q: &'p crate::gc::Park<'s>, kind: EscKind, tag: u64 }
impl EscSaved<'_, '_> {
    /// Put the saved esc / esc_val / esc_tag / esc_tag_v / errinfo back, read from their slots.
    pub fn restore(&self, c: &mut Ctx) { c.esc = self.kind; c.esc_val = self.q.get(0); c.esc_tag = self.tag; c.esc_tag_v = self.q.get(1); c.errinfo = self.q.get(2); }
    pub fn kind(&self) -> EscKind { self.kind }
    pub fn val(&self) -> Value { self.q.get(0) }
    /// A Value of the caller's held across `f` (read back with kept).
    pub fn keep(&self, v: Value) { self.q.set(3, v) }
    pub fn kept(&self) -> Value { self.q.get(3) }
}
/// Save the escape state for `f`, which may run Ruby code and collect, and restore it with `s.restore(c)`:
/// a tuple copy of c.esc_val / esc_tag_v / errinfo would be stale after the collection.  The one helper for
/// this; after_cleanup is its ensure-shaped form.
pub fn with_esc_saved<R>(c: &mut Ctx, f: impl FnOnce(&mut Ctx, &EscSaved) -> R) -> R {
    c.park_low(4, |c, q| {
        q.set(0, c.esc_val); q.set(1, c.esc_tag_v); q.set(2, c.errinfo);
        let s = EscSaved { q: &q, kind: c.esc, tag: c.esc_tag };
        f(c, &s)
    })
}
/// `f` (a cleanup that may allocate) runs while the escape state and the result `r` of the guarded code sit in
/// slots (with_esc_saved); afterwards `r` is returned read from its slot, and when `r` is an Err its escape state
/// is put back, unless `f` failed too and `r_wins` is false (the later error then stands).  `f` is given the
/// guarded code's value (the result, or the raised exception) as it is when `f` starts.
pub fn after_cleanup<T>(c: &mut Ctx, r: RV, r_wins: bool, f: impl FnOnce(&mut Ctx, Value) -> Result<T, Esc>) -> (RV, Result<T, Esc>) {
    with_esc_saved(c, |c, sv| {
        sv.keep(match &r { Ok(v) => *v, Err(_) => sv.val() });
        let t = f(c, sv.kept());
        let r = match r { Ok(_) => Ok(sv.kept()), Err(e) => { if r_wins || t.is_ok() { sv.restore(c); } Err(e) } };
        (r, t)
    })
}

/// setup_exception's set_backtrace call: the Locations stay, a failure inside is dropped.
// the exception parked (locs / lines and the call allocate)
#[cold]
#[inline(never)]
pub fn call_set_backtrace(c: &mut Ctx, e: Value) {
    c.park_low(3, |c, q| {
        q.set(0, e);
        q.set(1, crate::builtins::exception::exc_locations(c, q.get(0)));
        q.set(2, exc_bt(c, q.get(0)));
        ivar_set_raw(c, q.get(0), s::bt, NIL);
        with_esc_saved(c, |c, sv| { let _ = funcall(c, q.get(0), s::set_backtrace, &[q.get(2)], std::ptr::null()); sv.restore(c); });
        ivar_set_raw(c, q.get(0), crate::symbol::intern(b"__bt_locs"), q.get(1));
        ivar_set_raw(c, q.get(0), crate::symbol::intern(b"__bt_set"), NIL);
    })
}

/// $! becomes the cause of an exception that has none (and is then a cause itself: its own is nil).
#[cold]
#[inline(never)]
fn implicit_cause(c: &mut Ctx, e: Value) {
    if ivar_defined(c, e, s::cause) { return; }
    let x = c.errinfo;
    ivar_set_raw(c, e, s::cause, x);
    if !ivar_defined(c, x, s::cause) { ivar_set_raw(c, x, s::cause, NIL); }
}

#[cold]
#[inline(never)]
fn raise_hooks(c: &mut Ctx, e: Value) {
    // e parked: debug_report may collect, trace_raise then reads it again
    c.park_low(1, |c, p| {
        p.set(0, e);
        if vm().debug_flag.get() { debug_report(c, p.get(0)); }
        if trace_mask() & EV_RAISE != 0 { crate::builtins::tracepoint::trace_raise(c, p.get(0)); }
    })
}
/// Vm::raise_hooks after $DEBUG or the trace mask changed.
pub fn update_raise_hooks() { let v = vm(); v.raise_hooks.set(v.debug_flag.get() || trace_mask() & EV_RAISE != 0); }

/// $DEBUG: "Exception 'X' at file:line - message" on every raise.
#[cold]
fn debug_report(c: &mut Ctx, e: Value) {
    // parked: the exception, and the escape value saved across #message
    c.park_low(2, |c, q| {
        q.set(0, e);
        let at = match backtrace_lines(c, 0).first() { Some(l) => l.split(":in ").next().unwrap_or("").to_string(), None => String::new() };
        let esc = c.esc;
        q.set(1, c.esc_val);
        let msg = crate::builtins::exception::exc_message_str(c, q.get(0)).unwrap_or_default();
        c.esc = esc; c.esc_val = q.get(1);
        eprintln!("Exception '{}' at {} - {}", class_path(c, real_class_of(c, q.get(0))), at, msg);
    })
}

pub fn is_exception(c: &Ctx, v: Value) -> bool {
    v.is_heap() && is_kind_of(c, v, vm().c_exception.get())
}

pub fn is_kind_of(c: &Ctx, v: Value, k: Value) -> bool {
    let kl = class_of(v);
    if kl == k { return true; }
    ancestors(c, kl).contains(&k)
}

pub fn make_exception(c: &mut Ctx, klass: Value, msg: &str) -> Value {
    let klass = crate::args::Fixed::class(klass).get();   // classes never move
    let m = c.str_new(msg.as_bytes());
    exc_with_mesg(c, klass, m)
}

/// An exception of `klass` with the message String `m` (parked while the exception is allocated).
pub fn make_exception_with(c: &mut Ctx, klass: Value, m: Value) -> Value { exc_with_mesg(c, klass, m) }
fn exc_with_mesg(c: &mut Ctx, klass: Value, m: Value) -> Value {
    c.park_low(1, |c, p| {
        p.set(0, m);
        let e = new_object(c, klass);
        ivar_set_raw(c, e, s::mesg, p.get(0));
        e
    })
}

/// rb_sprintf's result: ASCII text is BINARY, else UTF-8.
pub fn str_new_rb(c: &mut Ctx, s: &str) -> Value { c.str_new_enc(s.as_bytes(), if s.is_ascii() { ENC_BINARY } else { ENC_UTF8 }) }

/// rb_raise's message: ASCII text is BINARY (NameError's lazily built message: US-ASCII), else UTF-8.
pub fn make_exception_rb(c: &mut Ctx, klass: Value, msg: &str) -> Value {
    let klass = crate::args::Fixed::class(klass).get();   // classes never move
    let enc = if !msg.is_ascii() { ENC_UTF8 }
        else if klass == vm().c_name_error.get() || klass == vm().c_no_method_error.get() { ENC_ASCII } else { ENC_BINARY };
    let m = c.str_new_enc(msg.as_bytes(), enc);
    exc_with_mesg(c, klass, m)
}

pub fn make_name_error(c: &mut Ctx, klass: Value, msg: &str, name: Value, recv: Value) -> RV {
    // name and receiver in slots while the exception is made (they may move), then the exception too
    c.park(3, |c, p| {
        p.set(0, name); p.set(1, recv);
        let e = make_exception_rb(c, klass, msg);
        p.set(2, e);
        ivar_set_raw(c, p.get(2), s::name, p.get(0));
        ivar_set_raw(c, p.get(2), s::receiver, p.get(1));
        Ok(p.get(2))
    })
}

/// klass is a class (never moved); the exception is not held across a GC point.  gc::eval: #initialize may be Ruby.
pub fn raise_msg(c: &mut Ctx, klass: Value, msg: &str) -> Esc {
    crate::gc::eval(c, |c| { let e = make_exception_rb(c, klass, msg); raise_exc(c, e) })
}

pub fn err<T>(c: &mut Ctx, klass: Value, msg: impl AsRef<str>) -> Result<T, Esc> { Err(raise_msg(c, klass, msg.as_ref())) }
/// The error of compiling `path` (pm_parse_process_error): a SyntaxError with #path, or prism's ArgumentError / LoadError.
pub fn syntax_err<T>(c: &mut Ctx, ce: crate::compile::CompileError, path: &str) -> Result<T, Esc> {
    let e = compile_error_exc(c, ce, path);
    Err(raise_exc(c, e))
}
pub fn compile_error_exc(c: &mut Ctx, ce: crate::compile::CompileError, path: &str) -> Value {
    use crate::builtins::encoding as en;
    let vmr = vm();
    let klass = match ce.level { 1 => vmr.c_argument_error.get(), 2 => vmr.c_load_error.get(), 3 => vmr.c_system_stack_error.get(), _ => vmr.c_syntax_error.get() };
    let enc = if ce.level == 2 { en::locale_enc() } else { en::find_enc(ce.enc.as_bytes()).unwrap_or(crate::object::ENC_UTF8) };
    let m = c.str_new_enc(&ce.msg, enc);
    let e = make_exception_with(c, klass, m);
    // e parked while its backtrace and path are made
    c.park_low(1, |c, pk| {
        pk.set(0, e);
        if ce.compile { let p = c.str_new(path.as_bytes()); let bt = c.ary_new_from(&[p]); let _ = crate::builtins::exception::exc_set_backtrace::call(c, pk.get(0), &[bt], Blk::NONE); }
        match ce.level {
            0 => { let p = c.str_new(path.as_bytes()); ivar_set_raw(c, pk.get(0), crate::symbol::intern(b"path"), p); }
            2 => ivar_set_raw(c, pk.get(0), crate::symbol::intern(b"path"), NIL),
            _ => {}
        }
        pk.get(0)
    })
}
pub fn arg_err<T>(c: &mut Ctx, msg: impl AsRef<str>) -> Result<T, Esc> { err(c, vm().c_argument_error.get(), msg) }
pub fn type_err<T>(c: &mut Ctx, msg: impl AsRef<str>) -> Result<T, Esc> { err(c, vm().c_type_error.get(), msg) }

pub fn argc_err<T>(c: &mut Ctx, given: usize, min: i32, max: i32) -> Result<T, Esc> {
    let exp = if max < 0 { format!("{}+", min) } else if min == max { format!("{}", min) } else { format!("{}..{}", min, max) };
    arg_err(c, format!("wrong number of arguments (given {}, expected {})", given, exp))
}

#[inline]
pub fn check_argc(c: &mut Ctx, args: &[Value], min: usize, max: usize) -> Result<(), Esc> {
    if args.len() < min || args.len() > max { return argc_err(c, args.len(), min as i32, max as i32); }
    Ok(())
}

// gc::eval: #inspect runs Ruby code
pub fn raise_frozen(c: &mut Ctx, v: Value) -> Esc { crate::gc::eval(c, |c| raise_frozen_body(c, v)) }
fn raise_frozen_body(c: &mut Ctx, v: Value) -> Esc {
    // rb_error_frozen_object: an #inspect that modifies the object gives " ..." (rb_exec_recursive)
    let tag = crate::symbol::intern(b"__frozen_inspect__");
    // the object in a slot: its #inspect and the exception's allocation may move it
    c.park_low(2, |c, p| {
        p.set(0, v);
        let insp = if crate::legacy::recursion_enter(v, tag) {
            let r = crate::builtins::kernel::inspect_str(c, v);
            crate::legacy::recursion_leave(p.get(0), tag);
            match r { Ok(s) => s, Err(e) => return e }
        } else { " ...".into() };
        let k = real_class_of(c, p.get(0));
        let msg = format!("can't modify frozen {}: {}", class_path(c, k), insp);
        let e = make_exception_rb(c, vm().c_frozen_error.get(), &msg);
        p.set(1, e);
        ivar_set_raw(c, p.get(1), s::receiver, p.get(0));
        raise_exc(c, p.get(1))
    })
}

#[inline]
pub fn check_frozen(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    if !v.is_heap() || obj_flags(v) & FL_MODIFY_CHECK != 0 { return modify_check_slow(c, v); }
    Ok(())
}
/// check_frozen that hands `v` back: the chilled-String warning allocates, so the caller reads `v` from the result.
#[inline]
pub fn check_frozen_v(c: &mut Ctx, v: Value) -> RV {
    if !v.is_heap() || obj_flags(v) & FL_MODIFY_CHECK != 0 { return c.park(1, |c, p| { p.set(0, v); modify_check_slow(c, v)?; Ok(p.get(0)) }); }
    Ok(v)
}
/// check_frozen's slow path: frozen / locked raise, a chilled String warns once.
#[cold]
pub fn modify_check_slow(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    if !v.is_heap() || obj_flags(v) & (FL_FROZEN | FL_TMPLOCK) != 0 { return Err(raise_frozen_or_locked(c, v)); }
    unchill(c, v)
}
/// The first write to a chilled String: the deprecation warning, then an ordinary String.
#[cold]
pub fn unchill(c: &mut Ctx, v: Value) -> Result<(), Esc> {
    let f = obj_flags(v);
    if f & FL_CHILLED_ANY == 0 { return Ok(()); }
    crate::heap::obj_clear_flags(v, FL_CHILLED_ANY);
    if c.vm().verbose.get() == NIL || !crate::builtins::misc::warning_category_enabled(0) { return Ok(()); }
    let m = if f & FL_CHILLED_SYM != 0 { format!("string returned by :{}.to_s will be frozen in the future", String::from_utf8_lossy(c.str_bytes(v))) }
        else { "literal string will be frozen in the future (run with --debug-frozen-string-literal for more information)".to_string() };
    crate::builtins::kernel::warn_deprecated(c, &m)
}
/// FrozenError, or str_modifiable's error for a String locked by IO::Buffer (FL_TMPLOCK).
#[cold]
pub fn raise_frozen_or_locked(c: &mut Ctx, v: Value) -> Esc {
    if is_frozen(v) { return raise_frozen(c, v); }
    crate::gc::eval(c, |c| { let e = make_exception(c, vm().c_runtime_error.get(), "can't modify string; temporarily locked"); raise_exc(c, e) })
}

pub fn frame_label(c: &Ctx, f: &Frame) -> String { frame_label_of(c, f.kind, f.me, f.iseq()) }

/// The class a backtrace label names for a method entry: an alias keeps the defining class of the original.
pub fn alias_def_class(c: &Ctx, me: *const MethodEntry) -> Value {
    let Some(m) = c.me_ref(me) else { return NIL };
    if m.owner != m.orig_owner && vm().alias_names.borrow().contains_key(&(me as usize))
        && is_class_or_module(m.orig_owner.get()) { return m.orig_owner.get(); }
    m.owner.get()
}
pub fn frame_label_of(c: &Ctx, kind: u8, fme: *const MethodEntry, iseq: *const Iseq) -> String {
    unsafe {
        if kind == FK_CFUNC {
            let k = real_class_of_for_label(c, NIL, fme);
            return format!("{}{}", k, sym_str((*fme).name));
        }
        if iseq.is_null() { return "<main>".into(); }
        let is = &*iseq;
        match is.kind {
            IseqKind::Method => {
                if !fme.is_null() {
                    let me = &*fme;
                    let owner = alias_def_class(c, fme);
                    let pre = method_owner_label(c, owner);
                    return format!("{}{}", pre, sym_str(me.name));
                }
                is.info.label.clone()
            }
            IseqKind::Block | IseqKind::Lambda if !fme.is_null() => {
                // "block in m" -> "block in Owner#m" when the block's home is that method
                let me = &*fme;
                let l = &is.info.label;
                let mname = sym_str(me.name);
                match l.find(" in ") {
                    Some(p) if l[p + 4..] == *mname => format!("{}{}{}", &l[..p + 4], method_owner_label(c, alias_def_class(c, fme)), mname),
                    _ => l.clone(),
                }
            }
            _ => is.info.label.clone(),
        }
    }
}

fn real_class_of_for_label(c: &Ctx, recv: Value, me: *const MethodEntry) -> String {
    let owner = if me.is_null() { real_class_of(c, recv) } else { unsafe { (*me).owner.get() } };
    let cd = c.class(owner);
    if cd.is_singleton {
        if is_class_or_module(cd.attached) { return format!("{}.", class_path(c, cd.attached)); }
        return String::new();
    }
    format!("{}#", class_path(c, owner))
}

fn method_owner_label(c: &Ctx, owner: Value) -> String {
    let cd = c.class(owner);
    if cd.is_singleton {
        if is_class_or_module(cd.attached) { return format!("{}.", class_path(c, cd.attached)); }
        return String::new();
    }
    if cd.name.is_none() || cd.temp_name { return String::new(); }
    if owner == vm().c_object.get() { return "Object#".into(); }
    format!("{}#", class_path(c, owner))
}

pub fn frame_file(f: &Frame) -> &'static str {
    unsafe { if f.iseq().is_null() { "-" } else { (*f.iseq()).info.file } }
}

/// Backtrace as an Array of "file:line:in 'label'" strings.
pub fn make_backtrace(c: &mut Ctx, skip: usize) -> Value {
    let lines = backtrace_lines(c, skip);
    lines_to_array(c, lines)
}
fn lines_to_array(c: &mut Ctx, lines: Vec<String>) -> Value {
    let a = c.ary_new_capa(lines.len());
    // a parked: each str_new may collect
    c.park_low(1, |c, p| {
        p.set(0, a);
        for l in lines { let s = c.str_new(l.as_bytes()); c.ary_push(p.get(0), s); }
        p.get(0)
    })
}

/// One frame of a captured backtrace: what frame_label needs, plus where it is: its Pos, read (line, node id)
/// only when the backtrace is formatted; `at` is the iseq whose own line a Pos::info is (a cfunc frame takes
/// its caller's file and position).
#[derive(Clone, Copy)]
pub struct RawFrame { kind: u8, me: *const MethodEntry, iseq: *const Iseq, file: &'static str, pos: Pos, at: *const Iseq }

/// An exception's backtrace kept as raw frames: formatted when first read (most never are).
pub struct RawBt { frames: Vec<RawFrame>, skip: usize }
impl RData for RawBt {
    fn visit(&mut self, m: &mut crate::gc::Visitor) { for f in &self.frames { visit_me(m, f.me); } }
    fn as_any(&self) -> &dyn std::any::Any { self }
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any { self }
}

/// The backtrace at this point, unformatted (stored in an exception's `bt`).
pub fn make_backtrace_lazy(c: &mut Ctx, skip: usize) -> Value {
    let frames = capture_frames(c);
    c.alloc(vm().c_object.get(), Body::Data(Box::new(RawBt { frames, skip })))
}

/// The iseq of the first Ruby-level frame of a captured backtrace (NameError#local_variables), or null.
pub fn raw_bt_ruby_iseq(c: &Ctx, v: Value) -> *const Iseq {
    let Some(raw) = c.data::<RawBt>(v) else { return std::ptr::null() };
    raw.frames.iter().find(|f| f.kind != FK_CFUNC && !f.iseq.is_null()).map_or(std::ptr::null(), |f| f.iseq)
}

/// An exception's backtrace (Array of String, or nil), formatting a captured one in place (a NameError keeps it for
/// local_variables); the lines' node ids go to `__bt_nids` (backtrace_locations).
pub fn exc_bt(c: &mut Ctx, e: Value) -> Value {
    let v = ivar_get(c, e, s::bt);
    let Some(raw) = c.data::<RawBt>(v) else { return v };
    let lines = format_frames_n(c, &raw.frames, raw.skip, usize::MAX, false).unwrap_or_default();
    // both Arrays parked while the lines' Strings are made
    // slots 2, 3: the exception and its raw backtrace (the allocations below may move them)
    c.park_low(4, |c, p| {
        p.set(2, e); p.set(3, v);
        p.set(0, c.ary_new_capa(lines.len()));
        p.set(1, c.ary_new_capa(lines.len()));
        for l in &lines { let s = c.str_new(l.to_string().as_bytes()); c.ary_push(p.get(0), s); c.ary_push(p.get(1), nid_value(l.nid)); }
        ivar_set_raw(c, p.get(2), s::bt, p.get(0));
        ivar_set_raw(c, p.get(2), intern(b"__bt_nids"), p.get(1));
        crate::builtins::exception::keep_raw_bt(c, p.get(2), p.get(3));
        p.get(0)
    })
}

fn capture_frames(c: &Ctx) -> Vec<RawFrame> {
    let mut frames: Vec<RawFrame> = Vec::with_capacity(16);
    let mut f = c.frame;
    // the prelude's helpers (the internal module's methods) are not frames of Ruby's, as CRuby's C helpers
    let im = obj_klass(c.vm().m_internal.get());
    let im = if c.class(im).is_singleton { im } else { NIL };
    unsafe {
        while !f.is_null() {
            let fr = &*f;
            let iseq = fr.iseq();
            if fr.me.is_null() || (*fr.me).owner.get() != im { frames.push(RawFrame { kind: fr.kind, me: fr.me, iseq, file: frame_file(fr), pos: fr.pos, at: iseq }); }
            f = fr.prev;
        }
    }
    // cfunc frames take the file/line of the nearest Ruby caller
    let (mut last_file, mut last_pos, mut last_at): (&'static str, Pos, *const Iseq) = ("-", Pos::info(&LINE_0), std::ptr::null());
    for fr in frames.iter_mut().rev() {
        if fr.kind == FK_CFUNC { fr.file = last_file; fr.pos = last_pos; fr.at = last_at; } else { last_file = fr.file; last_pos = fr.pos; last_at = fr.at; }
    }
    frames
}

/// A backtrace line's node id: of code from eval (no absolute path).
pub const NID_EVAL: u32 = u32::MAX;
/// A Location's __nid: the id, or false for code from eval.
pub fn nid_value(n: u32) -> Value { if n == NID_EVAL { FALSE } else { Value::fix(n as i64) } }

/// The line of `pos` and the prism node id of its code (CRuby's node_id_for_backtrace_location; 0: none): a
/// node's tag, or at a body's own line its definition's.
fn line_nid(pos: Pos, info: Option<&CodeInfo>) -> (u32, u32) {
    let (line, node) = pos.line_node();
    (line, match (node, info) {
        (Some(n), _) => crate::node::node_tag(n),
        (None, Some(i)) if pos.is_info(&i.line) => i.nid,
        _ => 0,
    })
}

/// A line of a backtrace (Thread::Backtrace::Location's parts).
pub struct BtLine { pub file: &'static str, pub line: u32, pub label: String, pub nid: u32 }
impl std::fmt::Display for BtLine {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { write!(f, "{}:{}:in '{}'", self.file, self.line as i32, self.label) }
}

fn format_frames(c: &Ctx, frames: &[RawFrame], skip: usize) -> Vec<String> { format_frames_n(c, frames, skip, usize::MAX, false).unwrap_or_default().iter().map(|l| l.to_string()).collect() }
/// Lines skip..skip+n only: the others are not formatted (caller(0, 1) deep in a stack).
/// None: fewer than `skip` frames (caller's nil).
/// `no_internal_eval`: frames of eval'd source named "<internal:...>" do not count (warn's uplevel).
fn format_frames_n(c: &Ctx, frames: &[RawFrame], skip: usize, n: usize, no_internal_eval: bool) -> Option<Vec<BtLine>> {
    let mut vis: Vec<RawFrame> = Vec::with_capacity(frames.len());
    unsafe {
        for fr in frames {
            if fr.kind != FK_CFUNC && fr.iseq.is_null() { continue; }
            // CRuby's send/__send__ and Proc#call/yield/===/[] do not push a frame
            if fr.kind == FK_CFUNC && (fr.me.is_null() == false && ((*fr.me).name == s::send || (*fr.me).name == s::__send__)) { continue; }
            if fr.kind == FK_CFUNC && fr.me == vm().ids.c_new.get() { continue; }   // CRuby 4.0 has no Class#new frame
            if fr.kind == FK_CFUNC && !fr.me.is_null() && (*fr.me).owner.get() == vm().c_proc.get() && matches!(sym_str((*fr.me).name).as_ref(), "call" | "yield" | "===" | "[]") { continue; }
            // a cfunc frame takes its caller's file; only eval'd source counts as internal here, not saruby's own prelude
            if no_internal_eval && fr.file.starts_with("<internal:") && in_eval(c, if fr.at.is_null() { fr.iseq } else { fr.at }) { continue; }
            vis.push(*fr);
        }
    }
    if vis.len() < skip { return None; }
    let vis = collapse_internal(c, &vis[skip..]);
    let mut out = vec![];
    for fr in vis.iter().take(n) {
        let (line, nid) = line_nid(fr.pos, c.iseq_ref(fr.at).map(|i| &i.info));
        // code from eval has no absolute path (CRuby: realpath nil), so no node to look up either
        out.push(BtLine { file: fr.file, line, label: frame_label_of(c, fr.kind, fr.me, fr.iseq), nid: if in_eval(c, fr.iseq) { NID_EVAL } else { nid } });
    }
    Some(out)
}

/// Is `is` (or one of its parents) the iseq of eval'd source?
fn in_eval(c: &Ctx, mut is: *const Iseq) -> bool {
    while let Some(i) = c.iseq_ref(is) {
        if i.kind == IseqKind::Eval { return true; }
        is = i.parent.get();
    }
    false
}

/// A frame of the prelude's / lib's own Ruby code (not eval'd source that names itself "<internal:...>").
fn is_internal_frame(c: &Ctx, fr: &RawFrame) -> bool {
    fr.file.starts_with("<internal:") && !in_eval(c, if fr.at.is_null() { fr.iseq } else { fr.at })
}

/// The frame of a singleton define_method body itself (Data.define's `new`; not an accessor or a block inside it).
fn is_define_method_body(c: &Ctx, f: &RawFrame) -> bool {
    if f.kind == FK_CFUNC { return false; }
    let Some(me) = c.me_ref(f.me) else { return false };
    let Some(p) = me.bmethod() else { return false };
    if !c.class(me.owner.get()).is_singleton { return false; }
    matches!(c.proc_data(p).blk.kind, BlockKind::Iseq(is) if std::ptr::eq(is, f.iseq))
}

/// The prelude's methods are C functions in CRuby: a call from user code is one frame at the caller's file and
/// line, and what the method itself calls (blocks, helpers) has none.  A run holding a top / class body (a lib
/// being loaded) or without a caller is kept as it is.
fn collapse_internal<'a>(c: &Ctx, v: &'a [RawFrame]) -> std::borrow::Cow<'a, [RawFrame]> {
    if !v.iter().any(|f| is_internal_frame(c, f)) { return std::borrow::Cow::Borrowed(v); }
    let mut out: Vec<RawFrame> = Vec::with_capacity(v.len());
    let kind_of = |f: &RawFrame| if f.kind == FK_CFUNC { None } else { c.iseq_ref(f.iseq).map(|i| i.kind) };
    let mut i = 0;
    while i < v.len() {
        if !is_internal_frame(c, &v[i]) { out.push(v[i]); i += 1; continue; }
        let mut j = i;
        while j < v.len() && is_internal_frame(c, &v[j]) { j += 1; }
        let run = &v[i..j];
        let body = run.iter().any(|f| matches!(kind_of(f), Some(k) if !matches!(k, IseqKind::Method | IseqKind::Block | IseqKind::Lambda)));
        if body || j == v.len() { out.extend_from_slice(run); }
        else {
            // the outermost Method, plus what CRuby has a C function (own frame) for: `initialize`, a define_method body
            let caller = &v[j];
            let last = run.len() - 1;
            // under an Enumerable method (C in CRuby) its own #each call has a frame of its own (a cfunc here, or a prelude Method)
            let enum_outer = c.me_ref(run[last].me).is_some_and(|m| m.owner.get() == c.vm().m_enumerable.get() || (m.name == s::each && class_path(c, m.owner.get()) == "Enumerator::Chain"));
            for (k, f) in run.iter().enumerate() {
                let c_like = is_define_method_body(c, f);
                let named = |n| c.me_ref(f.me).is_some_and(|m| m.name == n);
                let keep = c_like || (k == last && kind_of(f) == Some(IseqKind::Method))
                    || (kind_of(f) == Some(IseqKind::Method) && named(s::initialize))
                    || (enum_outer && k != last && named(s::each) && (f.kind == FK_CFUNC || kind_of(f) == Some(IseqKind::Method)));
                if keep { out.push(RawFrame { file: caller.file, pos: caller.pos, at: caller.at, kind: if c_like { FK_CFUNC } else { f.kind }, ..*f }); }
            }
        }
        i = j;
    }
    std::borrow::Cow::Owned(out)
}

pub fn backtrace_lines(c: &Ctx, skip: usize) -> Vec<String> { format_frames(c, &capture_frames(c), skip) }
pub fn backtrace_lines_n(c: &Ctx, skip: usize, n: Option<usize>) -> Option<Vec<String>> {
    backtrace_locs_n(c, skip, n).map(|v| v.iter().map(|l| l.to_string()).collect())
}
/// backtrace_lines_n as its parts (with each line's prism node id).
pub fn backtrace_locs_n(c: &Ctx, skip: usize, n: Option<usize>) -> Option<Vec<BtLine>> {
    if n == Some(0) { return Some(vec![]); }   // CRuby: [] before the range is checked
    format_frames_n(c, &capture_frames(c), skip, n.unwrap_or(usize::MAX), false)
}
/// backtrace_locs_n for warn's uplevel (internal eval frames skipped).
pub fn backtrace_locs_uplevel(c: &Ctx, skip: usize) -> Option<Vec<BtLine>> {
    format_frames_n(c, &capture_frames(c), skip, 1, true)
}

// ---- calls -----------------------------------------------------------------------------------

pub const CF_FCALL: u32 = 1;
pub const CF_VCALL: u32 = 2;
pub const CF_KW: u32 = 4;          // last arg is a keyword Hash
pub const CF_SAFE: u32 = 8;
pub const CF_SUPER: u32 = 16;
pub const CF_KW_SPLAT: u32 = 32;   // keywords came from **h (an empty hash passes nothing)
pub const CF_PUBLIC_SEND: u32 = 128; // public_send: protected is not callable even from a kind_of? self (64: compile.rs CF_ATTR)

#[inline(always)]
pub fn stack_check(c: &mut Ctx, need: usize) -> Result<(), Esc> {
    let probe = 0u8;
    let addr = &probe as *const u8 as usize;
    if !c.has_room(need) || addr < c.native_limit {
        return Err(raise_stack_overflow(c));
    }
    Ok(())
}

#[cold]
#[inline(never)]
pub fn raise_stack_overflow(c: &mut Ctx) -> Esc {
    // stage() failed, so no park (its stage would fail again): the message and the exception in slots of the
    // room kept for frames.  A park with its own bound there changed node_call's codegen (fib --plain +0.6 %)
    let m = c.sp_mark();
    let Some(st) = crate::stack::stage_low(c, 2) else { return raise_stack_overflow_unrooted(c) };
    st[0].set(c.str_new(b"stack level too deep"));
    st[1].set(new_object(c, vm().c_system_stack_error.get()));
    ivar_set_raw(c, st[1].get(), s::mesg, st[0].get());
    let bt = c.ary_new();
    ivar_set_raw(c, st[1].get(), s::bt, bt);
    let e = st[1].get();
    if c.errinfo != NIL && c.errinfo != e { implicit_cause(c, e); }
    if vm().raise_hooks.get() { raise_hooks(c, st[1].get()); }
    c.esc = EscKind::Raise;
    c.esc_val = st[1].get();
    c.sp_reset(m);
    Esc
}
// not even 2 slots left: the message and the backtrace Array wait in the context's esc_tag_v / esc_val (roots the
// collector visits; nothing is pending while a raise is being made) until the exception holds them
#[cold]
fn raise_stack_overflow_unrooted(c: &mut Ctx) -> Esc {
    c.esc_tag_v = c.str_new(b"stack level too deep");
    c.esc_val = c.ary_new();
    let e = new_object(c, vm().c_system_stack_error.get());
    ivar_set_raw(c, e, s::mesg, c.esc_tag_v);
    ivar_set_raw(c, e, s::bt, c.esc_val);
    c.esc_tag_v = NIL;
    c.esc = EscKind::Raise;
    c.esc_val = e;
    Esc
}

/// Call a method from Rust.  args are copied into the VM stack.
#[inline(always)]
pub fn funcall(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: impl BlkArg) -> RV { funcall_raw(c, recv, mid, args, blk.ptr()) }
pub fn funcall_raw(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: *const Block) -> RV {
    funcall_flags(c, recv, mid, args, blk, CF_FCALL)
}

#[inline(always)]
pub fn funcall_flags(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: impl BlkArg, flags: u32) -> RV { funcall_flags_raw(c, recv, mid, args, blk.ptr(), flags) }
pub fn funcall_flags_raw(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: *const Block, flags: u32) -> RV {
    stack_check(c, args.len() + 2)?;   // native depth too: cfunc -> funcall recursion uses little VM stack
    let base = stage(c, 2 + args.len())?;
    base[0].set(recv);
    base[1].set(NIL);
    put(base, 2, args);
    let klass = class_of(recv);
    let me = lookup_method(c, klass, mid);
    let r = if me.is_null() {
        method_missing(c, recv, mid, base, args.len() as u32, blk, flags)
    } else {
        unsafe {
            if (*me).visi.get() != VISI_PUBLIC && flags & CF_FCALL == 0 {
                visibility_error(c, me, mid, recv, base, args.len() as u32, blk, flags)
            } else {
                invoke(c, me, recv, base, args.len() as u32, blk, flags)
            }
        }
    };
    c.set_sp(base, 0);
    r
}

/// send / public_send from a scope with refinements: a refined method is called directly.
#[inline(always)]
pub fn funcall_refined(c: &mut Ctx, cref: *const Cref, recv: Value, mid: Sym, args: &[Value], blk: impl BlkArg, flags: u32) -> Option<RV> { funcall_refined_raw(c, cref, recv, mid, args, blk.ptr(), flags) }
pub fn funcall_refined_raw(c: &mut Ctx, cref: *const Cref, recv: Value, mid: Sym, args: &[Value], blk: *const Block, flags: u32) -> Option<RV> {
    // null: the current frame's scope (a cfunc frame carries its caller's cref)
    let cref = if cref.is_null() { unsafe { (*c.frame).cref() } } else { cref };
    let me = lookup_method_refined(c, cref, class_of(recv), mid);
    if me.is_null() || !c.class(unsafe { (*me).owner.get() }).refined { return None; }
    if unsafe { (*me).visi.get() } != VISI_PUBLIC && flags & CF_FCALL == 0 { return None; }
    let base = match stage(c, 2 + args.len()) { Ok(b) => b, Err(e) => return Some(Err(e)) };
    base[0].set(recv);
    base[1].set(NIL);
    put(base, 2, args);
    let r = invoke(c, me, recv, base, args.len() as u32, blk, flags);
    c.set_sp(base, 0);
    Some(r)
}

/// Public call from Rust (respects visibility).
#[inline(always)]
pub fn funcall_public(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: impl BlkArg) -> RV { funcall_public_raw(c, recv, mid, args, blk.ptr()) }
pub fn funcall_public_raw(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: *const Block) -> RV {
    funcall_flags(c, recv, mid, args, blk, 0)
}

#[inline(always)]
pub fn funcall_kw(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: impl BlkArg, kw: bool) -> RV { funcall_kw_raw(c, recv, mid, args, blk.ptr(), kw) }
pub fn funcall_kw_raw(c: &mut Ctx, recv: Value, mid: Sym, args: &[Value], blk: *const Block, kw: bool) -> RV {
    funcall_flags(c, recv, mid, args, blk, CF_FCALL | if kw { CF_KW } else { 0 })
}

/// Call on a staged frame: base[0] = recv, base[2..2+argc] = args; sp is above them.
#[inline(always)]
pub fn call_cached(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    let recv = base[0].get();
    let klass = class_of(recv);
    let hit = cc.klass.get() == klass.raw() && cc.serial.get() == method_serial();
    #[cfg(feature = "nodeprof")] if hit && cc.cfunc.is_some() { crate::nodeprof::hit_cfunc(c, klass, mid, argc); }
    if hit {
        if let Some(r) = cc_fast(c, cc, recv, base, argc, blk, flags) { return r; }
    }
    call_slow(c, cc, mid, base, argc, blk, flags, hit)
}

/// The inline fast paths of a cache entry that matches recv (see fill_cc); None: use invoke.
#[inline(always)]
fn cc_fast(c: &mut Ctx, cc: &CallCache, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> Option<RV> {
    // fast_argc matches only when cc.fast is a method entry node
    if argc == cc.fast_argc.get() && flags & CF_KW == 0 {
        #[cfg(feature = "nodeprof")] crate::nodeprof::hit("site: entry");
        c.call_me = cc.me.get() as *const MethodEntry; c.call_blk = blk;
        let r = run_entry(c, cc.fast.get() as NodePtr, base, argc);
        c.set_sp(base, 0);
        return Some(r);
    }
    if cc.fast.get() != 0 && flags & CF_KW == 0 {
        match cc.fast.get() & 3 {
            // tag 0 is also a method entry called with the wrong argc (fast_argc set): not ours
            0 if cc.fast_argc.get() == u32::MAX => {
                let ni = unsafe { &*(cc.fast.get() as *const NewInfo) };
                if argc == ni.init_argc {
                    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("site: new");
                    // the caller's stack Block is on no frame until initialize's (feature precise: held for the collection)
                    let o = if crate::gc::PRECISE && !blk.is_null() { new_object_held(c, ni.klass, blk) } else { new_object(c, ni.klass) };
                    base[0].set(o);   // self of initialize: keeps o alive and gives it back
                    c.call_me = ni.init_me; c.call_blk = blk;
                    let r = run_entry(c, ni.init_entry, base, argc);
                    c.set_sp(base, 0);
                    return Some(match r { Ok(_) => Ok(base[0].get()), Err(e) => Err(e) });
                }
            }
            1 if argc == 0 => {
                // attr_reader on an Object whose class assigned the ivar index
                // (is_heap first: the accessors' own check would add a panic path to every call site)
                if let Some(ivs) = if recv.is_heap() { c.obj_ivars(recv) } else { None } {
                    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("site: attr_reader");
                    let v = ivs.get(cc.fast.get() >> 2).unwrap_or(UNDEF);
                    c.set_sp(base, 0);
                    return Some(Ok(if v == UNDEF { NIL } else { v }));
                }
            }
            2 if argc == 1 => {
                if recv.is_heap() && obj_flags(recv) & FL_FROZEN == 0 {
                    if let Some(ivs) = c.obj_ivars_mut(recv) {
                        let i = cc.fast.get() >> 2;
                        let v = base[2].get();
                        #[cfg(feature = "nodeprof")] crate::nodeprof::hit("site: attr_writer");
                        if ivs.set(i, v) { c.set_sp(base, 0); return Some(Ok(v)); }
                    }
                }
            }
            3 if argc == 1 => {
                // BasicObject#== / equal?: identity
                let r = Value::bool(recv == base[2].get());
                c.set_sp(base, 0);
                return Some(Ok(r));
            }
            _ => {}
        }
    }
    if let (Some(f), true) = (cc.cfunc.get(), flags & CF_KW == 0 && (cc.arity.get() < 0 || cc.arity.get() == argc as i32)) {
        if cc.bi.get() == BI_SEND && argc >= 1 {
            if let Some(r) = send_fast(c, recv, base, argc, blk) { return Some(r); }
        }
        #[cfg(feature = "nodeprof")] crate::nodeprof::hit(if blk.is_null() { "site: cfunc" } else { "site: cfunc +blk" });
        let pf = c.frame;
        let mut fr = Frame::cfunc(pf, cc.me.get() as *const MethodEntry, blk);
        c.frame = &mut fr;
        let r = f(c, &base[0], &base[2..2 + argc as usize], vm_blk(blk));
        c.frame = pf;
        c.set_sp(base, 0);
        return Some(r);
    }
    None
}

// What a call site's cache held when its code was baked: only that case is inline in the baked
// code (every case inline at every site made it too large for the instruction cache).
pub const SITE_INTERP: u32 = 0;   // not baked: call_cached, all cases
pub const SITE_ENTRY: u32 = 1;
pub const SITE_ATTR_R: u32 = 2;
pub const SITE_ATTR_W: u32 = 3;
pub const SITE_CFUNC: u32 = 4;
pub const SITE_NEW: u32 = 6;      // Klass.new with a plain initialize (NewInfo)
pub const SITE_OTHER: u32 = 5;    // never run, Klass.new, keywords, ...: out of line
pub const SITE_SEND: u32 = 7;     // Kernel#send / __send__ (send_fast)

pub const SITE_IMM: u32 = 16;      // flag: the cached receiver class is an immediate's (Integer, Symbol, nil, ...)

pub fn site_kind(cc: &CallCache, argc: usize, flags: u32) -> u32 {
    if flags & CF_KW != 0 || cc.klass.get() == 0 { return SITE_OTHER; }
    let v = vm();
    let imm = [v.c_integer.get(), v.c_float.get(), v.c_symbol.get(), v.c_nil.get(), v.c_true.get(), v.c_false.get()].iter().any(|k| k.raw() == cc.klass.get());
    let k = if cc.fast_argc.get() as usize == argc { SITE_ENTRY }
        else if cc.fast.get() != 0 { match cc.fast.get() & 3 { 1 if argc == 0 => SITE_ATTR_R, 2 if argc == 1 => SITE_ATTR_W,
            0 if cc.fast_argc.get() == u32::MAX => SITE_NEW, _ => return SITE_OTHER } }
        else if cc.cfunc.get().is_some() {
            let special = cc.bi.get() == BI_SEND && argc >= 1;
            if special { SITE_SEND } else { SITE_CFUNC }
        } else { return SITE_OTHER };
    k | if imm { SITE_IMM } else { 0 }
}

#[inline(never)]
pub fn call_cached_out(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    call_cached(c, cc, mid, base, argc, blk, flags)
}

#[inline(never)]
fn class_of_imm(v: Value) -> u64 { class_of(v).raw() }

/// Does the site's cache hold recv's class?  `kind` (baked) says which receivers the site saw,
/// so only that test is in the baked code.
#[inline(always)]
pub fn site_hit(cc: &CallCache, recv: Value, kind: u32) -> bool { klass_hit(cc.klass.get(), cc, recv, kind) }

/// site_hit for the callee compiled into the site: spec_klass also says the entry is that callee.
#[inline(always)]
pub fn spec_hit(cc: &CallCache, recv: Value, kind: u32) -> bool { klass_hit(cc.spec_klass.get(), cc, recv, kind) }

/// A call site whose compiled-in callee (entry hash h) was not hit: the call out of line (which
/// refills the cache), then spec_klass from what the cache holds now.
#[inline(never)]
pub fn call_spec_out(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32, h: u64) -> RV {
    let r = call_cached(c, cc, mid, base, argc, blk, flags);
    cc.spec_klass.set(if cc.fast_hash.get() == h && cc.fast_argc.get() == argc { cc.klass.get() } else { 0 });
    r
}

#[inline(always)]
fn klass_hit(ck: u64, cc: &CallCache, recv: Value, kind: u32) -> bool {
    if kind & 15 == SITE_OTHER { return false; }
    // Integer and Float receivers inline (n.even?, x.to_i ...; a Float may also be a heap object)
    let k = if kind & SITE_IMM != 0 {
        if recv.is_fixnum() { vm().c_integer.get().raw() } else if recv.is_flonum() { vm().c_float.get().raw() }
        else if recv.is_heap() { obj_klass(recv).raw() } else { class_of_imm(recv) }
    }
            else { if !recv.is_heap() { return false; } obj_klass(recv).raw() };
    ck == k && cc.serial.get() == method_serial()
}

/// The one fast path of a site whose cache matched (site_hit); None: go out of line.
#[inline(always)]
pub fn site_fast(c: &mut Ctx, cc: &CallCache, recv: Value, base: Stk, argc: u32, blk: *const Block, kind: u32) -> Option<RV> {
    match kind & 15 {
        SITE_ENTRY => if argc == cc.fast_argc.get() {
            c.call_me = cc.me.get() as *const MethodEntry; c.call_blk = blk;
            if let Err(e) = native_check(c) { return Some(Err(e)); }
            // the site just staged: sp is where the entry expects it (no at_entry)
            let r = run_body(c, cc.fast.get() as NodePtr, base);
            c.set_sp(base, 0);
            return Some(r);
        }
        SITE_NEW => if cc.fast.get() & 3 == 0 && cc.fast_argc.get() == u32::MAX {
            let ni = unsafe { &*(cc.fast.get() as *const NewInfo) };
            if argc == ni.init_argc {
                let o = new_object(c, ni.klass);
                base[0].set(o);   // self of initialize: keeps o alive and gives it back
                c.call_me = ni.init_me; c.call_blk = blk;
                let r = run_entry(c, ni.init_entry, base, argc);
                c.set_sp(base, 0);
                return Some(match r { Ok(_) => Ok(base[0].get()), Err(e) => Err(e) });
            }
        }
        SITE_SEND => if cc.bi.get() == BI_SEND {
            return send_fast(c, recv, base, argc, blk);
        }
        SITE_ATTR_R => if cc.fast.get() & 3 == 1 {
            if let Some(ivs) = if recv.is_heap() { c.obj_ivars(recv) } else { None } {
                let v = ivs.get(cc.fast.get() >> 2).unwrap_or(UNDEF);
                c.set_sp(base, 0);
                return Some(Ok(if v == UNDEF { NIL } else { v }));
            }
        }
        SITE_ATTR_W => if cc.fast.get() & 3 == 2 {
            if recv.is_heap() && obj_flags(recv) & FL_FROZEN == 0 {

                if let Some(ivs) = c.obj_ivars_mut(recv) {
                    let v = base[2].get();
                    if ivs.set(cc.fast.get() >> 2, v) { c.set_sp(base, 0); return Some(Ok(v)); }
                }
            }
        }
        _ => if let (0, Some(f), true) = (cc.fast.get(), cc.cfunc.get(), cc.arity.get() < 0 || cc.arity.get() == argc as i32) {
            let pf = c.frame;
            let mut fr = Frame::cfunc(pf, cc.me.get() as *const MethodEntry, blk);
            c.frame = &mut fr;
            let r = f(c, &base[0], &base[2..2 + argc as usize], vm_blk(blk));
            c.frame = pf;
            c.set_sp(base, 0);
            return Some(r);
        }
    }
    None
}

use crate::inline_builtin::BI_SEND;

/// `recv.send(:name, args...)` at a site whose cache holds the builtin send (cc.bi): the call of
/// `name` itself on the staged frame, the name taken out; no frame for send.  None: the builtin.
#[inline(never)]
pub fn send_fast(c: &mut Ctx, recv: Value, base: Stk, argc: u32, blk: *const Block) -> Option<RV> {
    if argc == 0 { return None; }
    let a0 = base[2].get();
    // String names, refinements, method_missing: the builtin
    if !a0.is_sym() || c.refinements_on() { return None; }
    let w = send_way(c, class_of(recv), a0)?;
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("site: send");
    let n = argc as usize - 1;
    for i in 0..n { base[2 + i].set(base[3 + i].get()); }
    c.set_sp(base, 2 + n);
    let r = if w.argc == n as u32 {
        c.call_me = w.me; c.call_blk = blk;
        match native_check(c) { Ok(()) => run_body(c, w.entry, base), Err(e) => Err(e) }
    } else { invoke_impl(c, w.me, recv, base, n as u32, blk, CF_FCALL) };
    c.set_sp(base, 0);
    Some(r)
}

/// node_send_sym: the receiver class whose #send (or #__send__) was Kernel's, at a method serial.
#[derive(Default)]
pub struct SendGuard { klass: Cell<u64>, serial: Cell<u64> }

/// Is recv's `smid` (send / __send__) the builtin?  Refinements in scope: no (the call of send decides).
#[inline(always)]
pub fn send_guard(c: &Ctx, g: &SendGuard, recv: Value, smid: Sym) -> bool {
    let k = class_of(recv);
    if g.klass.get() == k.raw() && g.serial.get() == method_serial() && !c.refinements_on() { return true; }
    send_guard_fill(c, g, k, smid)
}

#[inline(never)]
fn send_guard_fill(c: &Ctx, g: &SendGuard, k: Value, smid: Sym) -> bool {
    if c.refinements_on() { return false; }
    let ok = crate::inline_builtin::cache_key(c, lookup_method(c, k, smid), k) == BI_SEND;
    if ok { g.klass.set(k.raw()); g.serial.set(method_serial()); }
    ok
}

/// (class, name) -> method of send_fast, direct-mapped; valid while the method serial is unchanged.
#[derive(Clone, Copy)]
pub struct SendWay { klass: u64, mid: u64, serial: u64, me: *const MethodEntry, entry: NodePtr, argc: u32 }
pub const SEND_WAYS: usize = 256;
pub fn send_cache_new() -> Box<[Cell<SendWay>; SEND_WAYS]> {
    Box::new(std::array::from_fn(|_| Cell::new(SendWay { klass: 0, mid: 0, serial: 0, me: std::ptr::null(), entry: std::ptr::null_mut(), argc: u32::MAX })))
}

/// The way for klass (a receiver's class, raw) and the Symbol mid; None: no such method.
#[inline(always)]
fn send_way(c: &Ctx, k: Value, mid: Value) -> Option<SendWay> {
    let klass = k.raw();
    let i = (klass.wrapping_add(mid.raw()).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 56) as usize % SEND_WAYS;
    let serial = method_serial();
    let w = vm().send_cache[i].get();
    if w.klass == klass && w.mid == mid.raw() && w.serial == serial { return Some(w); }
    send_fill(c, i, k, mid, serial)
}

#[inline(never)]
fn send_fill(c: &Ctx, i: usize, k: Value, mid: Value, serial: u64) -> Option<SendWay> {
    let m = c.method_entry(k, mid.as_sym())?;
    // an entry the staged frame can run directly: only required parameters (argc = their count)
    let (entry, argc) = match m.kind {
        MKind::Iseq(is) => match c.iseq_ref(is) { Some(is) if !is.entry.is_null() => (is.entry, is.params.lead.len() as u32), _ => (std::ptr::null_mut(), u32::MAX) },
        _ => (std::ptr::null_mut(), u32::MAX),
    };
    let w = SendWay { klass: k.raw(), mid: mid.raw(), serial, me: m, entry, argc };
    vm().send_cache[i].set(w);
    Some(w)
}

/// cc.fast of a `Klass.new` site (tag 0 with no fast_argc): allocate, then run initialize's entry.
pub struct NewInfo { pub klass: Value, pub init_me: *const MethodEntry, pub init_entry: NodePtr, pub init_argc: u32 }

const POLY_WAYS: usize = 4;

/// The rest of call_cached: a hit without an inline fast path, or a miss.  A site that misses
/// with a filled cache is polymorphic: its other classes go to a small table behind the cache.
#[inline(never)]
pub fn call_slow(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32, hit: bool) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit(if hit { "site: slow (cache hit, no fast path)" } else { "site: slow (miss)" });
    let recv = base[0].get();
    let me = if hit { cc.me.get() as *const MethodEntry } else {
        let klass = class_of(recv);
        let serial = method_serial();
        let e: &CallCache = if cc.klass.get() == 0 || cc.serial.get() != serial {
            // a call is a check point: the interrupt bit made the compare miss
            if (serial as i64) < 0 { return call_polled(c, cc, mid, base, argc, blk, flags); }
            if let Some(t) = cc.poly.get() { for w in t.iter() { w.klass.set(0); } }
            let me = lookup_site(c, klass, mid);
            fill_cc(c, cc, recv, klass, me, serial, flags);
            cc
        } else {
            let t = cc.poly.get_or_init(Default::default);
            match t.iter().position(|w| w.klass.get() == klass.raw() && w.serial.get() == serial) {
                Some(i) => &t[i],
                None => {
                    let i = cc.poly_next.get() as usize % POLY_WAYS;
                    cc.poly_next.set(cc.poly_next.get().wrapping_add(1));
                    let me = lookup_site(c, klass, mid);
                    fill_cc(c, &t[i], recv, klass, me, serial, flags);
                    &t[i]
                }
            }
        };
        if let Some(r) = cc_fast(c, e, recv, base, argc, blk, flags) { return r; }
        e.me.get() as *const MethodEntry
    };
    if me.is_null() {
        let r = method_missing(c, recv, mid, base, argc, blk, flags);
        c.set_sp(base, 0);
        return r;
    }
    unsafe {
        if (*me).visi.get() != VISI_PUBLIC && flags & CF_FCALL == 0 {
            let r = visibility_error(c, me, mid, recv, base, argc, blk, flags);
            c.set_sp(base, 0);
            return r;
        }
    }
    let r = invoke_impl(c, me, recv, base, argc, blk, flags);
    c.set_sp(base, 0);
    r
}

/// call_slow saw the interrupt bit: poll, then the call again (its cache is still valid).
#[cold]
#[inline(never)]
fn call_polled(c: &mut Ctx, cc: &CallCache, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    // the call's Block is on no frame yet, and a finalizer run by the poll collects (docs/gc_moving.md 12.4)
    if let Err(e) = with_block_held(c, blk, |c| crate::builtins::thread::poll(c)) { c.set_sp(base, 0); return Err(e); }
    call_cached(c, cc, mid, base, argc, blk, flags)
}

/// Method lookup for a call site: refinements active in the frame's cref come first.
#[inline(always)]
fn lookup_site(c: &Ctx, klass: Value, mid: Sym) -> *const MethodEntry {
    if refinements_on() { lookup_method_refined(c, unsafe { (*c.frame).cref() }, klass, mid) } else { lookup_method(c, klass, mid) }
}

/// Method entry for recv.mid through the call cache (null: not found).
#[inline(always)]
pub fn lookup_cc(c: &mut Ctx, cc: &CallCache, recv: Value, mid: Sym, flags: u32) -> *const MethodEntry {
    let klass = class_of(recv);
    let serial = method_serial();
    if cc.klass.get() == klass.raw() && cc.serial.get() == serial { return cc.me.get() as *const MethodEntry; }
    let me = lookup_site(c, klass, mid);
    fill_cc(c, cc, recv, klass, me, serial, flags);
    me
}

/// CallCache.fast_argc of a keyword site whose cache holds the callee's kentry (| the staged count).
pub const KW_DENSE: u32 = 1 << 30;

/// A keyword site passing `names` after npos positionals: if they are the callee's keywords in
/// declared order, put its kentry in the cache (checked once per fill).
#[inline(never)]
pub fn kw_dense_fill(cc: &CallCache, me: *const MethodEntry, npos: usize, names: &[Sym], flags: u32) {
    let m = unsafe { &*me };
    if m.visi.get() != VISI_PUBLIC && flags & CF_FCALL == 0 { return; }
    let MKind::Iseq(is) = m.kind else { return };
    let is = unsafe { &*is };
    if is.kentry.is_null() || is.params.lead.len() != npos || is.params.kw.len() != names.len()
        || !is.params.kw.iter().zip(names).all(|(k, n)| k.name == *n) { return; }
    cc.spec_klass.set(0);
    cc.fast.set(is.kentry as usize);
    cc.fast_argc.set(KW_DENSE | (npos + names.len()) as u32);
    cc.fast_hash.set(crate::node::hash_node(is.kentry));
}

/// Can the staged literal keywords go straight into the callee's slots?
pub fn kw_direct_ok(me: *const MethodEntry, npos: usize, names: &[Sym], flags: u32) -> bool {
    let m = unsafe { &*me };
    if m.visi.get() != VISI_PUBLIC && flags & CF_FCALL == 0 { return false; }
    let MKind::Iseq(is) = m.kind else { return false };
    let is = unsafe { &*is };
    let p = &is.params;
    if !p.opt.is_empty() || p.rest.is_some() || !p.post.is_empty() || p.kwrest.is_some() || p.block.is_some()
        || !p.destructure.is_empty() || p.no_kw || p.kw.is_empty() || is.env_size != 0 || p.lead.len() != npos { return false; }
    if !p.lead.iter().enumerate().all(|(i, &s)| s == 2 + i as u32) { return false; }
    names.iter().all(|n| p.kw.iter().any(|k| k.name == *n))
}

pub fn invoke_iseq_kw(c: &mut Ctx, me: *const MethodEntry, is: &'static Iseq, recv: Value, base: Stk, npos: usize, names: &[Sym], blk: *const Block) -> RV {
    let n = is.nlocals as usize;
    stack_check(c, n + 16)?;
    if !is.kentry.is_null() { is.body_used.set(true); }
    let mut vals = [NIL; 16];
    for j in 0..names.len() { vals[j] = base[2 + npos + j].get(); }
    let id = c.next_serial();
    let mut fr = FrameFull {
        h: Frame { prev: c.frame, fp: head(base), me, blk, id, pos: Pos::info(&is.info.line), kind: FK_METHOD, visi: VISI_PUBLIC, lite: false, pad: std::cell::Cell::new(0) },
        cref: unsafe { (*me).cref }, iseq: is, self_blk: std::ptr::null(), defined_class: NIL,
    };
    base[0].set(recv);
    base[1].set(NIL);
    nil_fill(base, 2 + npos, n);
    c.set_sp(base, n);
    c.frame = &mut fr.h;
    let mut missing: Vec<Sym> = vec![];
    for kp in is.params.kw.iter() {
        match names.iter().position(|x| *x == kp.name) {
            Some(j) => { base[kp.slot as usize].set(vals[j]); },
            None => if kp.required { missing.push(kp.name); },
        }
    }
    let r = if !missing.is_empty() {
        let ms: Vec<String> = missing.iter().map(|m| format!(":{}", crate::symbol::sym_str(*m))).collect();
        arg_err(c, format!("missing keyword{}: {}", if missing.len() > 1 { "s" } else { "" }, ms.join(", ")))
    } else {
        let mut r = Ok(NIL);
        // static (literal) defaults first, as CRuby
        for kp in is.params.kw.iter().filter(|k| k.static_default).chain(is.params.kw.iter().filter(|k| !k.static_default)) {
            if !names.contains(&kp.name) { if let Some(d) = kp.default { if let Err(e) = run_body(c, d, base) { r = Err(e); break; } } }
        }
        match r { Ok(_) => run_body(c, is.body, base), e => e }
    };
    c.frame = fr.prev;
    match r {
        Ok(v) => Ok(v),
        Err(e) => {
            if c.esc == EscKind::Return && c.esc_tag == id { c.esc = EscKind::None; Ok(c.esc_val) } else { Err(e) }
        }
    }
}

#[inline(never)]
fn fill_cc(c: &mut Ctx, cc: &CallCache, recv: Value, klass: Value, me: *const MethodEntry, serial: u64, flags: u32) {
    cc.klass.set(klass.raw()); cc.serial.set(serial); cc.me.set(me as usize); cc.fast.set(0); cc.fast_argc.set(u32::MAX); cc.fast_hash.set(0); cc.cfunc.set(None); cc.bi.set(0);
    // a callee this fill runs may re-enter the site before call_spec_out sets it again
    cc.spec_klass.set(0);
    // calls traced: the entry never hits (baked fast paths trust what a hit implies, e.g. a NewInfo),
    // so every call goes out of line to invoke (tracepoint::invoke_traced)
    if trace_mask() & EV_CALLS != 0 { cc.serial.set(0); return; }
    if me.is_null() { return; }
    let m = unsafe { &*me };
    if m.visi.get() != VISI_PUBLIC && flags & CF_FCALL == 0 { return; }
    match m.kind {
        MKind::Iseq(is) => {
            let is = unsafe { &*is };
            let e = is.plain_entry();
            if !e.is_null() { cc.fast.set(e as usize); cc.fast_argc.set(is.params.lead.len() as u32); cc.fast_hash.set(crate::node::hash_node(e)); }
        }
        MKind::Cfunc(..) if me == vm().ids.bo_eq.get() => { cc.fast.set(3); }
        MKind::Cfunc(f, arity) if me == vm().ids.c_new.get() => {
            cc.cfunc.set(Some(f)); cc.arity.set(arity);
            // Class#new of a plain-object class whose initialize has a method entry
            let cd = c.class(recv);
            if cd.alloc == AllocKind::Object && !cd.is_singleton && !cd.is_module {
                let im = lookup_method(c, recv, s::initialize);
                if let Some(MKind::Iseq(is)) = (!im.is_null()).then(|| unsafe { (*im).kind }) {
                    let is = unsafe { &*is };
                    if !is.plain_entry().is_null() {
                        let ni = Box::new(NewInfo { klass: recv, init_me: im, init_entry: is.plain_entry(), init_argc: is.params.lead.len() as u32 });
                        cc.fast.set(Box::into_raw(ni) as usize);
                    }
                }
            }
        }
        MKind::Cfunc(f, arity) => {
            // Enumerable's entry on a plain Array / Hash: the body its cfunc would call (enum_native::direct_body)
            // and Kernel#hash on an Integer: Integer's hash (what obj_hash would call)
            let (f, arity) = if me == c.vm().ids.kernel_hash.get() && klass == c.vm().c_integer.get() { (crate::builtins::numeric_methods::int_hash as CFunc, 0) }
                else { crate::builtins::enum_native::direct_body(c, me, klass).unwrap_or((f, arity)) };
            cc.cfunc.set(Some(f)); cc.arity.set(arity); cc.bi.set(crate::inline_builtin::cache_key(c, me, klass));
        }
        MKind::AttrReader(name) | MKind::AttrWriter(name) => {
            let cd = c.class(klass);
            if !cd.is_singleton && cd.alloc == AllocKind::Object {
                let i = ivar_index_for(c, klass, name) as usize;
                cc.fast.set((i << 2) | if matches!(m.kind, MKind::AttrReader(_)) { 1 } else { 2 });
            }
        }
        _ => {}
    }
}

/// The method entry node a call site's cache holds, as the callee to compile into the site (null: none).
pub fn spec_callee(cc: &CallCache, argc: usize, flags: u32) -> NodePtr {
    if cc.fast_argc.get() as usize != argc || flags & CF_KW != 0 { return std::ptr::null_mut(); }
    // only small callees: the site inlines them (size by the length of the dump)
    let mut d = String::new();
    crate::node::dump_node(&mut d, cc.fast.get() as NodePtr);
    if d.len() <= 600 { cc.fast.get() as NodePtr } else { std::ptr::null_mut() }
}

/// spec_callee without the size limit: a recursive site calls its callee, it does not compile it in.
pub fn spec_callee_rec(cc: &CallCache, argc: usize, flags: u32) -> NodePtr {
    if cc.fast_argc.get() as usize != argc || flags & CF_KW != 0 { std::ptr::null_mut() } else { cc.fast.get() as NodePtr }
}

/// site_kind of a literal keyword site: SITE_ENTRY when its cache holds a kentry it can compile in.
pub fn site_kind_kw(cc: &CallCache, argc: usize, ci: &crate::compile::CallInfo) -> u32 {
    if cc.klass.get() == 0 || ci.blk.is_some() || cc.fast_argc.get() != KW_DENSE | argc as u32 { return SITE_OTHER; }
    let v = vm();
    let imm = [v.c_integer.get(), v.c_float.get(), v.c_symbol.get(), v.c_nil.get(), v.c_true.get(), v.c_false.get()].iter().any(|k| k.raw() == cc.klass.get());
    SITE_ENTRY | if imm { SITE_IMM } else { 0 }
}

/// spec_callee of a literal keyword site: the kentry its cache holds.
pub fn spec_callee_kw(cc: &CallCache, argc: usize, ci: &crate::compile::CallInfo) -> NodePtr {
    if site_kind_kw(cc, argc, ci) == SITE_OTHER { return std::ptr::null_mut(); }
    let mut d = String::new();
    crate::node::dump_node(&mut d, cc.fast.get() as NodePtr);
    if d.len() <= 600 { cc.fast.get() as NodePtr } else { std::ptr::null_mut() }
}

/// spec_callee_kw without the size limit (recursion).
pub fn spec_callee_kw_rec(cc: &CallCache, argc: usize, ci: &crate::compile::CallInfo) -> NodePtr {
    if site_kind_kw(cc, argc, ci) == SITE_OTHER { std::ptr::null_mut() } else { cc.fast.get() as NodePtr }
}

/// The block entry a yield site has always run, as the callee to compile into it (null: none).
/// Only where block_fast would take it with argc arguments; lambda-ness is tested at run time.
pub fn spec_block(yc: &YieldCache, argc: usize) -> NodePtr {
    if yc.seen.get() <= 1 { return std::ptr::null_mut(); }
    let is = unsafe { &*(yc.seen.get() as *const Iseq) };
    if is.bentry.is_null() || is.kind == IseqKind::Lambda || (argc == 1 && is.params.lead.len() >= 2) { return std::ptr::null_mut(); }
    let mut d = String::new();
    crate::node::dump_node(&mut d, is.bentry);
    if d.len() <= 600 { is.bentry } else { std::ptr::null_mut() }
}
/// 1 + the lead parameter count of spec_block's block (0: none).
pub fn spec_block_np(yc: &YieldCache, argc: usize) -> u32 {
    if spec_block(yc, argc).is_null() { 0 } else { 1 + unsafe { (*(yc.seen.get() as *const Iseq)).params.lead.len() as u32 } }
}

/// The heap Env of a frame whose variables are captured by blocks; params copied in.
#[inline(never)]
pub fn make_env(c: &mut Ctx, is: &Iseq, base: Stk, parent: Value) {
    let env = c.alloc_with(vm().c_env.get(), move || Body::Env(crate::envvals::EnvVals::new(is.env_size as usize), parent));
    base[1].set(env);
    for &(sl, ei) in is.env_params.iter() { c.env_set(env, ei as u32, base[sl as usize].get()); }
}

/// Call of an Iseq method with only required, slot-contiguous params.
#[inline(always)]
pub fn invoke_iseq_simple(c: &mut Ctx, me: *const MethodEntry, is: &'static Iseq, recv: Value, base: Stk, argc: u32, blk: impl BlkArg) -> RV { invoke_iseq_simple_raw(c, me, is, recv, base, argc, blk.ptr()) }
#[inline(always)]
pub fn invoke_iseq_simple_raw(c: &mut Ctx, me: *const MethodEntry, is: &'static Iseq, recv: Value, base: Stk, argc: u32, blk: *const Block) -> RV {
    if is.plain_entry().is_null() { return invoke_iseq(c, me, is, recv, base, argc, blk, 0); }
    base[0].set(recv);
    c.call_me = me; c.call_blk = blk;
    run_entry(c, is.plain_entry(), base, argc)
}

#[cold]
#[inline(never)]
fn visibility_error(c: &mut Ctx, me: *const MethodEntry, mid: Sym, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    let me_r = unsafe { &*me };
    if me_r.visi.get() == VISI_PROTECTED && flags & CF_PUBLIC_SEND == 0 {
        let slf = c.self_val();
        let owner = me_r.owner.get();
        if is_kind_of(c, slf, owner) { return invoke(c, me, recv, base, argc, blk, flags); }
    }
    // private setters may be called with self as explicit receiver
    if me_r.visi.get() == VISI_PRIVATE && flags & CF_SUPER != 0 { return invoke(c, me, recv, base, argc, blk, flags); }
    // a user method_missing gets the call (vm_call_method's MISSING_PRIVATE / PROTECTED); its `super` reports the visibility
    let mm = lookup_method(c, class_of(recv), s::method_missing);
    if c.me_ref(mm).is_some_and(|m| m.owner.get() != vm().c_basic_object.get()) { return method_missing_why(c, recv, mid, base, argc, blk, flags, me_r.visi.get() | MM_VISI); }
    visibility_raise(c, me_r.visi.get(), mid, recv)
}
const MM_VISI: u8 = 0x80;
/// the call that reached method_missing was an fcall / vcall (NoMethodError#private_call? after `super`)
const MM_FCALL: u8 = 0x40;
thread_local! {
    /// Why method_missing was called (MM_VISI | visibility: MISSING_PRIVATE / PROTECTED), read by BasicObject#method_missing.
    static MM_REASON: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
#[cold]
pub fn visibility_raise(c: &mut Ctx, visi: u8, name: Sym, recv: Value) -> RV {
    let kind = if visi == VISI_PROTECTED { "protected" } else { "private" };
    // recv parked across nomethod_desc (it may run #inspect) and read again after it
    let (desc, recv) = crate::args::rooted(c, recv, |c, r| Ok((crate::builtins::kernel::nomethod_desc(c, r.get())?, r.get())))?;
    let msg = format!("{} method '{}' called for {}", kind, sym_str(name), desc);
    let e = make_name_error(c, vm().c_no_method_error.get(), &msg, Value::sym(name), recv)?;
    Err(raise_exc(c, e))
}
/// BasicObject#method_missing: the visibility of a private / protected call that reached it (rb_method_missing's last call status).
pub fn mm_reason_take() -> (Option<u8>, bool) { let r = MM_REASON.with(|m| m.replace(0)); ((r & MM_VISI != 0).then_some(r & 0x3f), r & MM_FCALL != 0) }

#[inline(always)]
pub fn method_missing(c: &mut Ctx, recv: Value, mid: Sym, base: Stk, argc: u32, blk: impl BlkArg, flags: u32) -> RV { method_missing_raw(c, recv, mid, base, argc, blk.ptr(), flags) }
#[inline(never)]
pub fn method_missing_raw(c: &mut Ctx, recv: Value, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    method_missing_why(c, recv, mid, base, argc, blk, flags, 0)
}
#[allow(clippy::too_many_arguments)]
fn method_missing_why(c: &mut Ctx, recv: Value, mid: Sym, base: Stk, argc: u32, blk: *const Block, flags: u32, why: u8) -> RV {
    let klass = class_of(recv);
    let mm = lookup_method(c, klass, s::method_missing);
    if !mm.is_null() && unsafe { (*mm).owner.get() } != vm().c_basic_object.get() {
        MM_REASON.with(|m| m.set(why | if flags & (CF_FCALL | CF_VCALL) != 0 { MM_FCALL } else { 0 }));
        // shift args up by one to insert the method name
        let argc = argc as usize;
        let new_base = stage(c, 3 + argc)?;
        new_base[0].set(recv); new_base[1].set(NIL); new_base[2].set(Value::sym(mid));
        for i in 0..argc { new_base[3 + i].set(base[2 + i].get()); }
        let r = invoke(c, mm, recv, new_base, argc as u32 + 1, blk, (flags & CF_KW) | CF_FCALL);
        MM_REASON.with(|m| m.set(0));
        c.set_sp(base, 0);
        return r;
    }
    no_method_error_slots(c, recv, mid, flags, &base[2..2 + argc as usize])
}

pub fn no_method_error(c: &mut Ctx, recv: Value, mid: Sym, flags: u32) -> RV { no_method_error_args(c, recv, mid, flags, &[]) }
/// `args`: the call's arguments (NoMethodError#args).
#[cold]
pub fn no_method_error_args(c: &mut Ctx, recv: Value, mid: Sym, flags: u32, args: &[Value]) -> RV {
    if args.is_empty() || flags & CF_VCALL != 0 { return no_method_error_ary(c, recv, mid, flags, NIL); }
    // the receiver in a slot while the Array is made
    c.park(1, |c, p| { p.set(0, recv); let a = c.ary_new_from(args); no_method_error_ary(c, p.get(0), mid, flags, a) })
}
/// `args`: the call's argument slots; copied into NoMethodError#args's Array before any other GC point.
#[cold]
fn no_method_error_slots(c: &mut Ctx, recv: Value, mid: Sym, flags: u32, args: &[crate::slots::Slot]) -> RV {
    if args.is_empty() || flags & CF_VCALL != 0 { return no_method_error_ary(c, recv, mid, flags, NIL); }
    c.park(1, |c, p| { p.set(0, recv); let v = crate::slots::to_vec(args); let a = c.ary_new_from(&v); no_method_error_ary(c, p.get(0), mid, flags, a) })
}
/// `args`: nil or the Array for NoMethodError#args.  recv and it are parked (the message runs Ruby code).
#[cold]
fn no_method_error_ary(c: &mut Ctx, recv: Value, mid: Sym, flags: u32, args: Value) -> RV {
    c.park(2, |c, p| {
        p.set(0, recv); p.set(1, args);
        let desc = crate::builtins::kernel::nomethod_desc(c, p.get(0))?;
        let (cls, msg) = if flags & CF_VCALL != 0 {
            (vm().c_name_error.get(), format!("undefined local variable or method '{}' for {}", sym_str(mid), desc))
        } else if flags & CF_SUPER != 0 {
            (vm().c_no_method_error.get(), format!("super: no superclass method '{}' for {}", sym_str(mid), desc))
        } else {
            (vm().c_no_method_error.get(), format!("undefined method '{}' for {}", sym_str(mid), desc))
        };
        let e = make_name_error(c, cls, &msg, Value::sym(mid), p.get(0))?;
        p.set(0, e);
        if flags & (CF_FCALL | CF_VCALL) != 0 { obj_set_flags(e, crate::object::FL_PRIVATE_CALL); }
        if p.get(1) != NIL { ivar_set_raw(c, p.get(0), crate::symbol::intern(b"args"), p.get(1)); }
        Err(raise_exc(c, p.get(0)))
    })
}

#[inline(always)]
pub fn invoke(c: &mut Ctx, me: *const MethodEntry, recv: Value, base: Stk, argc: u32, blk: impl BlkArg, flags: u32) -> RV { invoke_raw(c, me, recv, base, argc, blk.ptr(), flags) }
#[inline]
pub fn invoke_raw(c: &mut Ctx, me: *const MethodEntry, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    invoke_impl(c, me, recv, base, argc, blk, flags)
}

#[inline(always)]
fn invoke_impl(c: &mut Ctx, me: *const MethodEntry, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    if trace_mask() & EV_CALLS != 0 { return crate::builtins::tracepoint::invoke_traced(c, me, recv, base, argc, vm_blk(blk), flags); }
    invoke_untraced(c, me, recv, base, argc, blk, flags)
}

/// invoke without the call events (tracepoint::invoke_traced reports them around this).
#[inline(always)]
pub fn invoke_untraced(c: &mut Ctx, me: *const MethodEntry, recv: Value, base: Stk, argc: u32, blk: impl BlkArg, flags: u32) -> RV { invoke_untraced_raw(c, me, recv, base, argc, blk.ptr(), flags) }
#[inline(always)]
pub fn invoke_untraced_raw(c: &mut Ctx, me: *const MethodEntry, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    let mer = unsafe { &*me };
    match mer.kind {
        MKind::Iseq(is) => invoke_iseq(c, me, unsafe { &*is }, recv, base, argc, blk, flags),
        MKind::Cfunc(f, arity) => invoke_cfunc(c, me, f, arity, recv, base, argc, blk, flags),
        MKind::AttrReader(id) => {
            if argc != 0 { return argc_err(c, argc as usize, 0, 0); }
            crate::builtins::ractor::attr_get(c, recv, id)
        }
        MKind::AttrWriter(id) => {
            if argc != 1 { return argc_err(c, argc as usize, 1, 1); }
            let v = base[2].get();
            crate::builtins::ractor::attr_set(c, recv, id, v)
        }
        MKind::Bmethod => invoke_bmethod(c, me, mer.body.get(), recv, base, argc, blk, flags),
        MKind::Undef | MKind::ZSuper => no_method_error(c, recv, mer.name, flags),
    }
}

// out of line: inlined into invoke_untraced's callers it changed call_slow's register allocation (+2 instructions per call)
#[inline(never)]
fn invoke_bmethod(c: &mut Ctx, me: *const MethodEntry, p: Value, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    // the common body (lead params only, no heap env, exact arity, no keywords): run in the caller's slots, as invoke_iseq
    if let Some(is) = c.proc_data(p).blk.iseq_ref() {
        if flags & CF_KW == 0 && is.lead_only && is.env_size == 0 && argc as usize == is.params.lead.len() {
            return invoke_bmethod_simple(c, me, p, is, recv, base, argc, blk);
        }
    }
    invoke_bmethod_general(c, me, p, recv, base, argc, blk, flags)
}

#[inline(never)]
fn invoke_bmethod_general(c: &mut Ctx, me: *const MethodEntry, p: Value, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    #[allow(unused_mut)]   // Member::set takes &mut under gc-copy-gen
    let mut fr_blk = c.proc_data(p).blk.clone();
    fr_blk.self_.set(recv);
    let args = to_vec(&base[2..2 + argc as usize]);
    invoke_block_full(c, &fr_blk, &args, blk, recv, true, me, flags & CF_KW != 0)
}

/// invoke_bmethod's exact-arity, lead-only case: run_block_iseq's `fast` path with the arguments already in place.
#[inline(always)]
fn invoke_bmethod_simple(c: &mut Ctx, me: *const MethodEntry, p: Value, is: &'static Iseq, recv: Value, base: Stk, argc: u32, blkarg: *const Block) -> RV {
    #[allow(unused_mut)]   // Member::set takes &mut under gc-copy-gen
    let mut bb = c.proc_data(p).blk.clone();
    bb.self_.set(recv);
    let b = &bb;
    stack_check(c, is.nlocals as usize + 16)?;
    if !is.bentry.is_null() { is.body_used.set(true); }
    let mut fr = Frame::empty(base);
    fr.prev = c.frame;
    fr.me = me;
    // a bmethod's frame holds the call's block (break targets it); one that yields sees the defining scope's
    fr.blk = if !is.uses_block { blkarg } else { b.outer_blk };
    fr.cref = b.cref;
    fr.iseq = is;
    fr.kind = FK_LAMBDA;
    fr.visi = VISI_PUBLIC;
    fr.id = c.next_serial();
    fr.self_blk = b;
    fr.pos = Pos::info(&is.info.line);
    fr.defined_class = b.defined_class.get();
    base[0].set(recv);
    base[1].set(b.env.get());
    let n = is.nlocals as usize;
    nil_fill(base, 2 + argc as usize, n);
    c.set_sp(base, n);
    c.frame = &mut fr.h;
    let mut r = run_iseq_body(c, is, base, EV_B_CALL, EV_B_RETURN);
    // redo: run the body again with the same arguments
    while r.is_err() && c.esc == EscKind::Redo { c.esc = EscKind::None; r = run_body(c, is.body, base); }
    c.frame = fr.prev;
    c.set_sp(base, 0);
    match r {
        Ok(v) => Ok(v),
        Err(e) => match c.esc {
            EscKind::Next => { c.esc = EscKind::None; Ok(c.esc_val) }
            EscKind::Return if c.esc_tag == fr.id => { c.esc = EscKind::None; Ok(c.esc_val) }
            EscKind::Break if c.esc_tag == b.tag => { c.esc = EscKind::None; Ok(c.esc_val) }
            _ => Err(e),
        },
    }
}

#[inline]
pub fn invoke_cfunc(c: &mut Ctx, me: *const MethodEntry, f: CFunc, arity: i32, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    let mut argc = argc;
    let mut kwf = 0;
    if flags & CF_KW != 0 && argc > 0 {
        // keywords to a cfunc: an empty **h passes nothing
        let last = base[1 + argc as usize].get();
        if flags & CF_KW_SPLAT != 0 && is_hash(last) && c.hash(last).live == 0 { argc -= 1; }
        else if is_hash(last) { kwf = FR_KW; }
    }
    if arity >= 0 && argc as i32 != arity { return cfunc_arity_err(c, me, blk, argc as usize, arity); }
    let pf = c.frame;
    let mut fr = Frame::cfunc(pf, me, blk);
    fr.pad.set(kwf);
    c.frame = &mut fr;
    #[cfg(all(feature = "gc-copy", feature = "gc_check"))]
    { crate::gc::live(recv, "invoke_cfunc: the receiver"); for i in 0..argc as usize { crate::gc::live(base[2 + i].get(), "invoke_cfunc: an argument"); } }
    base[0].set(recv);
    let r = f(c, &base[0], &base[2..2 + argc as usize], vm_blk(blk));
    c.frame = pf;
    r
}

/// A fixed-arity cfunc's ArgumentError: raised inside its own frame, as CRuby's.
#[cold]
#[inline(never)]
pub fn cfunc_arity_err(c: &mut Ctx, me: *const MethodEntry, blk: *const Block, argc: usize, arity: i32) -> RV {
    let pf = c.frame;
    let mut fr = Frame::cfunc(pf, me, blk);
    c.frame = &mut fr;
    let r = argc_err(c, argc, arity, arity);
    c.frame = pf;
    r
}

/// A cfunc frame's `pad` bit: its last argument is keywords (CRuby's VM_FRAME_FLAG_CFRAME_KW).
pub const FR_KW: u8 = 2;

/// rb_keyword_given_p: was the running cfunc given keywords?
#[inline]
pub fn kw_given(c: &Ctx) -> bool { c.frame().kind == FK_CFUNC && c.frame().pad.get() & FR_KW != 0 }

/// The running cfunc's keyword Hash: the last of its `args` when it was given keywords.
pub fn kw_arg(c: &Ctx, args: &[Value]) -> Option<Value> {
    let l = *args.last()?;
    if kw_given(c) && is_hash(l) { Some(l) } else { None }
}

/// rb_get_kwargs' check: ArgumentError naming the keys of `h` not in `known`.
// the Hash rooted: each key's #inspect runs Ruby code
pub fn kw_unknown(c: &mut Ctx, h: Value, known: &[&str]) -> Result<(), Esc> {
    let unknown = crate::args::rooted(c, h, |c, h| {
        let mut unknown = vec![];
        let mut i = 0;
        while let Some((k, _)) = c.hash_entry_at(h.get(), i) {
            i += 1;
            if k == UNDEF || k.is_sym() && known.iter().any(|n| sym_str(k.as_sym()) == *n) { continue; }
            unknown.push(crate::builtins::kernel::inspect_str(c, k)?);
        }
        Ok(unknown)
    })?;
    if unknown.is_empty() { return Ok(()); }
    arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", ")))
}

/// At the entry of a Cfunc block (CBlockFn): was it called with keywords?
#[inline]
pub fn block_kw(c: &mut Ctx) -> bool { std::mem::replace(&mut c.cblk_kw, false) }

/// A cfunc's arguments split as rb_scan_args does with ":": (positionals, keyword Hash).
pub fn kw_split<'a>(c: &Ctx, args: &'a [Value]) -> (&'a [Value], Option<Value>) {
    match kw_arg(c, args) { Some(h) => (&args[..args.len() - 1], Some(h)), None => (args, None) }
}

pub fn invoke_iseq(c: &mut Ctx, me: *const MethodEntry, is: &'static Iseq, recv: Value, base: Stk, argc: u32, blk: *const Block, flags: u32) -> RV {
    if !is.plain_entry().is_null() && argc as usize == is.params.lead.len() && flags & CF_KW == 0 {
        let r = invoke_iseq_simple(c, me, is, recv, base, argc, blk);
        c.set_sp(base, 0);
        return r;
    }
    stack_check(c, is.nlocals as usize + 16)?;
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("invoke_iseq: general (no entry node or argc mismatch)");
    if !is.kentry.is_null() { is.body_used.set(true); }
    let mut fr = Frame::empty(base);
    fr.prev = c.frame;
    fr.me = me;
    fr.blk = blk;
    fr.iseq = is;
    fr.kind = FK_METHOD;
    fr.visi = VISI_PUBLIC;
    fr.id = c.next_serial();
    fr.cref = unsafe { (*me).cref };
    fr.pos = Pos::info(&is.info.line);
    base[0].set(recv);
    c.frame = &mut fr.h;
    let r = if is.simple && argc as usize == is.params.lead.len() && flags & CF_KW == 0 {
        base[1].set(NIL);
        let n = is.nlocals as usize;
        nil_fill(base, 2 + argc as usize, n);
        c.set_sp(base, n);
        run_iseq_body(c, is, base, EV_CALL, EV_RETURN)
    } else {
        match setup_params(c, is, base, argc, blk, flags, false, NIL) {
            Ok(()) => run_iseq_body(c, is, base, EV_CALL, EV_RETURN),
            Err(e) => Err(e),
        }
    };
    c.frame = fr.prev;
    c.set_sp(base, 0);
    match r {
        Ok(v) => Ok(v),
        Err(e) => {
            if c.esc == EscKind::Return && c.esc_tag == fr.id {
                c.esc = EscKind::None;
                Ok(c.esc_val)
            } else { Err(e) }
        }
    }
}

/// run_body of an iseq run in its own frame; code compiled for tracing reports its call / return
/// events (`ev`, `ret`) there.
#[inline(always)]
pub fn run_iseq_body(c: &mut Ctx, is: &'static Iseq, base: Stk, ev: u32, ret: u32) -> RV {
    if is.traced && trace_mask() & (ev | ret) != 0 { return crate::builtins::tracepoint::run_traced_body(c, is, base, ev, ret); }
    run_body(c, is.body, base)
}

#[inline(always)]
pub fn run_body(c: &mut Ctx, body: NodePtr, base: Stk) -> RV {
    let fp = frame(c, base)?;
    unsafe { ((*body).head.dispatcher)(c, body, fp) }
}

/// The native stack check of a method call, made where an entry is called out of line: an entry
/// compiled into its call site adds no native frame, and every recursion passes an out-of-line call.
#[inline(always)]
pub fn native_check(c: &mut Ctx) -> Result<(), Esc> {
    // only its address is used: no store
    let probe = std::mem::MaybeUninit::<u8>::uninit();
    if (probe.as_ptr() as usize) < c.native_limit { return Err(raise_stack_overflow(c)); }
    Ok(())
}

/// run_body for a method entry node.
#[inline(always)]
pub fn run_entry(c: &mut Ctx, entry: NodePtr, base: Stk, argc: u32) -> RV {
    native_check(c)?;
    at_entry(c, base, argc as usize);
    run_body(c, entry, base)
}

/// The rest parameter's Array, through ary_from_vec: a second caller of ary_from_slots stops it being
/// inlined into the array literal node, whose hot path then compiles worse (gcchurn +0.8 %, trial
/// 2026-11-25-astrust-moving-gc session 4).  No GC point between reading the slots and the allocation.
fn rest_ary(c: &mut Ctx, s: &[crate::slots::Slot]) -> Value { c.ary_from_vec(s.iter().map(|x| x.get()).collect()) }

/// Place arguments into parameter slots.  For blocks (`is_block`), non-lambda
/// semantics apply: missing args are nil, extra args dropped, a lone Array is splatted.
pub fn setup_params(c: &mut Ctx, is: &Iseq, base: Stk, argc: u32, blk: *const Block, flags: u32, is_block: bool, outer_env: Value) -> Result<(), Esc> {
    let p = &is.params;
    let n = is.nlocals as usize;
    let lambda = !is_block;
    // the args overlap the local area: they move above it, to slots that stay roots while the parameters are
    // bound ([m] the keyword hash, [m+1] outer_env, then the args, m = max(n, 2); no Vec copy: docs/gc_moving.md 2.4)
    let (kws, envs, a0) = (n.max(2), n.max(2) + 1, n.max(2) + 2);
    let mut argc = argc as usize;
    stack_check(c, a0 + argc)?;
    for i in (0..argc).rev() { base[a0 + i].set(base[2 + i].get()); }
    base[kws].set(NIL);
    base[envs].set(outer_env);
    nil_fill(base, 1, n);
    c.set_sp(base, a0 + argc);
    let arg = |i: usize| base[a0 + i].get();
    // keywords
    let accepts_kw = !p.kw.is_empty() || p.kwrest.is_some() || p.forwarding;
    if flags & CF_KW != 0 && argc > 0 {
        let h = arg(argc - 1);
        if accepts_kw && !p.forwarding {
            base[kws].set(h); argc -= 1;
        } else if (flags & CF_KW_SPLAT != 0 || is_block) && is_hash(h) && c.hash(h).live == 0 {
            argc -= 1;
        } else if is.ruby2_keywords.get() && p.rest.is_some() && is_hash(h) {
            // h into its slot before the copy is allocated (its local is stale after)
            base[kws].set(h);
            let d = c.hash_new();
            base[a0 + argc - 1].set(d);
            crate::hash::hash_copy_entries(c, base[a0 + argc - 1].get(), base[kws].get())?;
            base[kws].set(NIL);
            obj_set_flags(base[a0 + argc - 1].get(), FL_KWHASH);
        } else if p.forwarding {
            // keep as positional for forwarding; remember it's keywords
        }
    }
    if p.no_kw && flags & CF_KW != 0 && argc > 0 && { let h = arg(argc - 1); is_hash(h) && c.hash(h).live > 0 } {
        return arg_err(c, "no keywords accepted");
    }
    let lead = p.lead.len();
    let post = p.post.len();
    let opt = p.opt.len();
    // block auto-splat
    // a non-simple block given keywords (even an empty **h) does not auto-splat
    let simple_block = opt == 0 && !p.no_kw && p.rest.is_none() && post == 0 && !accepts_kw && p.block.is_none() && p.destructure.is_empty();
    if is_block && argc == 1 && (flags & CF_KW == 0 || simple_block) && (lead + post + opt > 1 || (p.rest.is_some() && lead + post + opt > 0) || p.has_trailing_comma || (lead == 1 && p.rest.is_some()))
        && !p.forwarding {
        let a = arg(0);
        let arr = if is_array(a) { Some(a) } else if crate::rt::conv_target(a) && !is_hash(a) && crate::rt::check_respond(c, a, s::to_ary)? {
            let r = funcall(c, arg(0), s::to_ary, &[], std::ptr::null())?;
            if is_array(r) { Some(r) } else if r == NIL { None } else {
                let a = arg(0);
                return type_err(c, format!("can't convert {} into Array ({}#to_ary gives {})", class_path(c, real_class_of(c, a)), class_path(c, real_class_of(c, a)), class_path(c, real_class_of(c, r))));
            }
        } else { None };
        if let Some(arr) = arr {
            let m = c.ary_len(arr);
            stack_check(c, a0 + m)?;
            c.set_sp(base, a0 + m);
            for i in 0..m { base[a0 + i].set(c.ary(arr)[i]); }
            argc = m;
        }
    }
    let given = argc;
    let required = lead + post;
    if lambda {
        let maxp = if p.rest.is_some() || p.forwarding { usize::MAX } else { required + opt };
        if given < required || given > maxp {
            if !(accepts_kw && base[kws].get() == NIL && given == required + opt + 1 && false) {
                let exp = if maxp == usize::MAX { format!("{}+", required) } else if required == maxp { format!("{}", required) } else { format!("{}..{}", required, maxp) };
                // missing required keywords are reported along with the arity
                let missing: Vec<String> = p.kw.iter().filter(|k| k.required).map(|k| sym_str(k.name).to_string()).collect();
                let extra = match missing.len() { 0 => String::new(), 1 => format!("; required keyword: {}", missing[0]), _ => format!("; required keywords: {}", missing.join(", ")) };
                return arg_err(c, format!("wrong number of arguments (given {}, expected {}{})", given, exp, extra));
            }
        }
    }
    let mut ai = 0;
    for &sl in p.lead.iter() { base[sl as usize].set(if ai < given { arg(ai) } else { NIL }); ai += 1; }
    let avail_for_opt = given.saturating_sub(required);
    let nopt_given = avail_for_opt.min(opt);
    for (k, (sl, _)) in p.opt.iter().enumerate() {
        if k < nopt_given { base[*sl as usize].set(arg(ai)); ai += 1; }
    }
    if let Some(rs) = p.rest {
        let nrest = given.saturating_sub(ai + post);
        let r = rest_ary(c, &base[a0 + ai..a0 + ai + nrest]);
        base[rs as usize].set(r);
        ai += nrest;
    } else if p.forwarding {
        let nrest = given.saturating_sub(ai + post);
        let r = rest_ary(c, &base[a0 + ai..a0 + ai + nrest]);
        ai += nrest;
        // forwarding stores rest at the hidden slot recorded in kwrest position
        if let Some(fs) = p.kwrest { base[fs as usize].set(r); }
        if flags & CF_KW != 0 { obj_set_flags(r, FL_KWHASH); }
    }
    for &sl in p.post.iter() { base[sl as usize].set(if ai < given { arg(ai) } else { NIL }); ai += 1; }
    // keywords; kw_unset: not passed (their slots stay nil until their defaults run)
    let mut kw_unset: Vec<bool> = vec![];
    if !p.kw.is_empty() || (p.kwrest.is_some() && !p.forwarding) {
        let mut seen = 0;
        if base[kws].get() != NIL && !is_hash(base[kws].get()) { base[kws].set(NIL); }
        for k in p.kw.iter() {
            let v = if base[kws].get() != NIL { crate::hash::hash_get_opt(c, base[kws].get(), Value::sym(k.name))? } else { None };
            match v {
                Some(v) => { base[k.slot as usize].set(v); seen += 1; kw_unset.push(false); }
                None => { base[k.slot as usize].set(NIL); kw_unset.push(true); }
            }
        }
        let missing: Vec<Sym> = p.kw.iter().zip(&kw_unset).filter(|(k, u)| k.required && **u).map(|(k, _)| k.name).collect();
        if !missing.is_empty() {
            let names: Vec<String> = missing.iter().map(|m| format!(":{}", sym_str(*m))).collect();
            return arg_err(c, format!("missing keyword{}: {}", if missing.len() > 1 { "s" } else { "" }, names.join(", ")));
        }
        if let Some(kr) = p.kwrest {
            let h = c.hash_new();
            base[kr as usize].set(h);
            if base[kws].get() != NIL {
                let mut i = 0;
                while let Some(e) = c.hash_entry_at(base[kws].get(), i) {
                    i += 1;
                    if e.0 == UNDEF || e.0.is_sym() && p.kw.iter().any(|k| k.name == e.0.as_sym()) { continue; }
                    crate::hash::hash_set(c, base[kr as usize].get(), e.0, e.1)?;
                }
            }
        } else if base[kws].get() != NIL && seen < c.hash(base[kws].get()).live {
            let mut unknown: Vec<String> = vec![];
            let mut i = 0;
            while let Some(e) = c.hash_entry_at(base[kws].get(), i) {
                i += 1;
                if e.0 == UNDEF || e.0.is_sym() && p.kw.iter().any(|k| k.name == e.0.as_sym()) { continue; }
                unknown.push(crate::builtins::kernel::inspect_str(c, e.0).unwrap_or_default());
            }
            if !unknown.is_empty() {
                return arg_err(c, format!("unknown keyword{}: {}", if unknown.len() > 1 { "s" } else { "" }, unknown.join(", ")));
            }
        }
    } else if { let h = base[kws].get(); h != NIL && is_hash(h) && c.hash(h).live > 0 } && p.no_kw {

        return arg_err(c, "no keywords accepted");
    }
    if let Some(bs) = p.block {
        base[bs as usize].set(if blk.is_null() { NIL } else { block_to_proc(c, blk)? });
    }
    // env
    if is.env_size > 0 {
        let outer_env = base[envs].get();
        let env = c.alloc_with(vm().c_env.get(), move || Body::Env(crate::envvals::EnvVals::new(is.env_size as usize), outer_env));
        base[1].set(env);
        for &(sl, ei) in is.env_params.iter() {
            c.env_set(env, ei as u32, base[sl as usize].get());

        }
    } else {
        base[1].set(base[envs].get());
    }
    c.set_sp(base, n.max(2));
    // defaults (run in the callee frame): static keyword defaults are in place before any other runs (CRuby)
    for (k, u) in p.kw.iter().zip(&kw_unset) {
        if *u && k.static_default { if let Some(d) = k.default { run_body(c, d, base)?; } }
    }
    for (k, (sl, node)) in p.opt.iter().enumerate() {
        if k >= nopt_given { let _ = sl; run_body(c, *node, base)?; }
    }
    for (k, u) in p.kw.iter().zip(&kw_unset) {
        if *u && !k.static_default { if let Some(d) = k.default { run_body(c, d, base)?; } }
    }
    for d in p.destructure.iter() { run_body(c, *d, base)?; }
    Ok(())
}

// ---- blocks and procs ------------------------------------------------------------------------

#[inline(always)]
pub fn block_to_proc(c: &mut Ctx, blk: impl BlkArg) -> RV { block_to_proc_raw(c, blk.ptr()) }
pub fn block_to_proc_raw(c: &mut Ctx, blk: *const Block) -> RV {
    if blk.is_null() { return Ok(NIL); }
    let b = blk_ref(blk);
    if b.proc_val.get() != UNDEF { return Ok(b.proc_val.get()); }
    if let BlockKind::Proc = b.kind { return Ok(b.data.get()); }
    // `blk` may be on no frame (a literal lambda, a funcall's Block): held while the outer's Proc allocates, before b is copied below
    let (outer, outer_p) = if b.outer_blk.is_null() { (std::ptr::null(), NIL) } else { let op = with_block_held(c, blk, |c| block_to_proc(c, b.outer_blk))?; (proc_block(c, op), op) };
    let is_lambda = matches!(b.kind, BlockKind::Iseq(is) if unsafe { (*is).kind } == IseqKind::Lambda) || matches!(b.kind, BlockKind::Method);
    // copied from *b into the box, then patched there: a Block patched on the stack first was
    // read back with wide loads straddling the patch (a store-forwarding stall per Proc)
    // a Cfunc block keeps its outer proc in from_method (Enumerable#map's Proc#arity reads it)
    let from_method = if matches!(b.kind, BlockKind::Cfunc(..)) { outer_p } else { NIL };
    let mut pd = Box::new(ProcData { blk: b.clone(), is_lambda, from_method });
    pd.blk.outer_blk = outer;
    let p = c.alloc_with(vm().c_proc.get(), move || Body::Proc(pd));
    c.proc_data_mut(p).blk.proc_val.set(p);
    b.proc_val.set_wb(crate::heap::Wb::no_holder(), p);   // wb-audit: proc_val was UNDEF, so not a Proc's block
    Ok(p)
}

/// A Block view of a Proc value (for passing a proc as &blk).
pub fn proc_block(c: &Ctx, p: Value) -> *const Block { &c.proc_data(p).blk }

#[inline(always)]
pub fn is_lambda_block(c: &Ctx, b: impl BlkArg) -> bool { is_lambda_block_raw(c, b.ptr()) }
pub fn is_lambda_block_raw(c: &Ctx, b: *const Block) -> bool {
    let b = unsafe { &*b };
    if b.proc_val.get() != UNDEF && is_proc(b.proc_val.get()) { return c.proc_data(b.proc_val.get()).is_lambda; }
    matches!(b.kind, BlockKind::Iseq(is) if unsafe { (*is).kind } == IseqKind::Lambda)
}

/// yield: run the block with args (copied to the VM stack).  One copy: its callers are in every codegen unit,
/// and an #[inline] copy per unit made a builtin's instruction count depend on how cargo split them.
#[inline(always)]
pub fn yield_block(c: &mut Ctx, blk: impl BlkArg, args: &[Value]) -> RV { yield_block_raw(c, blk.ptr(), args) }
// out of line: inlined, its exception's code decided yield_block_raw's block layout (an extra jmp per yield)
#[cold]
#[inline(never)]
fn no_block_yield(c: &mut Ctx) -> RV { err(c, vm().c_local_jump_error.get(), "no block given (yield)") }
#[inline(never)]
pub fn yield_block_raw(c: &mut Ctx, blk: *const Block, args: &[Value]) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("yield: from a builtin (yield_block)");
    if blk.is_null() { return no_block_yield(c); }
    let b = blk_ref(blk);
    if let Some(is) = block_fast(c, b, args.len()) {
        let base = c.top();
        stack_check(c, is.nlocals as usize + args.len() + 16)?;
        put(base, 2, args);
        let r = run_block_fast(c, b, is, base, args.len() as u32);
        c.set_sp(base, 0);
        return r;
    }
    invoke_block_full(c, b, args, std::ptr::null(), b.self_.get(), false, std::ptr::null(), false)
}

/// The iseq of a non-lambda block with only required params that `argc` args bind to without spreading.
#[inline(always)]
pub fn block_fast(c: &Ctx, b: &Block, argc: usize) -> Option<&'static Iseq> {
    if let BlockKind::Iseq(is) = b.kind {
        let is = unsafe { &*is };
        // extra args are dropped and missing ones are nil; one arg for 2+ params may be an Array to spread
        // a `->` block entry is only reached as a lambda proc, which the last test excludes
        if !is.bentry.is_null() && !(argc == 1 && is.params.lead.len() >= 2)
            && (b.proc_val.get() == UNDEF || !c.proc_data(b.proc_val.get()).is_lambda) { return Some(is); }
    }
    None
}

/// Run a block_fast block with args already at base[2..]; sp is at base.
#[inline(always)]
pub fn run_block_fast(c: &mut Ctx, b: &Block, is: &Iseq, base: Stk, argc: u32) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit_body("block_fast", is.body, is.env_size > 0, is.params.lead.len(), false);
    // missing arguments are nil; the entry node (frame setup, sizes baked) does the rest
    let np = is.params.lead.len();
    if (argc as usize) < np { nil_fill(base, 2 + argc as usize, 2 + np); }
    c.call_blk = b;
    run_body(c, is.bentry, base)
}

/// One out-of-line copy of the one-argument fast path (not left to yield_block's inlining luck).
#[inline(always)]
pub fn yield1(c: &mut Ctx, blk: impl BlkArg, a: Value) -> RV { yield1_raw(c, blk.ptr(), a) }
#[inline(never)]
pub fn yield1_raw(c: &mut Ctx, blk: *const Block, a: Value) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit("yield: from a builtin, 1 arg (yield1)");
    if !blk.is_null() {
        let b = blk_ref(blk);
        if let Some(is) = block_fast(c, b, 1) {
            let base = c.top();
            stack_check(c, is.nlocals as usize + 17)?;
            base[2].set(a);
            let r = run_block_fast(c, b, is, base, 1);
            c.set_sp(base, 0);
            return r;
        }
    }
    yield_block(c, blk, &[a])
}

/// A block prepared for one builtin loop: the block's frame header and sizes decoded once (what node_block_entry
/// rebuilds at every yield), so a step stores the arguments, resets the few fields a step changes and runs the body.
/// Only for what block_fast takes whose entry has no heap env and is no lambda; else `body` is null and a step is a yield.
/// Holds no Value across steps (a step re-reads self / env / defined_class from the Block, which the caller keeps rooted).
pub struct BlockLoop { b: *const Block, body: NodePtr, nlocals: u32, nfill: u32, np: u32, argc: u32, pos: Pos, fr: FrameFull }
impl BlockLoop {
    /// `argc`: how many values every step yields.
    #[inline(always)]
    pub fn new(c: &Ctx, blk: impl BlkArg, argc: usize) -> BlockLoop {
        let blk = blk.ptr();
        let mut bl = BlockLoop { b: blk, body: std::ptr::null_mut(), nlocals: 0, nfill: 0, np: 0, argc: argc as u32, pos: Pos::info(&0), fr: FrameFull {
            h: Frame { prev: std::ptr::null_mut(), fp: head(c.bottom()), me: std::ptr::null(), blk: std::ptr::null(), id: 0, pos: Pos::info(&0), kind: FK_BLOCK, visi: VISI_PUBLIC, lite: false, pad: Cell::new(0) },
            cref: std::ptr::null(), iseq: std::ptr::null(), self_blk: blk, defined_class: NIL } };
        if blk.is_null() { return bl; }
        // the native stack check, once: a step's native frame is this one's (a deeper one fails its own check); body null: every step yields
        let probe = 0u8;
        if (&probe as *const u8 as usize) < c.native_limit { return bl; }
        let b = blk_ref(blk);
        if let Some(is) = block_fast(c, b, argc) {
            let e = crate::node::node_u::<crate::node::node_block_entry_struct>(is.bentry);
            if e.flags & (ME_ENV | ME_LAMBDA) == 0 {
                bl.body = e.body; bl.nlocals = e.nlocals; bl.nfill = e.nfill; bl.np = e.nparams;
                bl.pos = LineAt(crate::node::node_head_line(is.bentry)).pos();
                bl.fr.h.me = b.me; bl.fr.h.blk = b.outer_blk; bl.fr.h.id = b.home_id; bl.fr.cref = b.cref;
            }
        }
        bl
    }
    /// False: every step is a yield_block (a destructuring or lambda block, a failed stack check): a caller may loop on yield_block itself.
    #[inline(always)]
    pub fn fast(&self) -> bool { !self.body.is_null() }
    /// One step with `args` (argc of them): what yield_block does for a block_fast block.
    #[inline(always)]
    pub fn step(&mut self, c: &mut Ctx, args: &[Value]) -> RV {
        if self.body.is_null() { return yield_block_raw(c, self.b, args); }
        debug_assert!(args.len() == self.argc as usize);
        let b = blk_ref(self.b);
        let base = c.top();
        if !c.has_room(self.nlocals as usize + args.len() + 16) { return Err(raise_stack_overflow(c)); }
        put(base, 2, args);
        let fp = frame(c, base)?;
        fp[0].set(b.self_.get());
        fp[1].set(b.env.get());
        let mut i = 2 + (args.len() as u32).min(self.np);
        while i < self.nfill { slot(fp, i).set(NIL); i += 1; }
        enter_base(c, fp, self.nlocals)?;
        let prev = c.frame;
        // visi (a bare `private` in the body) and pad (the $~ owner mark) start fresh, as node_block_entry's new frame
        self.fr.h.prev = prev; self.fr.h.fp = head(fp); self.fr.h.pos = self.pos;
        // kind..pad together, one word as in a fresh Frame (separate byte stores meet a word load of them)
        self.fr.h.kind = FK_BLOCK; self.fr.h.visi = VISI_PUBLIC; self.fr.h.lite = false; self.fr.h.pad.set(0);
        self.fr.defined_class = b.defined_class.get();
        c.frame = &mut self.fr.h;
        let body = self.body;
        let mut r = run_body(c, body, base);
        if r.is_err() && c.esc == EscKind::Redo { r = crate::rt::srb_block_redo(c, body, fp); }
        c.frame = prev;
        c.set_sp(base, 0);
        match r {
            Err(e) => if c.esc == EscKind::Next { c.esc = EscKind::None; Ok(c.esc_val) } else { Err(e) },
            r => r,
        }
    }
}

#[inline(always)]
pub fn yield_with_self(c: &mut Ctx, blk: impl BlkArg, args: &[Value], self_: Value, defined_class: Value) -> RV { yield_with_self_raw(c, blk.ptr(), args, self_, defined_class) }
pub fn yield_with_self_raw(c: &mut Ctx, blk: *const Block, args: &[Value], self_: Value, defined_class: Value) -> RV {
    yield_with_self_kw(c, blk, args, self_, defined_class, false)
}
/// yield_with_self passing `kw` on (instance_exec / class_exec: the running cfunc's kw_given).
pub fn yield_with_self_kw(c: &mut Ctx, blk: impl BlkArg, args: &[Value], self_: Value, defined_class: Value, kw: bool) -> RV {
    let b = blk_ref(blk.ptr());
    #[allow(unused_mut)]   // as above
    let mut b2 = b.clone();
    b2.self_.set(self_);
    if defined_class != NIL { b2.defined_class.set(defined_class); }
    invoke_block_full(c, &b2, args, std::ptr::null(), self_, false, std::ptr::null(), kw)
}

#[inline(always)]
pub fn call_proc(c: &mut Ctx, p: Value, args: &[Value], blk: impl BlkArg) -> RV { call_proc_raw(c, p, args, blk.ptr()) }
pub fn call_proc_raw(c: &mut Ctx, p: Value, args: &[Value], blk: *const Block) -> RV { call_proc_kw(c, p, args, blk, false) }

#[inline(always)]
pub fn call_proc_kw(c: &mut Ctx, p: Value, args: &[Value], blk: impl BlkArg, kw: bool) -> RV { call_proc_kw_raw(c, p, args, blk.ptr(), kw) }
pub fn call_proc_kw_raw(c: &mut Ctx, p: Value, args: &[Value], blk: *const Block, kw: bool) -> RV {
    let (b, p_lambda) = { let pd = c.proc_data(p); (pd.blk.clone(), pd.is_lambda) };
    // a `->` lambda called with its exact arity: its block entry (lambda frame, sizes baked)
    if let Some(is) = b.iseq_ref() {
        if is.kind == IseqKind::Lambda && !is.bentry.is_null() && !kw && blk.is_null() && args.len() == is.params.lead.len() {
            let base = c.top();
            stack_check(c, is.nlocals as usize + args.len() + 16)?;
            put(base, 2, args);
            c.call_blk = &b;
            let r = run_body(c, is.bentry, base);
            c.set_sp(base, 0);
            return r;
        }
    }
    invoke_block_full(c, &b, args, blk, b.self_.get(), p_lambda, std::ptr::null(), kw)
}

/// Run a block.  `lambda_call`: strict arity / own return target (lambda procs, bmethods).
#[inline(always)]
pub fn invoke_block_full(c: &mut Ctx, b: &Block, args: &[Value], blkarg: impl BlkArg, self_: Value, lambda_call: bool, bme: *const MethodEntry, kw: bool) -> RV { invoke_block_full_raw(c, b, args, blkarg.ptr(), self_, lambda_call, bme, kw) }
/// A Symbol block's step with the interrupt bit set: poll with the arguments staged (kept below sp,
/// moved with their objects), then the call with them.
#[cold]
#[inline(never)]
fn sym_block_polled(c: &mut Ctx, b: &Block, args: &[Value], blkarg: *const Block, kw: bool) -> RV {
    let base = stage(c, args.len())?;
    put(base, 0, args);
    if let Err(e) = with_block_held(c, blkarg, |c| crate::builtins::thread::poll(c)) { c.set_sp(base, 0); return Err(e); }
    let a: Vec<Value> = (0..args.len()).map(|i| base[i].get()).collect();
    c.set_sp(base, 0);
    invoke_block_full_raw(c, b, &a, blkarg, NIL, false, std::ptr::null(), kw)
}
pub fn invoke_block_full_raw(c: &mut Ctx, b: &Block, args: &[Value], blkarg: *const Block, self_: Value, lambda_call: bool, bme: *const MethodEntry, kw: bool) -> RV {
    match b.kind {
        BlockKind::Iseq(is) => {
            let is = unsafe { &*is };
            let base = c.top();
            stack_check(c, is.nlocals as usize + args.len() + 16)?;
            base[0].set(self_);
            put(base, 2, args);
            c.set_sp(base, 2 + args.len());
            let r = run_block_iseq(c, b, is, base, args.len() as u32, blkarg, lambda_call || is.kind == IseqKind::Lambda, bme, kw);
            c.set_sp(base, 0);
            r
        }
        BlockKind::Sym(mid) => {
            if args.is_empty() { return arg_err(c, "no receiver given"); }
            // a step of `each(&:m)`: no block body or call site of its own polls (CRuby: the method's leave)
            if ints_pending() { return sym_block_polled(c, b, args, blkarg, kw); }
            let recv = args[0];
            let fl = CF_PUBLIC_SEND | if kw && args.len() > 1 { CF_KW } else { 0 };   // :m.to_proc.(recv, k: v) passes keywords on
            if refinements_on() {
                if let Some(r) = funcall_refined(c, b.cref, recv, mid, &args[1..], blkarg, fl) { return r; }
            }
            funcall_flags(c, recv, mid, &args[1..], blkarg, fl)
        }
        BlockKind::Method => {
            let m = b.data.get();
            let (recv, me) = { let mo = c.method_obj(m); (mo.recv, mo.me) };
            let base = stage(c, 2 + args.len())?;
            base[0].set(recv); base[1].set(NIL);
            put(base, 2, args);
            // a step of `each(&method(:m))` (the arguments are staged)
            if ints_pending() { if let Err(e) = with_block_held(c, blkarg, |c| crate::builtins::thread::poll(c)) { c.set_sp(base, 0); return Err(e); } }
            let r = invoke(c, me, recv, base, args.len() as u32, blkarg, CF_FCALL | if kw { CF_KW } else { 0 });
            c.set_sp(base, 0);
            r
        }
        BlockKind::Cfunc(f) => invoke_cblock(c, f, b, args, blkarg, kw),
        BlockKind::Proc => {
            let p = b.data.get();
            let (inner, p_lambda) = { let pd = c.proc_data(p); (pd.blk.clone(), pd.is_lambda) };
            invoke_block_full(c, &inner, args, blkarg, if self_ == b.self_.get() { inner.self_.get() } else { self_ }, p_lambda || lambda_call, bme, kw)

        }
    }
}

/// A Cfunc block's call: the data and the arguments staged as the slots it takes.  Out of line: the iseq arm stays as it was.
#[inline(never)]
fn invoke_cblock(c: &mut Ctx, f: CBlockFn, b: &Block, args: &[Value], blkarg: *const Block, kw: bool) -> RV {
    c.cblk_kw = kw;
    let base = stage(c, 2 + args.len())?;
    base[0].set(b.data.get()); base[1].set(NIL);
    put(base, 2, args);
    let r = f(c, crate::args::Args::of_slots(&base[0], &base[2..2 + args.len()]), vm_blk(blkarg), vm_blk(b.outer_blk));
    c.set_sp(base, 0);
    r
}

pub fn run_block_iseq(c: &mut Ctx, b: &Block, is: &'static Iseq, base: Stk, argc: u32, blkarg: *const Block, lambda: bool, bme: *const MethodEntry, kw: bool) -> RV {
    #[cfg(feature = "nodeprof")] crate::nodeprof::hit_body(if lambda { "block_full lambda" } else { "block_full" }, is.body, is.env_size > 0, is.params.lead.len(), false);
    if !is.bentry.is_null() { is.body_used.set(true); }
    let mut fr = Frame::empty(base);
    fr.prev = c.frame;
    fr.me = if bme.is_null() { b.me } else { bme };
    // a bmethod's frame holds the call's block (break targets it); one that yields sees the defining scope's
    fr.blk = if !bme.is_null() && !is.uses_block { blkarg } else { b.outer_blk };
    fr.cref = b.cref;
    fr.iseq = is;
    fr.kind = if lambda { FK_LAMBDA } else { FK_BLOCK };
    fr.visi = VISI_PUBLIC;
    fr.id = if lambda { c.next_serial() } else { b.home_id };
    fr.self_blk = b;
    fr.pos = Pos::info(&is.info.line);
    fr.defined_class = b.defined_class.get();
    c.frame = &mut fr.h;
    let fast = is.lead_only && is.env_size == 0 && argc as usize == is.params.lead.len() && (argc != 1 || is.params.lead.len() == 1) && !kw;
    let r = if fast {
        base[1].set(b.env.get());
        let n = is.nlocals as usize;
        nil_fill(base, 2 + argc as usize, n);
        c.set_sp(base, n);
        run_iseq_body(c, is, base, EV_B_CALL, EV_B_RETURN)
    } else {
        let flags = if kw { CF_KW } else { 0 };
        match setup_params(c, is, base, argc, blkarg, flags, !lambda, b.env.get()) {
            Ok(()) => run_iseq_body(c, is, base, EV_B_CALL, EV_B_RETURN),
            Err(e) => Err(e),
        }
    };
    // redo: run the body again with the same arguments
    let mut r = r;
    while r.is_err() && c.esc == EscKind::Redo { c.esc = EscKind::None; r = run_body(c, is.body, base); }
    c.frame = fr.prev;
    match r {
        Ok(v) => Ok(v),
        Err(e) => {
            match c.esc {
                EscKind::Next => { c.esc = EscKind::None; Ok(c.esc_val) }
                EscKind::Return if lambda && c.esc_tag == fr.id => { c.esc = EscKind::None; Ok(c.esc_val) }
                EscKind::Break if lambda && (c.esc_tag == b.tag) => { c.esc = EscKind::None; Ok(c.esc_val) }
                _ => Err(e),
            }
        }
    }
}

// ---- GC roots -----------------------------------------------------------------------------------

/// The exact root slots of the VM, and the value stacks (ambiguous).
/// `cur`: the context that allocates or collects, scanned through this borrow only.
pub fn visit_roots<V: RootVisitor<Saruby>>(m: &mut V, cur: &mut Ctx) {
    let vm = vm();
    visit_ctx(m, cur);
    // gc_moving.md 12.2: what is above sp is nil after a collection (suspended fibers: FiberData::visit)
    if crate::gc::collecting() { cur.clear_free(crate::gc::stack_fill()); }
    let p: *mut Ctx = cur;
    SCAN_CTX.store(p, std::sync::atomic::Ordering::Relaxed);
    if vm.main_ctx.get() != p { visit_main_ctx(m); }
    for v in [&vm.c_basic_object, &vm.c_object, &vm.main_obj, &vm.stdout, &vm.stderr, &vm.stdin, &vm.loaded_features,
              &vm.load_path, &vm.at_exit, &vm.verbose, &vm.argv, &vm.dollar_zero] { visit_cell(m, v); }
    // a mutator holding one of these borrows across an allocation panics here instead of aliasing
    for v in vm.globals.borrow_mut().values_mut() { m.visit(v); }
    for v in vm.node_values.borrow_mut().iter_mut() { m.visit(v); }
    // a cache of an older const_serial is dead (never read): not a root, and it registers again on refill.
    // Minor collections visit this list like every root, so an old node's cache of a young object is updated.
    #[cfg(feature = "gc-copy")]
    vm.const_caches.borrow_mut().retain(|&p| {
        // SAFETY: nodes are never freed (Box::into_raw / leaked layout_tree blocks), so every registered pointer stays valid;
        // val was set from a Value (non-zero) by srb_const_get
        unsafe {
            let cc = &*p;
            if cc.serial.get() != vm.const_serial.get() { cc.reset(); return false; }
            let mut v = Value::from_raw(cc.val.get()); m.visit(&mut v); cc.val.set(v.raw());
        }
        true
    });
    for v in vm.pinned.borrow_mut().iter_mut() { m.visit(v); }
    for v in vm.fiber_roots.borrow_mut().iter_mut() { m.visit(v); }
    for v in vm.frozen_lits.borrow_mut().values_mut() { m.visit(v); }
    for v in vm.symproc_cache.borrow_mut().values_mut() { m.visit(v); }
    for v in vm.sym_names.borrow_mut().values_mut() { m.visit(v); }
    for v in vm.pending_vals.borrow_mut().iter_mut() { m.visit(v); }
    { let mut g = vm.recursive_guard.borrow_mut(); g.moved(); for (x, y, _) in g.list.iter_mut() { m.visit(x); m.visit(y); } }
    crate::gc::visit_tls_roots(m);
    for &cr in vm.crefs.borrow().iter() { if let Some(cr) = cur.cref_ref(cr) { for f in [&cr.klass, &cr.refinements, &cr.def_target] { let mut v = f.get(); m.visit(&mut v); f.set(v); } } }
    // every builtin class field (nil until boot fills it in)
    let nclass_fields = (std::mem::offset_of!(Vm, main_obj)) / 8;
    // SAFETY: Vm is repr(C) and starts with nclass_fields Cell<Value> fields
    let cells = unsafe { std::slice::from_raw_parts(vm as *const Vm as *const Cell<Value>, nclass_fields) };
    for k in cells { visit_cell(m, k); }
}

static SCAN_CTX: std::sync::atomic::AtomicPtr<Ctx> = std::sync::atomic::AtomicPtr::new(std::ptr::null_mut());
/// The context the running collection scans through its caller's borrow; compared, never dereferenced.
pub fn scan_ctx() -> *mut Ctx { SCAN_CTX.load(std::sync::atomic::Ordering::Relaxed) }

#[inline(always)]
fn visit_cell<V: RootVisitor<Saruby>>(m: &mut V, k: &Cell<Value>) { let mut v = k.get(); m.visit(&mut v); k.set(v); }

/// The main context, by place, while a fiber allocates: main is suspended in a switch that holds its `&mut Ctx`.
fn visit_main_ctx<V: RootVisitor<Saruby>>(m: &mut V) {
    let p = vm().main_ctx.get();
    if p.is_null() { return; }   // boot: no context yet
    // SAFETY: run_main's context, which outlives every collection
    unsafe {
        crate::gc::visit_slots(m, (*p).live());
        // gc_moving.md 12.2: what is above sp is nil after a collection (only Cell slots are written)
        if crate::gc::collecting() { (*p).clear_free(crate::gc::stack_fill()); }
        for f in [&raw mut (*p).esc_val, &raw mut (*p).errinfo, &raw mut (*p).last_match, &raw mut (*p).esc_tag_v] {
            let mut v = f.read();
            m.visit(&mut v);
            if v != f.read() { f.write(v); }   // only a moving collector writes
        }
        let mut f = (*p).frame;
        while !f.is_null() {
            visit_me(m, (*f).me);
            for b in [(*f).blk, (*f).self_blk()] { if let Some(b) = b.as_ref() { visit_block(m, b); } }
            f = (*f).prev;
        }
        for &b in (*p).held_blks.iter() { if let Some(b) = b.as_ref() { visit_block(m, b); } }
    }
}

/// One execution context: its value stack and the values it holds.
pub fn visit_ctx<V: RootVisitor<Saruby> + ?Sized>(m: &mut V, c: &mut Ctx) {
    // exact: a slot no frame wrote yet holds nil or a Value alive at the last collection (gc_moving.md 12.2)
    #[cfg(feature = "gc_check")] crate::gc::who::frames(c);
    crate::gc::visit_slots(m, c.live());
    #[cfg(feature = "gc_check")] crate::gc::who::phase("a context's esc_val / errinfo / last_match, or a frame's method entry / block");
    m.visit(&mut c.esc_val); m.visit(&mut c.errinfo); m.visit(&mut c.last_match); m.visit(&mut c.esc_tag_v);
    // running frames' entries (one replaced in its class while it runs is in no class table) and blocks
    // (a caller's stack Block: gc_moving.md 12.4)
    let mut f = c.cur_frame();
    while let Some(fr) = f {
        visit_me(m, fr.me);
        for b in [fr.blk, fr.self_blk()] { if let Some(b) = c.block_ref(b) { visit_block(m, b); } }
        f = c.prev_frame(fr);
    }
    for &b in c.held_blks.iter() { if let Some(b) = c.block_ref(b) { visit_block(m, b); } }
}

/// Feature precise: `f` runs with the caller's stack Block `blk` visited by collections, while it is on no
/// frame (a trace hook before the callee's frame, an allocation for the callee).  Nothing in the default build.
pub fn with_block_held<R>(c: &mut Ctx, blk: impl BlkArg, f: impl FnOnce(&mut Ctx) -> R) -> R {
    let blk = blk.ptr();
    if !crate::gc::PRECISE || blk.is_null() { return f(c); }
    c.held_blks.push(blk);
    let r = f(c);
    c.held_blks.pop();
    r
}

pub fn visit_class<V: EdgeVisitor<Saruby> + ?Sized>(m: &mut V, cd: &mut ClassData) {
    if let Some(n) = &mut cd.name { m.visit(n); }
    m.visit(&mut cd.superclass); m.visit(&mut cd.attached); m.visit(&mut cd.lexical_parent);
    for (_, &me) in cd.mtbl.iter() { visit_me(m, me); }
    for v in cd.consts.values_mut() { m.visit(v); }
    for v in cd.autoload.values_mut() { m.visit(v); }
    if let Some(x) = cd.cx.as_mut() { for r in x.autoloading.iter_mut() { m.visit(&mut r.thread); m.visit(&mut r.value); } }
    for v in cd.cvars.values_mut() { m.visit(v); }
    for v in cd.includes.iter_mut() { m.visit(v); }
    for v in cd.prepends.iter_mut() { m.visit(v); }
    for v in cd.subclasses.iter_mut() { m.visit(v); }
    for v in cd.extended_by.iter_mut() { m.visit(v); }
    // a cache of classes reachable from superclass / includes / prepends: marked by value (a moving
    // collector would drop the cache instead of updating a shared Rc)
    if let Some((_, a)) = cd.ancestors.get_mut() { for &v in a.iter() { let mut x = v; m.visit(&mut x); } }
}

pub fn visit_me<V: EdgeVisitor<Saruby> + ?Sized>(m: &mut V, me: *const MethodEntry) {
    if me.is_null() { return; }
    // SAFETY: entries are leaked Boxes nothing frees; only the Cell is written through the shared reference
    let me = unsafe { &*me };
    for o in [&me.owner, &me.orig_owner] { let mut v = o.get(); m.visit(&mut v); o.set(v); }
    me.body.0.visit_unless(m, NIL);
}

/// Through a shared reference: the Value fields are Cells (a frame's block is borrowed by its caller meanwhile).
pub fn visit_block<V: EdgeVisitor<Saruby> + ?Sized>(m: &mut V, b: &Block) {
    for f in [&b.self_, &b.env, &b.proc_val, &b.defined_class, &b.data] { f.visit(m); }
    // SAFETY: a frame's or a Proc's block points at its outer block while it can run (H4)
    if let Some(ob) = unsafe { b.outer_blk.as_ref() } { ob.proc_val.visit_unless(m, UNDEF); }
    if !b.me.is_null() { visit_me(m, b.me); }
}

// ---- misc helpers --------------------------------------------------------------------------

pub fn sym_value(name: &str) -> Value { Value::sym(intern_str(name)) }
pub fn global_get(name: &str) -> Value { *vm().globals.borrow().get(&intern_str(name)).unwrap_or(&NIL) }
pub fn global_set(name: &str, v: Value) { vm().globals.borrow_mut().insert(intern_str(name), v); }

pub fn intern_value(b: &[u8]) -> Value { Value::sym(intern(b)) }

pub fn current_line(c: &Ctx) -> u32 { unsafe { if c.frame.is_null() { 0 } else { (*c.frame).line() } } }

pub fn the_dispatch_type_check(_f: DispatchFn) {}
