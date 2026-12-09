# Moving collectors for ASTrust / saruby: precise roots, `copy`, `copy_gen`

2026-11-25.  Design (phase 0) and the first slice of phase 1.  Trial record:
`~/ruby/src/trials/2026-11-25-astrust-moving-gc/`.

Goal: `make GC=copy` (Cheney semi-space) and `make GC=copy_gen` (two generations, N-survive,
remembered set, write barrier) in `sample/saruby`, as **fully moving** collectors with **precise
roots**: no conservative scan of machine stacks, no pinning driven by stack words.  The reference
is ASTro (`~/ruby/astro/docs/gc_runtime.md` §2.4 / §2.5, `runtime/precise_gc/`) and the rooting
discipline of `~/ruby/astro/sample/koruby_precise/docs/rooting_guide.md`, which made a C Ruby run
under a moving collector.  The framework side (`runtime/gc`, `docs/gc.md`) already has what a
moving backend needs (`MOVING`, edges as `&mut Ref` slots, `from_object`, `pin`, `barrier` /
`store`); what blocks it is saruby's code, listed in `docs/gc.md` "What still blocks precise roots
or a moving backend".  This document says how each item is resolved, in what order, and at what cost.

Contents: 1 the end state · 2 the rooting discipline · 3 making each kind of root precise ·
4 the heap: moving space and non-moving space · 5 address-as-identity · 6 backend `copy` ·
7 backend `copy_gen` and the write barrier · 8 the blocker list, item by item · 9 migration order,
cost, validation · 10 fallback: mostly-copying · 11 phase 1 slice (what is implemented now) · 12 phase 1e ·
13 `copy` as implemented · 14 `copy_gen` as implemented, the barrier contract and the plan for saruby's stores.

## 1. The end state

* Roots are exact: the VM value stacks up to each context's `sp`, the frame chain (`Frame` records
  and the `Block`s they point at), parks (section 2.3), the `Vm` tables, and the payloads of heap
  objects (`scan_edges`).  `GcLang::AMBIGUOUS_ROOTS = false`; `stack::with_current_stack` is no
  longer called; a suspended fiber's machine stack holds no Value the collector needs.
* Every heap object in the moving space can change address at any GC point.  A GC point is any
  call that can allocate from the GC heap or run Ruby code (section 2.1).
* Objects of a few kinds live in a non-moving space chosen at allocation (section 4): classes and
  modules, and the values AST nodes and baked AOT code hold by address.  That space is collected by
  mark-sweep inside the copying collection.  It is a choice by kind, not pinning by stack words.
* Payloads stay Rust-owned (`Vec`, `Box`): only the fixed-size `RObj` slot moves (a bitwise copy;
  the payload pointer travels with it).  Dead objects still need `finalize` (section 6.3).
* The default build (`make`, marksweep, conservative) is unchanged until a measurement shows the
  precise discipline costs ≤ 0.3 % per benchmark; until then the precise parts that cost
  instructions are compiled only into precise builds (cargo feature `precise`, implied by
  `GC=copy` / `GC=copy_gen`).  The parts that cost nothing (types, roots visited at GC time) are
  in every build.

## 2. The rooting discipline (Rust form of koruby_precise's)

### 2.1 What moves, what is a GC point

* A *moving handle* is a heap `Value` in the moving space.  Immediates (Fixnum, flonum, static
  Symbol, nil/true/false, UNDEF) never move; non-moving-space objects (section 4) never move.
  Code cannot tell a non-moving object from a moving one by looking, so the rule treats every heap
  Value as moving, except where the type says otherwise (a `Value` known to be a class).
* A *GC point*: `gc::alloc*` and everything that can reach it (`str_new*`, `ary_new*`, `hash_new`,
  `float_new`, `big_to_value`, `intern` of a dynamic symbol, `singleton_class`, ...), `funcall`,
  `yield` / block calls, `raise` (builds a backtrace), `inspect` / `to_s` / `eql?` / `hash` of
  arbitrary objects, `const_get` with autoload, `require`.  Not GC points: reading bodies, Rust
  heap growth (`Vec::push`), `malloc_increase` (it only accounts; the collection waits for the next
  allocation).
* In Rust every GC point takes `&mut Ctx` (safe_heap.md made that true for allocation; every
  `funcall` / `yield` path takes it already).  The converse is not true (`ary_push` takes `&mut Ctx`
  and never collects), which the compile-time help below accepts as over-approximation.

### 2.2 Where roots live

As in koruby_precise, heap values that must survive a GC point live in **slots the collector
visits**: value-stack slots below `sp`, frame records, parks.  A Rust local holding a moving handle
is valid until the next GC point and stale after it.  Rules (numbered as koruby's idioms):

* **A. Re-read from the slot.**  `self` and the arguments of a call are staged in value-stack
  slots below `sp` (`funcall_flags_raw` / `stage`: "the staged originals stay below sp").  After a
  GC point, read them again from the slot; return the re-read value, not the entry-time local.
* **B. Helpers take slots, not values, when they allocate.**  koruby's "helper は VALUE * で受ける":
  a helper that allocates and then uses an input takes `&Slot` (`Cell<Value>`, `src/slots.rs`) and
  re-reads it after its allocation.  A helper that allocates first and uses its inputs only to build
  the new body may take values: the body passed to `alloc` is a root during the call (`pending`).
* **C. Park.**  Values without a slot (an intermediate result, a cursor, a value read from a payload)
  are parked across a GC point in value-stack slots taken by a **scope**: `c.park(n, |c, p| ...)`
  reserves n slots above `sp`, initialized to nil, runs the closure, and restores `sp` on every exit
  (the closure's return, `?`, unwinding).  This is koruby's frame park (IDIOM C) with value-stack
  slots instead of two frame fields: there is no fixed limit of two.
* **E. Re-fetch from a stable container** each time (a constant table, the receiver's ivar).

Why the park is not koruby's forbidden IDIOM B ("bump `c->sp_top`"): koruby forbade writing the root
top because two sources of truth (the threaded `sp` and `c->sp_top`) went out of sync — a caller bumped
it, an inner helper reset it, the caller's slot fell out of the scan.  In saruby `Ctx.sp` is the single
source of truth (there is no separate scan top: `Ctx::live()` is `[0, sp)`), and the rule that makes
it safe is structural: `sp` is moved only by LIFO scopes — call staging (`stage` / `at_entry` /
`enter`), whose callers restore it, and `park`.  `sp_reset(mark)` with a mark taken by someone else is
the koruby bug; phase 1 audits its 85 call sites (`grep -n 'sp_reset\|set_sp'`) and phase 2 makes the
raw setters private to `stack.rs` / `vm.rs`, so builtins can only park.  koruby's P1 bug ("yield
restores sp_top to the call level and drops the park") needs a yield that runs the block below the
parking scope.  Whether any saruby yield path does (a block whose env frame is reused below the
current `sp`) is not established; it is a hypothesis to test, and the distinguishing observation is
a park read after a yield under STRESS + CHECK (phase 1a does this in `filter_in_place` / `uniq_ary`,
which park across `yield1`).

### 2.3 Compile-time help

Rust can make part of the discipline a borrow error, in the way safe_heap.md made "a body
reference held across a GC point" one:

* **Body references** (`c.ary(v) -> &[Value]`, `c.hash_mut(v)`) already borrow `c`; they cannot
  live across a GC point.  With a moving collector this is also what keeps them from pointing into a
  from-space slot.  Done (safe_heap.md waves 1-4).
* **Parked slots are branded.**  `c.park(n, |c, p: Park<'s>| ...)` is `for<'s>`: a `Park<'s>` and the
  `PSlot<'s>` handles it gives cannot leave the closure, so a slot cannot be used after the scope
  returned its slots (which would read a stale Value above `sp`).  Slots are `Cell`s: reading one
  needs no borrow of `c`, so `p.get(i)` after a GC point is fine — that is the point of a slot.
* **Local values carry a borrow.**  `c.local(v) -> Local<'_>` (a `Value` with a `PhantomData<&Ctx>`):
  a `Local` is dead at the next `&mut Ctx` call (any GC point), so "used after a GC point" is E0502.
  Method syntax keeps passing it ergonomic: `c.ary_push(a.v(), x.v())` evaluates the arguments under
  the two-phase reservation of `c`; using `a` again on the next line is the error.  A converted file
  binds heap values as `Local` (or parks them); `heap_audit.rb` gains a column counting `let` bindings
  of type `Value` in converted files that are not immediately consumed — a lint, not a proof.
* **What cannot be expressed.**  `Value` itself is `Copy` and has no lifetime; a raw `Value` in a
  local across `&mut Ctx` compiles.  Making `Value` lifetime-branded everywhere (`Value<'gc>`, the
  gc-arena model) would make the whole discipline a type error, at the cost of touching every one of
  ~90k lines; it is the long-term option, not the plan.  The enforcement is the runtime gate, as in
  ASTro: **STRESS + PURGE** (2.5) turns every stale use into a deterministic crash, and the compile-time
  pieces reduce how many such crashes there are to find.
* **Handles** (a table of indirections) are used only at the external boundary: values held by
  foreign code (none today; C extensions if ever) — as koruby's c_ext_api_design.md.

### 2.4 Values in Rust heap buffers

`args.to_vec()`, `collect::<Vec<Value>>()`, a `Vec<Value>` built in a loop and used after a call:
invisible to any scan (koruby's "libc shadow buffers", its `ary_concat` bug).  Each is rewritten to one
of: index iteration re-reading the source slot each step (CRuby's own iteration, and usually the
CRuby-compatible behaviour for a source mutated by the block), a Ruby Array parked in a slot (one
allocation), or a park of n slots (`c.park(n, ...)` copying the values in).  The inventory is in
section 8.

### 2.5 Validation: STRESS + PURGE, and before that CHECK

* **STRESS**: `SARUBY_GC_STRESS=1` / `GC.stress = true` — a collection at every allocation (exists).
* **PURGE** (with `GC=copy`): every collection `mprotect`s the from-space pages `PROT_NONE` and
  keeps them out of reuse for a quarantine budget (round robin, as ASTro's `BARUBY_GC_PURGE`); any
  stale handle use faults at once, whether or not the object is alive elsewhere.
* **CHECK** (phase 1, before `copy` exists; `make FEATURES=gc_check`, marksweep): freed slots are
  quarantined (not reused for a number of collections) and poisoned (`klass` points at a
  `PROT_NONE` page, the body is `Free`), and the conservative machine-stack scan is limited to the
  frames outside precise zones (section 11).  It catches a missed root whose object has no other
  reference (it is freed and the next use faults); it cannot catch a stale handle to an object that
  is still alive elsewhere — only a moving collector can.  It is the gate for converting code before
  the copy backend exists, and a harness check: a deliberately unrooted value must crash under it.
* **Audit build** (later): koruby's RESULT-audit — a logical GC clock ticked at every GC point, values
  stamped when read from a slot, a debug assertion when a value read before the last tick is stored
  into a heap object or a root.  Names the file:line instead of the far-away fault.

## 3. Making each kind of root precise

| root today (ambiguous) | precise form | cost on hot paths |
|---|---|---|
| machine stack: cfunc locals (`fn(&mut Ctx, Value, &[Value], Blk)`) | cfunc ABI `fn(&mut Ctx, Args<'_>, Blk) -> RV` with `Args { base: Stk, argc }`: recv and args are re-read from the staged slots (idiom A); the `&[Value]` copy made by `with_args` goes away (it saves work). Interim: converted cfuncs on the old ABI park their recv/args at entry (section 11). | ABI change: none or negative (no copy). Converted bodies: a re-read per GC point (one load). |
| machine stack: generated node code (`@child` values in Rust locals) | `child_storage_stmt` / `child_storage_expr` overridden in `saruby_gen.rb`: `@child` values go to frame temp slots `fp[base + i]` (ASTroGen's hook exists for this). Only operands evaluated before another child that can GC need it; immediates-only nodes (most Integer arithmetic after specialization) can keep registers when the generator can prove the earlier child is immediate. | a store + load per child; measured before enabling in the default build; under feature `precise` otherwise. |
| machine stack: `Block` / `Frame` structs | walk the frame chain from `c.frame` (and each suspended fiber's `Ctx`): per frame `visit_block(frame.blk)`, `visit_me(frame.me)`; `Block.outer_blk` points at a block reachable the same way. `Frame.fp` points into the value stack (already a root). | GC time only. |
| VM value stacks (ambiguous: slots below `sp` no frame wrote yet hold stale words) | exact: every slot in `[0, sp)` holds a valid Value. `enter` / `enter_base` already nil-fill parameters' tails in most paths (`nil_fill`); the remaining gaps are frames whose temp slots are written lazily. Either nil-fill them at entry or record each frame's written extent. | nil-fill of temps: a few stores per call; measured (the frame sizes are small). |
| Rust heap buffers | section 2.4 | none (rewrites at the sites). |
| statics / thread_locals holding Values (`TOP_WRAPPER`, `CATCH_TAGS`, `LOADING`, `PRIVATE_REF`, `ORIG_ERR`, `ZSUPER_OWNER`, `BI_ME`, ...) | visited from `vm::visit_roots` (or moved into `Vm` fields that are) | GC time only. |
| `RData` payloads | every `RData::visit` covers every Value field (inventory, section 8) | GC time only. |
| `MethodEntry` / `Cref` (Box, outside the heap) | visited precisely already (`visit_me`, `crefs`); the `*const` → `*mut` cast becomes a `Cell<Value>` field so the write through a shared pointer is sound | none. |

## 4. The heap: moving space and non-moving space

Allocation sites choose the space by kind (`gc::alloc_fixed(c, klass, body)` vs `gc::alloc`), decided
statically at the call site, so the fast path of ordinary allocation is unchanged.

**Non-moving space** (mark-sweep inside the copying collection, like many production VMs' "immortal" or
"large object" spaces):

* **Classes, modules, singleton classes, iclasses** (`Body::Class`).  Their addresses are in
  `CallCache.klass` / `spec_klass`, `IvarCache.klass`, `KindMemo`, method-cache keys, `cd.ancestors`
  (an `Rc<Vec<Value>>` shared between classes), and baked AOT code compares receiver classes with
  constants.  Updating all of those after every move would be a hot-path invalidation (or a walk of
  every node and every AOT patch); classes are a small, long-lived population (below), which is
  what a non-moving space is for.  CRuby moves classes and updates caches; we choose not to.
* **Values held by AST nodes**: frozen literals (`srb_fstr`, `frozen_lits`), regexp literals, Range
  literals, Bignum literals (`LitCache.v`), `node_values`, `ConstCache.val` targets are arbitrary
  objects — for those the cache is reset on move instead (section 5), because a constant can hold any
  object.  Literals are allocated by the node's first execution (`srb_*_lit`), so the site knows.
  In saruby the site makes the object as usual and `gc::fixed` copies it into the non-moving space once,
  before anything else has its address (13.4).
* **Dynamic Symbols' backing strings** (`sym_names`): read from nodes by `Symbol#name` caching.
  (Symbol#to_proc's Procs, `symproc_cache`, stay in the moving space: only the visited cache holds them.)
* **Encoding objects** (`Vm.enc_objs`, indexed by encoding id; rooted through `pinned`): a fixed, small
  set read by index on hot paths.  The tables that copy class or Encoding addresses (`enc_objs`,
  `inline_builtin` `BI_ME`, thousands of entries) are not visited as roots: they hold classes and Encodings
  rooted elsewhere, and with both non-moving the copies stay valid.  (An earlier note here blamed BI_ME's
  visit for a str +2.3 % instruction rise; removing it changed nothing, so that was wrong; see the trial README.)
* Possibly later: large payload owners if a size class is added; Data objects whose payload is
  shared with the OS (none moves today: payloads are Boxes, only the slot moves).

**Cost.**  Fragmentation: non-moving pages are swept, free slots are reused by later fixed
allocations only (a free list per space).  Classes and modules: 118 after boot
(`ObjectSpace.each_object(Module).count` under `-e`, 2026-11-25), growing with the program (singleton
classes); each `RObj` is 56 bytes.  Literals are bounded by source size.  Collection: the
copying collector marks non-moving objects when it reaches them (a mark bit, no copy) and scans their
edges (the edges are rewritten, the object stays); after evacuation the non-moving pages are swept
(finalize the unmarked).

## 5. Address as identity

| use | resolution |
|---|---|
| `gen_ivars` keyed by address (`vm.rs ivar_set_raw`, `gc.rs visit_gen_ivars` / `forget`) | rekey on move: `GcLang::moved(from, to)` (new hook, called by a moving backend after copying an object whose flags have `FL_EXIVAR`); the flag test is on the copied header word, the common object pays one test per copy. Alternative: move the ivars into the object (an `IvBuf` slot in the body for kinds that have room); not needed for correctness. |
| `object_ids` keyed by address (`vm::object_id`) | rekey on move (`FL_HAS_ID`, same hook). The id is a counter, so it does not change. `ObjectSpace._id2ref` uses the reverse map, keyed by id: unchanged. |
| objspace allocation tracer keyed by address (`FL_TRACED`) | rekey on move (same hook). |
| `Object#hash` / `Kernel#hash`, identity tables (`hash.rs identity_hash`, `hash_of_obj` kernel case, `kernel.rs:911`) | the hash must not change when the object moves: derive it from the object id (`object_id(v)`, which then rekeys) — CRuby's approach since compaction. Cost: a table lookup per identity hash of an object that has no id yet; cached by the `FL_HAS_ID` flag test. Identity hash tables then need no rehash. |
| `recursive_guard` (`(u64 addr, Sym)` across `inspect`) | store Values and visit them as roots (a `Vec<(Value, Sym)>` in `Vm`, visited by `visit_roots`). |
| marshal `Dumper.objs: HashMap<u64, usize>`, ractor `seen` / `rec` | key by object id (`object_id`) or keep the objects in a Ruby identity Hash parked in a slot (the Hash's identity hash is then id-based). |
| `CallCache.klass`, `IvarCache.klass`, `KindMemo`, `spec_klass`, method cache keys, AOT receiver checks | classes are in the non-moving space (section 4). |
| `ConstCache.val`, `LitCache.v` | `LitCache` targets are allocated in the non-moving space (section 4). `ConstCache.val`: the cache stores the Value in a visited slot (the caches are reachable from the node tree: a list of live `ConstCache`s visited by `visit_roots`, like `node_values`), so the collector updates it. |
| `node_values` / `frozen_lits` / `symproc_cache` copies inside nodes | the referents are non-moving (section 4); the tables stay roots. |
| `data_free_hooks: Vec<fn(*mut RObj)>` | no user (it is never pushed); remove. |
| `inspect`'s `0x...` addresses | change after a move, as in CRuby with compaction; nothing depends on them. |

### 5.1 `GcLang::moved`: the rekey hook (spec for the copy backends)

Done on the saruby side (address-keyed tables C1–C3 and after): identity hashes, `Kernel#hash`, `Method#hash`,
the blop wait keys and pack `p` / `P` come from the object id; the recursion guard holds Values; Marshal.dump's
link table, Ractor.make_shareable's seen set and the Ractor deep copy / move record table are `addrtab::AddrTable`s
(keys in a parked Array, the map rebuilt when `gc::collections()` has advanced under a `MOVING` backend).  What is
left keyed by address are three side tables, all keyed by the object's address and flagged in its header:

| table | flag | entry |
|---|---|---|
| `Vm.gen_ivars` | `FL_EXIVAR` | the generic ivars of a non-`Object` |
| `Vm.object_ids` | `FL_HAS_ID` | address → id (the id never changes; `_id2ref` looks up by id) |
| objspace tracer `TABLE` | `FL_TRACED` | allocation site |

The hook (runtime/gc/mod.rs):

* `fn wants_moved(obj: &Obj) -> bool`: the backend tests it on each object it copies, on the copied header.
  saruby: `flags & (FL_EXIVAR | FL_TRACED | FL_HAS_ID) != 0`, the same test as `gc.rs finalize` / `forget`.
* `fn moved(&mut self, from: NonNull<Obj>, to: &mut Obj)`: for each table the flags name, remove the entry at
  `from` and insert it at `to`.  Default: nothing (non-moving backends never call it).

Contract:

1. Called once per copy, at copy time (6.2 step 2/3), before `to` is scanned and before any finalization.  So when
   `finalize` / `forget` later runs on the dead objects of from-space, the entries left at from-space addresses
   are exactly the dead objects' own.
2. It must not allocate, run Ruby code or touch other heap objects; `from` is an address only (its first word
   holds the forwarding pointer).
3. No `to` address may still carry an entry: a copy only goes to a page whose earlier occupants were finalized
   (fresh or recycled pool pages; never a pinned page that still holds unfinalized dead objects).
4. A non-moved object (non-moving space, pinned page) keeps its entries; nothing is called for it.
5. The weak tables need no hook: their stored hashes are id-based, and `sweep_weak`'s `alive(&mut key)` rewrites
   a forwarded key in place.  AddrTable needs only `MOVING = true` and `collections()` advancing once per
   collection.

Implemented by the copy-backend work (`gc.rs rekey`, branch of phase 2); `copy_gen` (phase 3) calls it for the
nursery-to-old copy too.

## 6. Backend `copy`

`runtime/gc/copy.rs`.  Cheney semi-space over pages, as ASTro's `gc_copy.c` but on 64 KiB pages
(`pages.rs`) rather than two 64 GiB reservations, so that from-space pages can be returned to the pool
one by one and PURGE can protect them individually.

### 6.1 Layout and allocation

* Pages of fixed-size `RObj` slots.  Moving space: the pages of the current semi-space; non-moving
  space: its own pages with a free list (mark-sweep).
* Allocation: a bump pointer `top..end` in the current to-space page; the fast path is one compare
  and one add (it replaces marksweep's free-list pop: a load and a dependent store).  The slow path
  takes the next page from the pool, or collects.
* Trigger: allocated-since-GC > max(32 pages, 2 × live after the last GC) (heap ≈ 3× live, as
  marksweep's policy), or external memory over its limit (same `account_external` rule).

### 6.2 Collection

1. All pages of the moving space become from-space; to-space pages come from the pool (or are added).
2. Roots: `lang.visit_roots(&mut Forwarder)`, then the pending object's edges.  `visit(slot)`: if
   the referent is in from-space: forwarded → write the forwarding address; else copy the `RObj`
   (`ptr::copy_nonoverlapping`, 56 bytes) to to-space, set FORWARDED in the old header, store the
   new address in the old slot's first non-header word (the forwarding overlay), write the new
   reference.  If the referent is non-moving: set its mark bit and push it on a grey stack.
   `visit_ambiguous` is a compile-time refusal (`AMBIGUOUS_ROOTS = false`).
3. Cheney loop: a scan cursor over to-space pages calls `lang.scan_edges` on each copied object,
   interleaved with draining the non-moving grey stack, until both are exhausted.
4. `lang.sweep_weak` with `alive(slot)`: forwarded → rewrite and true; non-moving marked → true;
   from-space not forwarded → false.
5. `GcLang::moved(from, to)` for the objects whose flags ask for it (section 5), run during step 2/3
   at copy time so that side tables are rekeyed before their owners are scanned.
6. Finalization (6.3), then from-space pages go back to the pool (PURGE: to quarantine, `PROT_NONE`).
7. Non-moving pages are swept (unmarked → finalize, onto the free list).

### 6.3 Finalization in a copying collector

Payloads are Rust-owned, so a dead object must be finalized: a copying collector that never looks at
the dead would leak every `Vec`.  Options, in order of cost:

* sweep the from-space pages before releasing them (O(from-space), the cost marksweep pays anyway);
* skip the dead objects that own nothing (`owns_nothing` in `gc.rs`: small arrays, strings, floats,
  ranges — the bulk of short-lived objects) with a per-page count of "objects allocated with a payload"
  kept at allocation (one add on the slow path of payload-owning constructors, which already call the
  system allocator); a page whose count is zero is released without a walk.

ASTro does not need this (its payloads are GC objects); it is the price of Rust-owned payloads, and
the reason the gain of `copy` here is compaction and bump allocation rather than "touch only the live".
Moving payloads into the GC heap (a variable-size allocation API, `docs/gc.md` "What is not there yet")
removes it and is out of scope.

## 7. Backend `copy_gen` and the write barrier

(The sketch of 2026-11-25.  The backend as implemented, its policy and the barrier plan: section 14.)

`runtime/gc/copy_gen.rs`.  ASTro's §2.5 shape on pages: a nursery (two semi-spaces of 16 MiB of
pages), a tenured space (copying, major collections only), `PROMOTE_AGE = 3` (an age in the header,
incremented on each survival), a remembered set of tenured objects that may refer to the nursery
(a flat Vec with a header bit "remembered", overflow → heap walk), non-moving space as in `copy`
(always "old": its objects can be remembered).

* **Minor**: roots + remembered set → copy nursery survivors (age < 3 → nursery to-space, else
  tenured); a tenured object that still refers to the nursery after its scan stays remembered.
* **Major**: as `copy` over nursery + tenured.
* **Write barrier**: `Gc::store(holder, slot, v)` / `barrier_holder(holder)`: if holder is old and
  `v` young and holder not remembered → remember.  Hot path: two header-bit tests (holder old, holder
  not remembered) and a range test on `v`.

**Barrier insertion.**  Every store of a heap reference into a heap object (or into a payload it owns)
goes through `gc::store` or is followed by `gc::barrier_holder`.  Store sites by body kind: Array
elements (`AVec` writes: `ary_push`, `ary_set`, `splice`, sort in place, `replace`...), Hash entries
(`RHash` insert / update / default / default_proc / rehash), ivars (`IvBuf` writes, `ivar_set_raw`,
`gen_ivars`), `Range` (`range_set`), `Proc` / `Env` (closure variable writes — the hottest: `node_dvar_set`
into a heap env), `Method` objects, `ClassData` tables (consts, cvars, mtbl owners, includes...),
every `RData` payload that holds Values (37 impls; e.g. `Enumerator`, `Struct`-like Data, `MatchData`,
fibers' `prev` / `resuming`), and the hidden Arrays used as tables.  Bulk writes (`Vec::extend`,
`clone`) use `barrier_holder` once.

**Audit (the wb_audit equivalent).**  ASTro made heap-pointer fields `const` under `ARO_GC_WB_AUDIT`
so a store that bypasses `ARO_STORE` is a compile error.  The Rust form: payload Value fields become a
`Member` type (`#[repr(transparent)] struct Member(Value)`) with `get()` and no `set` / `DerefMut`; the
only writer is `c.store(holder, &mut Member, v)` (or a bulk writer that calls `barrier_holder`).
Conversion is mechanical per body kind; the compiler lists every remaining direct write.  Runtime
cross-check (debug builds): at each minor collection, walk the old space and assert that every
old→young edge's holder is remembered (catches a barrier on the wrong holder).  ASTro's other layer,
PURGE, applies unchanged.  Cost: the barrier's two tests per store of a heap reference; measured on
array-heavy and closure-heavy benches before `copy_gen` is offered (the default build never has it:
the backend's `barrier` is empty and inlined away).

## 8. The blocker list (docs/gc.md), item by item

Precise roots:

| blocker | resolution | where |
|---|---|---|
| Values in Rust locals across allocations (cfunc signature, builtins, rt.rs) | discipline A/B/C/E (section 2), cfunc ABI `Args`, converted file by file under the gate | 2, 3, 9 |
| generated code keeps `@child` in Rust locals | `child_storage_*` overrides in `saruby_gen.rb`, feature `precise` until measured | 3 |
| `Block` / `Frame` on the machine stack | frame-chain walk; `Block`s reached from frames and Procs | 3 |
| value stacks scanned ambiguously (stale slots below `sp`) | nil-fill or per-frame extents; then `visit` instead of `visit_ambiguous` | 3 |
| Values copied into Rust heap buffers (`args.to_vec()`, `fiber_main`) | rewrite per site (2.4); inventory below | 2.4 |

Moving backend:

| blocker | resolution |
|---|---|
| `&'static mut` accessors in `object.rs` | already gone from converted files (heap_audit); the remaining call sites (`heap_audit.rb`, 498 at the fourth wave, fewer now) are converted before their files are declared precise. A body reference can then never outlive a GC point (borrow error). |
| addresses as identity | section 5 |
| raw class / object addresses in AST nodes | non-moving space for classes and literals; `ConstCache` slots visited (section 5) |
| `MethodEntry` / `Cref` visited through `*const` cast to `*mut` | visited as now (they are updated in place); fields become `Cell<Value>` so the write is sound |
| sweep runs `Drop` | finalize from-space as in 6.3 (cost noted); variable-size allocation out of scope |
| `Value` nil = 0x04, zeroed memory invalid | not a blocker: `alloc` takes a complete object (unchanged); to-space slots are written by copy |
| no store goes through the write barrier | `copy_gen` only: section 7 (Member type + audit) |

Inventory of hidden Value slots (statics, `RData` payloads, Rust buffers): see the trial README
(`~/ruby/src/trials/2026-11-25-astrust-moving-gc/README.md`, "Inventory"), produced by a read-only
audit of the tree at 83bb8bf; it is the work list of phase 1 and is kept there, not here, because it
shrinks with every converted file.

## 9. Migration order, cost, validation

1. **Phase 1a — the slice (this commit set).**  Precise zones + CHECK mode in the marksweep backend
   (section 11) and one converted builtin group, gated by STRESS + CHECK with the conservative scan off
   inside the zones.  Default build untouched (features off).
2. **Phase 1b — roots that cost nothing at run time**: statics and thread_locals into `visit_roots`;
   `RData::visit` completeness; frame-chain walk (visiting Blocks precisely, in addition to the stack
   scan); `MethodEntry` / `Cref` fields as Cells; `data_free_hooks` removed.  All in the default build:
   they only add work at GC time (a few hundred words).
3. **Phase 1c — cfunc ABI** `Args` (mechanical; the `with_args` copy disappears).  Measure (expected
   neutral or better).
4. **Phase 1d — convert builtins file by file** (the order of safe_heap.md's waves: array, hash,
   string, range/struct/enumerable, ...), each under the gate with its zone precise.  Values in Rust
   buffers are fixed in the same pass.
5. **Phase 1e — value stacks exact and node `@child` storage** (`saruby_gen.rb`), measured; under
   feature `precise` if over budget.  Then the main loop's zone becomes precise: the conservative scan
   is gone in precise builds (`AMBIGUOUS_ROOTS = false` for `Saruby` under `precise`).
6. **Phase 2 — `copy`** (section 6), non-moving space (section 4), identity fixes (section 5).  Gate:
   t/hand per-file outputs equal to the default build, STRESS + PURGE on the subset, reuse /
   aot_fork tests, AOT vs `--plain`.
7. **Phase 3 — `copy_gen`** (section 7) with the Member-type audit.

Expected hot-path costs: the cfunc ABI change and frame walk: none; `@child` slot storage: one store and
one load per child operand that is held across a sibling (to measure; koruby_precise pays it in every
build, so its numbers give no conservative baseline to compare with); value-stack nil-fill: per call, proportional to
temps; identity hash via object id: a flag test per identity hash; write barrier (copy_gen only): two
tests per heap store.

## 10. Fallback: mostly-copying (Bartlett)

If phase 1 stalls with a residue of unconverted code, `copy` can still run as a mostly-copying
collector: the residue's frames form conservative zones (section 11), objects designated by words in
those zones stay in place (their page is retained), everything else is copied.  Because conservative
zones can be discovered during tracing (a suspended fiber's stack), such a collector needs a mark pass
before evacuation (mark → evacuate → sweep), roughly twice the tracing of Cheney.  It is an intermediate
step only; the goal stays full moving with no stack-driven pinning.

## 11. Phase 1 slice: precise zones and CHECK (implemented)

* `gc::precise(c, |c| ...)` (sample/saruby/src/gc.rs) marks the frames it runs as a *precise zone*:
  `#[inline(never)]`, it spills the callee-saved registers into its own frame and records that address
  as a fence on a per-stack zone list.  `gc::conservative(c, |c| ...)` opens a conservative zone inside
  a precise one (converted code calling code that is not converted, e.g. `funcall`).  The ambiguous scan
  of the running stack (`GcLang::visit_roots`) covers only the conservative segments: from the stack
  top to the first fence, and from each `conservative` fence to the next `precise` one.  The register
  dump at each fence keeps the values the outer (conservative) frames had in callee-saved registers.
  Scanning less is the point: what converted code holds in Rust locals is not a root.
* CHECK (`make FEATURES=gc_check`): the backend is `MarkSweep<Saruby, true>`; freed slots are
  quarantined for `QUARANTINE` collections and poisoned by `GcLang::poison` (saruby: `klass` points at a
  `PROT_NONE` page; the body is `Free`).  The `false` instantiation (every other build) compiles the
  checks out.
* The converted group and its results: the trial README.
* Cost trap found while adding GC-time-only roots (session 3): `gc::alloc_with_by`'s `move || RObj {..}` closure is
  called on both branches of the allocation fast path.  When LLVM outlines it on the cold branch, the closure's captures
  must be in memory, and their stores get hoisted above the free-list test (5 stores per String literal: str +1.4 %),
  although the visitors that tipped the decision never run on that path.  The fix that goes with the root work: `#[inline(always)]` on that closure.
  Calling `make()` once before the branch (as MarkBitmap does) or passing the closure to a cold shim are both far worse
  (store-forwarding stalls; up to +28 %).  A change that only adds GC-time work can still move instruction counts by
  ±0.5 % through register allocation (closures, `make_env`): measure every root addition against the 21 benches.

## 12. Phase 1e: the value stacks exact, parks checked, Frame.blk, `sp` in a register

2026-11-26.  Design before implementation; numbers in the trial README, "Phase 1e".

### 12.1 Where a slot below `sp` can be stale

Every slot is a `Cell<Value>` and stacks start as NIL (`slots_new`, `nil_slots`), so a slot never holds a
word that is not a Value.  What makes the old scan ambiguous is staleness: a slot below `sp` that no one
wrote since it was last above `sp` holds a Value left by a popped frame, whose object may have been freed
(or, with a moving collector, moved) since.  Where `sp` covers slots before they are written:

* call staging: `stage(c, 2 + k)` then the receiver and the arguments are evaluated (GC points) and written
  one by one; `base[1]` (the callee's env slot) is written only by an entry node, never for a cfunc;
* `invoke_block_full` / `yield*`: `set_sp(base, 2 + argc)` after `put`, `base[1]` written by the entry;
* method / block entry: `enter` then nil-fill of `[2 + nparams, nlocals)` with no GC point in between (not stale).

Nil-filling staged areas at `stage` would cost 2 + k stores per call (fib: 3), which is over budget.

### 12.2 The invariant instead: every slot above `sp` is NIL after each collection

At the end of every collection's root scan, each context's slots above `sp` are reset to NIL.  Then at any
GC point every slot of a stack holds either NIL / an immediate, a Value that was below `sp` at the last
collection (so it was a root and is alive, or was updated), or a Value written since (an object allocated or
reachable since the last collection, which nothing could free meanwhile).  So `[0, sp)` is scanned with
`visit`, exactly: a stale slot only retains its object until the next collection, as the conservative scan did,
and a moving collector may update it (it is a valid Value).  Nothing on the hot path changes.

Cost, GC time only: per collection, the running and main contexts and each fiber that ran since the last
collection (a flag set on resume) clear their free part: stores for the first 8192 slots above `sp`, then
`madvise(MADV_DONTNEED)` over the rest of a `nil_slots` mapping (its pages read as NIL again: the mapping is a
private view of a NIL file, `fiber_os.rs`).  A stack not made by `nil_slots` (the fallback when the NIL file
cannot be made) is cleared by stores.  A stack taken back from the pool after a collection is cleared before
reuse (its first `WARM` bytes kept their old contents; `nil_slots_reset` gave back the rest).

What the clear also checks: R3 of stack_raw.rs ("sp is at or above every live slot").  Code that writes a slot
above `sp` and reads it after a GC point now reads NIL (under `gc_check`: a poison Value that faults when used;
the exact scan skips it).  `SARUBY_GC_STRESS` + `gc_check` over t/hand is the gate that finds such code.

### 12.3 Parks and yields (koruby's P1)

Audit (2026-11-26, master 0f77f68): every yield from Rust (`yield_block_raw`, `yield1_raw`, `call_proc_kw_raw`,
`invoke_block_full_raw`) puts the block's frame at `c.top()` and restores `sp` to that base, so it runs above
any park the caller opened; `node_yield` stages at `sp` too.  The one path that places a block frame at a base
taken before the builtin ran is the inline iterator of `node_call_blk` (`inline_iter.rs`): `bb = c.top()` at
the site, then `put_args` resets `sp` to `bb` at every step.  The `*_loop` functions it runs park nothing today
(their state is in Rust locals), so P1 does not happen; a loop converted to park its state would have its park
overwritten by the block's frame.  Check, `gc_check` builds: `park` records its slots' end per stack, and every
move of `sp` downward (`set_sp`, `sp_reset`, `at_entry`) asserts that it stays at or above the innermost live
park of that stack.  This is deterministic (no stress needed) and fires on the koruby P1 pattern.

### 12.4 Frame.blk and Block values (from phase 1b)

Implemented on its own branch (`moving-gc-e1-blk`, independent of 12.2).  A Block a frame points at is either a
Proc payload (visited through the Proc) or a Rust-stack temporary of its caller.  Both are now also visited through
the frame chain of every context (`Frame.blk`, `FrameFull.self_blk`; `visit_ctx`, `visit_main_ctx`).  A moving
collector updates them through the shared pointers frames and callers hold, so Block's Value fields (`self_`,
`env`, `proc_val`, `defined_class`) are `Cell<Value>` and BlockKind's Values (Method, Cfunc data, Proc) moved into
one `data` Cell, as MethodEntry's Bmethod Proc did (f203599).  Block is Clone, not Copy; its clone is a bitwise copy
(one `unsafe`): field by field, LLVM copied the 88 bytes with a dozen narrow moves and closures rose 2.3 % / 4.0 %
instructions.  `block_to_proc`'s write of `proc_val` through a `*const Block` cast to `*mut` became a Cell set.

### 12.5 `Ctx.sp` in a register: measured, not threaded yet

The user's rule (2026-11-26): thread `sp` only for a clear per-benchmark gain on the call-heavy benches at
codegen-units = 1 on sp4; otherwise keep `Ctx.sp`.  Measured on master 0f77f68, sp4 (trial README "Phase 1e"):

* Interpreter (`--plain`): per call, node_call loads `sp` once and stores it at `stage` and at `set_sp`; the method
  entry does one read-modify-write (`sub %r, (ctx)`).  Instruction samples on those instructions: fib 1.00 %,
  method_call 1.40 %, tak 1.58 %, binary_trees 1.81 %, closures 0.17 %, iterators 0.09 % (skid puts up to 5 % more on
  the next instruction).
* Baked code: method_call's loop (about 53 instructions per call, callee compiled in) does 3 `Ctx.sp` accesses per
  call (load at the stage, store at the stage, store at `set_sp`), with no call or GC point between them on the fast
  path.  Samples: method_call 2.65 %, tak 2.44 %, iterators 2.01 %, binary_trees 1.55 %, closures 0.92 %, fib 0.32 %
  (+0.8 - 6 % on the next instruction).
* So threading could remove at most about 3 instructions per call on the baked fast path (about 5.7 % of
  method_call's), and about 1 - 2 % of the interpreter's.  Getting there is not local: the stores can only move to the
  slow paths if every EVAL and every out-of-line call of the generated code carries `sp`, and only the allocation /
  GC-point entries write it into `Ctx` (koruby's "only korb_alloc writes sp_top", enforced by a type: an `Sp` token the
  callee consumes).  That is an ABI change of the generator (`saruby_gen.rb`, every node), not a patch of one path.

Decision for now: `Ctx.sp` stays.  The prototype was not built in this session; the bound above says it is worth
building as its own item (todo 1.5), and the decision is to be made from its sp4 numbers per benchmark.

### 12.6 What still relies on the machine-stack scan

With the value stacks exact, the remaining conservative roots are the machine stacks (the running one and suspended
fibers').  `make FEATURES=gc_check` + `SARUBY_GC_PRECISE_ALL=1` scans neither; with `SARUBY_GC_STRESS=1` what breaks
is what still keeps a Value only in a Rust local: generated node code's `@child` values (phase 1e, 12.7), cfuncs on
the old ABI (phase 1c / 1d), and helpers in rt.rs / vm.rs.  The default build keeps the scan.

### 12.7 `@child` values in slots: under feature `precise` only

`a + b` keeps `a` in a register while `b` (a call) runs; a moving collector needs `a` in a slot.  Storing every
earlier child of a multi-child node in a frame or value-stack slot costs a store and a load per such child: in
fib's `fib(n - 1) + fib(n - 2)` and `n < 2` alone that is about 10 of the ~84 instructions per call of the baked
code (an estimate from the node shapes, not measured), far over 0.3 %.  So it goes under cargo feature `precise` (with `GC=copy`), as section 9 planned; a test that
skips the store for immediates (`if a.is_heap()`) still costs a test and a branch per child.

Implemented in phase 1f (PF-1, trial README "Phase 1f, PF"):

* Generated code: every @child goes into a slot staged above sp when it is evaluated (`child_keep!`), all of them
  are read back after the last one (`child_reread!`), and the slots are released when the node body returns
  (`child_done!` around the EVAL call, astrustgen's `child_eval_pre` / `child_eval_post`).  The body may allocate
  (Hash#[]= dups a String key), so releasing before it (the first version) left the children in registers only.
  Without `precise` the three macros expand to the plain value: the default build's generated code is token for
  token master's.
* Hand-written EVAL bodies and builtins that hold a new object in a local while they allocate: where the default
  build pays for it on a hot path, the slot exists only under `precise` (`gc::Held` for node_dstr,
  `2 + PRECISE as usize` slots in node_hash, `gc::result_slot` / `gc::kept` for map / select); elsewhere a park.
* Reads back after a GC point are done only under `precise` (`gc::kept`); the default build keeps using the
  register copy, which the slot keeps alive.  A moving collector built with `precise` still needs the bodies to
  re-read their children after a GC point; that is not done (the stale-copy class of 12.6, phase 1c).
* Codegen side effects found while measuring (callgrind, then disassembly): a park with its own stage bound
  (`stage_park`) changed node_call's code although node_call has no park (fib --plain +0.63 %, raise_stack_overflow
  now takes its slots itself, `stage_low`); an exception helper inlined into yield_block_raw changed its block
  layout (one jmp more per yield, mapreduce --plain +0.25 %; moved out of line).


## 13. Phase 2: backend `copy` as implemented

`runtime/gc/copy.rs`; `make GC=copy` in sample/saruby (`FEATURES=gc_check` gives the checking variant).  Unit tests with
a toy language: `runtime/gc_test` (`cargo test`).  Trial record: the README's "Phase 2 (copy)".

### 13.1 Heap

* One arena (64 GiB of address space, `MAP_NORESERVE`, readable from the start as ASTro's semispaces: memory is
  taken when a page is first touched; the size is ASTro's `ARO_GC_REGION_VIRT_BYTES`), cut into 64 KiB
  pages of `Obj` slots.  A byte per page, in a table outside the arena, says what the page is: free, moving space of
  this collection (1 or 2, alternating), or non-moving (3).  "Is this address an object of the old space" is one
  subtraction, one shift and one load from a dense table, and never touches heap memory, so it can be asked about an
  ambiguous word that points at a PROT_NONE page.  This replaces section 6's page pool (`pages.rs` with page headers).
* Allocation: bump `top..end` in the last page of the moving space.  The fast path is the compare and the store of
  the object; the slow path (a page is full) accounts the page, tests the threshold and takes a page.
* Non-moving space: pages with a free list each, `alloc_fixed` (`GcBackend` / `Gc`; other backends map it to `alloc`).
  Each page counts its objects and the marks of the collection running (mark bits alternate between two values, so
  survivors are never cleared); slots past a page's extent are not touched until `alloc_fixed` bumps into them.
  saruby allocates `Body::Class` there (`gc::alloc_by` looks at the body it is given, so no call site changed).
* `Gc::pin(obj)` makes the object's page non-moving where it stands: the objects on it keep their addresses, the
  unused tail goes to the non-moving free list.

### 13.2 A collection

1. The moving pages become the old space (the alternating state byte: no pass over the pages).
2. **Pin pass** (only with `GcLang::AMBIGUOUS_ROOTS`): `visit_roots` with a visitor that ignores exact slots and, for
   every ambiguous word that designates an allocated slot of an old-space page, makes that page non-moving
   (`fix_page`).  The words are kept: they are roots.  Then, if `GcLang::owns_ambiguous()`, every object is asked for
   the ambiguous words it owns (`GcLang::scan_ambiguous`: saruby's suspended fibers' machine stacks).  This is
   Bartlett's promotion of a page, done before anything is copied, and without his retention of the page's garbage:
   the objects of a pinned page are marked like any non-moving object, and the unmarked ones are finalized.
3. Trace: `visit_roots` and the pending object with the forwarding visitor (old space: copy and leave a forwarding
   address; non-moving: mark and push), then Cheney's scan of the copies interleaved with the grey stack.
   `GcLang::moved(from, to)` is called for copies whose `wants_moved` is true, before the copy is scanned.
4. `sweep_weak` (`alive` rewrites a weak slot whose referent moved).
5. Old pages: `finalize` what was not forwarded, release the pages (PURGE: one mprotect / madvise per run of
   consecutive pages).  Non-moving pages: a page with as many marks as objects is not walked; one with fewer is walked
   until its dead are finalized; a page with no mark is released.
6. Policy: threshold = max(`threshold_min`, 2 x live bytes).

A slot that holds a reference into a released page is a root the collector was not shown: the forwarding visitor
aborts with the address ("a stale reference").  With PURGE this catches at the next collection what did not fault
in between.

### 13.3 Ambiguous roots under `copy` (temporary)

The machine stack is the only ambiguous root left (12.2).  `copy` runs with it: pages designated by stack words are
pinned by step 2, so a Value in a Rust local stays valid, as under marksweep.  That is the mostly-copying step of
section 10 without its second trace, and it is temporary: `SARUBY_GC_PRECISE_ALL=1` (now also read by `GC=copy`
builds) scans no machine stack, which is the end state, and what breaks under it with `SARUBY_GC_STRESS=1` +
`ASTRO_GC_PURGE=1` is the work list of phases 1c / 1d.  When that list is empty `Saruby::AMBIGUOUS_ROOTS` becomes
false and the pin pass is compiled out; the non-moving space stays.

Cost of the temporary step: a second `visit_roots` per collection, the walk over the heap's objects when a fiber
holds a stack, and every page a stack word points into (typically the youngest) stays non-moving until its objects
die; its holes serve only fixed allocations.

### 13.4 Address as identity (section 5) in saruby

* `gen_ivars`, `object_ids`, the objspace tracer: rekeyed by `GcLang::moved` (flags `FL_EXIVAR | FL_TRACED |
  FL_HAS_ID` on the copy).
* Identity hashes (`hash.rs identity_hash`, `Kernel#hash`'s table hash and `Kernel#hash` itself) go through
  the object id of a heap object under every backend (`vm::object_id`, the address-table audit's C1); immediates hash their bits.
* Literals and other objects nodes hold by address (`LitCache.v` and `node_values`, the `frozen_lits` pool,
  `sym_names`, `enc_objs`): made by the usual allocation at their site, then `gc::fixed(c, v)` moves the fresh
  object into the non-moving space once (body taken out with `mem::replace`, `alloc_fixed`, side tables rekeyed);
  the husk left behind has no class, flags or payload (under gc_check its class is the PROT_NONE poison, so a stale
  use faults; `scan_edges` and `each_object` skip it).  The sites: `rt.rs` `srb_fstr`, `srb_regex_lit`,
  `srb_dregex` (`//o`), `srb_biglit`, `srb_range_lit`, `defined_str`; `String#-@`, marshal `interned_str` (their
  fresh copies), `Symbol#name`, Encoding init.  Each makes the object in the same function and stores it nowhere
  first.  A pool entry `String#-@` registered from a frozen receiver (the receiver itself, held by others) stays movable in
  `frozen_lits` (a visited root); `srb_fstr` gives its node a fixed copy instead (no pinning).  The tables are exact roots (`vm::visit_roots`).  `symproc_cache`'s
  Procs move: only that cache holds them, and a Proc's block holds its own address (`proc_val`), which a copy
  outside a collection would leave stale.  (Until LF, `gc::visit_held_by_address` passed all five tables as
  ambiguous words at each collection, pinning their pages.)
* `ConstCache.val`: (done 2026-12-10) filled caches are listed in `vm.const_caches`, visited by `visit_roots`; no `const_serial` bump per collection.
* Address-keyed tables that live across a GC point (Ractor `seen`, marshal tables...): the builtins audit; the hook
  on the collector's side is `sweep_weak` — `w.alive(&mut slot)` gives a weak slot's new address, and a strong table
  keeps its keys in visited slots and rehashes there (it runs after tracing and before anything is finalized).

### 13.5 Policy, aligned with koruby_precise (`~/ruby/astro/runtime/precise_gc/gc_copy.c`)

| | ASTro `gc_copy.c` | `copy.rs` |
|---|---|---|
| trigger | bytes since GC + external bytes > threshold, tested at each allocation | the same sum, tested when a page fills (every 64 KiB) and when `account_external` passes the threshold |
| threshold | max(`GC_THRESHOLD_MIN`, 2 x live bytes); `GC_THRESHOLD_MIN` is 16 MiB in the source (`#ifndef`), 4 MiB as koruby_precise is built (its Makefile) | the same, with the built value: 4 MiB (user 2026-11-27: follow what koruby actually builds with; 16 MiB until then); live bytes = live slots x slot size |
| `ASTRO_GC_THRESHOLD_MIN` | bytes | the same |
| `ASTRO_GC_STRESS[=N]` | a collection every N-th allocation (1 if absent or not a number) | the same, through `Gc::set_stress` (`SARUBY_GC_STRESS` wins when both are set) |
| `ASTRO_GC_PURGE` | retired semispace PROT_NONE, round robin over the 64 GiB arena | released pages PROT_NONE; reused only after every never-used page of the arena |
| `ASTRO_GC_RELEASE_FROM` | `madvise(DONTNEED)` the retired semispace | the same for released pages |
| large objects (4096 bytes) | malloc'd, non-moving | none: every object is one 56-byte slot, payloads are Rust-owned and counted as external bytes (`malloc_increase`) |
| banner | printed under STRESS / PURGE | only with `ASTRO_GC_BANNER=1` (t/hand compares stderr) |
| GC.disable | grows | grows |

Deliberate differences: no large-object space (nothing is large); "live bytes" does not include payloads (saruby
reports only increases of external memory, not what is live), so with payload-heavy heaps the threshold is lower
than koruby's for the same program; the trigger's 64 KiB granularity.


## 14. Phase 3: backend `copy_gen`

2026-11-27 (GN-1).  `runtime/gc/copy_gen.rs`; `make GC=copy_gen` in sample/saruby (`FEATURES=gc_check` gives the checking
variant).  Tests with the toy language: `runtime/gc_test` (19 of its 43).  Trial record: the README's "Phase 3 (copy_gen)".
This unit is the backend, the barrier contract and the plan for saruby's stores; since B1 (14.6) heap.rs's accessors
run the barrier, but not every store does yet (14.5 says what makes the build correct meanwhile).  Section 7 was the sketch; where they differ, this is
what is implemented.

### 14.1 Heap

The page arena and the non-moving space of `copy` (13.1), now in `runtime/gc/arena.rs` and shared by both backends.
The state byte of a page says: free, young, old (moving), non-moving, and during a collection "being evacuated" or
"pinned by this minor".

* **Young space**: pages filled by allocation (the same bump fast path as `copy`: one compare, the store, one add) and by
  the survivors of a minor that are below the promotion age.  Its size (`young_bytes`) is a number of pages, not a
  reserved region: there is no second semispace kept around, to-space pages come from the pool.
* **Old space**: pages filled by promotion and by majors (a second bump range).  Moving, but only in a major.
* **Non-moving space**: as in `copy` (`alloc_fixed`, pages designated by ambiguous roots).  It is **old**: an
  object allocated there is old at birth and starts in the remembered set (its initializing stores may refer to young
  objects); a minor neither marks nor sweeps it.
* **Header** (the one `GcHeader` word, 32 bits; nothing was added to the object): `copy`'s five bits (forwarded, two
  alternating mark bits, free, quarantined) plus OLD, DIRTY ("in the remembered set"), a mark bit for pages pinned by a
  minor, and 2 bits of age.  The generation is also what the page says, but the barrier reads only the header.
* **Remembered set**: a vector of DIRTY old objects, capped at 2^17 entries as koruby's; past the cap an overflow flag
  makes the next minor walk the old space for DIRTY headers.

### 14.2 Minor collection

1. The young pages become the evacuated space.  With `VERIFY_WB`: first walk the old objects that are not DIRTY and abort
   on an edge into the young space (a store that skipped the barrier).
2. Pin pass (ambiguous roots only, as 13.2): a young page an ambiguous word points into is pinned.  Words owned by
   objects (`scan_ambiguous`: suspended fibers' machine stacks) are asked of the young objects **and of every old
   object**, because an old fiber's stack changes without a barrier; the words of old owners are kept as roots.
   This walk of the whole heap happens only while `owns_ambiguous()` (a fiber holds a stack), and goes with precise roots.
3. Roots, the pending object, then the remembered set: each entry is scanned; if after its scan it still refers to the
   young space it stays (DIRTY), else it leaves the set.  With `remember_all` (14.5) every old object is scanned instead.
4. A young object reached is copied: age < promotion age → young space, age + 1; else → old space, OLD set
   (`GcLang::moved` for both kinds of copy, before the copy is scanned).  Cheney over the young copies; the promoted copies
   are scanned too, and one that still refers to the young space is set DIRTY and remembered (koruby's "GC-internal
   barrier": promotion can create old → young edges no store made).
5. A pinned young page: its reached objects become old **in place** (and are remembered if they refer to young objects),
   the others are finalized in this same minor, and the page joins the non-moving space.  No garbage is retained by the
   pin, as in `copy`.
6. `sweep_weak` (a minor judges only young objects: an old referent is alive), the dead of the evacuated pages are
   finalized, the pages released (PURGE: PROT_NONE).
7. Policy (14.4): adaptive promotion age, resize of the young space.

**Objects the barrier cannot cover** call `RootVisitor::keep_remembered()` from their `scan_edges`: a weak table (its weak
slots are not visited, so "still refers to young" cannot be seen) and, on the saruby side later, anything written
without the barrier by nature (a fiber's stacks).  Such an object is in the remembered set whenever it is old, across
majors too, so every minor scans it and `sweep_weak` sees it.  Without this an old WeakMap, or saruby's finalizer table,
would keep the address of a young object a minor freed.

### 14.3 Major collection

`copy`'s collection (13.2) with the young and old pages together as the evacuated space: everything reached is copied to
fresh old pages, the non-moving space is marked and swept (a marked object loses DIRTY), pinning as in `copy`.  Afterwards
the young space is empty and the remembered set holds only the `keep_remembered` objects.  `GC.start` is a major;
`GC.start(full_mark: false)` (`Gc::collect_minor`) a minor.

### 14.4 Policy, next to koruby's

Values read from `~/ruby/astro/runtime/precise_gc/gc_copy_gen.c`, `gc.h` and `sample/koruby_precise/Makefile` at ASTro
91d4f0dc1.  Rule (user 2026-11-27): our defaults are what koruby is **built** with, not its source defaults.

| | koruby source | koruby as built (Makefile) | ours | why different |
|---|---|---|---|---|
| promotion age `PROMOTE_AGE` | 3 (promoted at the 4th survival) | same | 3 | |
| adaptive age | judged when a minor found the young ≥ half full; kept/used implies survival rate s > 0.6 → age − 1 (min 0); s < 0.4 → back to 3; off under stress | same | same formulas; not switched off under stress, but a stress minor never finds the young half full | the backend does not know about stress (it is `Control`'s) |
| young size | `ARO_GC_YOUNG_MB` 16 MiB | `GC_YOUNG_MB ?= 8` → 8 MiB | 8 MiB | built value |
| `ARO_GC_YOUNG_INIT_MB` | initial young size | | same | |
| young resize | double while kept > young/4 (`ARO_GC_YOUNG_GROW`); halve after 8 minors in a row (`_SHRINK_N`) that kept < young/16 (`_SHRINK`), never below the initial size; `ARO_GC_YOUNG_FIXED` | same | same | |
| `ARO_GC_YOUNG_LOG` | one line per collection on stderr | | same line format | |
| major threshold | `MAJOR_THRESHOLD_MIN` 16 MiB (a plain `#define`), × `MAJOR_THRESHOLD_FACTOR` 2 of live bytes after a major | 16 MiB: the Makefile's `-DGC_THRESHOLD_MIN=4 MiB` is not read by gc_copy_gen.c | 16 MiB × 2 | |
| `ASTRO_GC_THRESHOLD_MIN` | not read by gc_copy_gen.c (gc_copy.c only) | | sets the major threshold's minimum | ours only: one knob for both copying backends |
| minor or major | at a full young: major if promoted-since-major > threshold, or external bytes > threshold, or tenured cannot hold the young; else minor; never both | same | same, without the "cannot hold" case (pages, not a fixed region); a minor that leaves the young full (fixed size) is followed by a major | |
| `ARO_GC_MAJOR_EVERY=n` | every n-th collection is a major | | same | |
| trigger test | at every allocation | | when a page fills (64 KiB) and when `account_external` passes the threshold | as `copy` (13.5) |
| external memory | live external bytes > major threshold → a major | | bytes reported **since the last major** > threshold → a major | saruby reports only increases (`malloc_increase`) |
| pretenuring | objects > young/2 go to tenured | | none | every object is one 56-byte slot |
| remembered set | 2^17 entries, then a heap walk | same | same | |
| write barrier | inline: holder OLD and not DIRTY → out-of-line remember; the value is not looked at | same | same test (`barrier` ignores its value) | |
| `ARO_GC_VERIFY_WB` | abort on a clean tenured edge into young, before each minor | | same; always on in the CHECK variant when the language declares barriers | |
| pinned space | objects born young, aged, old at `PROMOTE_AGE` | | non-moving objects are old at birth (remembered) | simpler; classes and literals are long-lived |
| `ASTRO_GC_STRESS` / `ASTRO_GC_PURGE` | common code | | as `copy` (13.5) | |
| `ARO_GC_REMEMBER_ALL` | — | | every old object is a root of each minor (14.5) | ours: the oracle for the barrier work |

Same decision applied to `copy` in this unit: `THRESHOLD_MIN` 16 MiB → 4 MiB (13.5).  Stress: `SARUBY_GC_STRESS=n` asks
for a collection at every n-th allocation and the backend chooses as above, so it runs minors until the promoted bytes
pass the threshold; `ARO_GC_MAJOR_EVERY=k` mixes majors in (200 allocations under stress: 201 minors; with k = 4, 151
minors and 50 majors).  Under stress with the machine stack still scanned, an object that a stack word designates at
its first minor is made old in place (14.2 step 5), and the promotion age is reached after 4 allocations: nearly
everything turns old and then waits for a major.  So a stress run without `ARO_GC_MAJOR_EVERY` tests minors and
promotion but frees little (finalizers of such objects run only at the next major), and with the stand-in each minor
scans an old space that keeps growing; the stress gate runs both forms.

### 14.5 The barrier contract, and the stand-in

Framework (`runtime/gc/mod.rs`):

* `GcBackend::GENERATIONAL` (false by default), `collect_minor`, `major_due`; `Control::collect_minor` / `collect_due`.
* `Gc::store(holder, slot, v)`, `Gc::barrier(holder, v)`, `Gc::barrier_holder(holder)` (they existed, empty): under
  `copy_gen` all three are "if `holder` is OLD and not DIRTY: set DIRTY, push it".  Holder-centric, as koruby's: the
  barrier may run **before or after** the store, any number of stores later, as long as no collection comes in between.
* `GcLang::WRITE_BARRIERS` (false by default): the language promises that every store of a reference into a heap object,
  or into memory that object's `scan_edges` visits, is covered by one of the three calls or by `keep_remembered`.
* The default build pays nothing: the barrier of the other backends is an empty inline function, and the additions are
  defaulted trait items (the per-function disassembly of the default `libsaruby.so` is compared in the trial README).

**Stand-in** (`WRITE_BARRIERS = false`, saruby today; also `ARO_GC_REMEMBER_ALL`): the remembered set is not trusted and
each minor scans **every old object** (old pages and the non-moving space) as a root.  Correct without any barrier, and
the oracle for the barrier work: with the barriers in, "precise remembered set" must give what "everything old is a
root" gives (the toy tests do this comparison with random stores; saruby will with t/hand).  Cost: a minor is
O(young survivors + all old objects scanned), not O(young survivors + remembered); old objects are not copied or
finalized, so it is still cheaper than a `copy` collection of the same heap, but it grows with the heap.  Dead old
objects are scanned too until a major frees them, so they keep their young referents alive that long.

### 14.6 The saruby side: where references are stored into heap objects

Counts on master 72c5e06, `sample/saruby/src` without the generated files (`bin/gn_store_sites.rb` in the trial;
textual matches, each a site to look at).  The important fact: since safe_heap.md, **every `&mut` to a payload is made
by a dozen functions of `heap.rs`** (`body_mut` and the `payload!` macro); the builtins are `forbid(unsafe_code)` and
cannot make one otherwise.

| kind | how the store is written today | sites | typed API (plan) | hot path cost |
|---|---|---|---|---|
| Array elements | `c.ary_mut(v)` / `ary_mut_and` → `&mut AVec` (push, set, splice, sort, ...) | 122 in 19 files; `ary_push` is the hot one | barrier in the accessor (below) | `Array#<<`: + a header load, a 2-bit test, a not-taken branch |
| Hash entries, default, default_proc | `c.hash_mut(v)` → `&mut RHash` | 28 in 8 files (hash.rs 11) | accessor | `Hash#[]=`: the same, once per call |
| Object ivars | `c.ivars_mut` / `obj_ivars_mut` → `&mut IvBuf` (6 + 2 in node.def), behind `ivar_set*` (205 calls) | 8 | accessor | ivar set (node_ivar_set's cached path): the same |
| generic ivars | `vm.gen_ivars` side table, visited by the owner's `scan_edges` | 2 in vm.rs | `gc::barrier_holder(owner)` in `ivar_set_raw` | cold |
| Env slots (captured locals) | `env_set` / `env_set_unchecked` (node.def's local store into an env; `make_env`) | 6 + 1 | accessor | **the hottest**: a captured-variable store pays the test; a frame's own locals are value-stack slots (roots), no barrier |
| ClassData tables | `c.class_mut(v)` | 53 in 10 files | accessor | cold; classes are old at birth, so they are remembered often and re-scanned (constants, method tables) |
| Proc / Block | `proc_data_mut` (13); Block's Values are `Cell`s (5 fields), set through `&` | 13 + cells | accessor; cells → `Member` | cold |
| Method objects, Range | built at allocation, never written (`method_obj_mut`: 0 sites; Range: constructions only) | 0 | none | |
| RData payloads | `c.data_mut::<T>()` → `&mut T` (62 sites, 37 `impl RData`); grep finds no `Cell<Value>` / `RefCell` of Values in a payload (`ClassData.ancestors` is a `RefCell` of classes: old to old) | 62 | accessor | cold |
| whole body | `body_mut_of` (5: Ractor move, objspace) | 5 | accessor | cold |
| `MethodEntry.body`, `Cref` (3 cells): leaked boxes visited from classes / frames | `Cell::set` through `&` | 4 fields | `Member`, or visit them as roots (`vm.crefs` is one already) | cold |
| fiber / thread stacks, a context's frames | written as plain memory | — | `keep_remembered()` in the fiber's `visit` | none; the fiber is scanned at every minor |
| `Vm` tables (36 `Cell<Value>`, 12 `RefCell`), statics, thread_locals | roots | — | none (roots are scanned at every minor) | none |
| stores through `unsafe` (rt.rs 46, vm.rs 73, node.def 15, heap.rs 38 `unsafe` in all; few are stores) | `(*p).body`, unchecked env / ivar forms | to audit | routed through the accessor's barrier, or an explicit `gc::barrier_holder` with a comment | as the kind |
| allocation | the body passed to `alloc` | — | none: a new object is young; one from `alloc_fixed` is born remembered | none |

**Making an unbarriered store a compile error.**  Two mechanisms, matching the two ways a store can be written:

1. *Through `&mut`.*  The only makers of `&mut Payload` are `heap.rs`'s accessors, which take the holder.  The barrier
   goes **into them**: `fn ary_mut(&mut self, v) -> &mut AVec { wb(v); ... }`.  This is sound because the barrier is
   holder-centric (14.5) and a payload borrow borrows the context, so no GC point — hence no collection — can sit
   between the barrier and the stores made through that borrow.  Nothing outside heap.rs can skip it: there is no other
   way to the `&mut` in safe code.  The accessors of payloads without references (`rstring_mut`, `big_mut`) get none.
2. *Through `&` (interior mutability).*  A `Cell<Value>` inside something a heap object owns can be set with no holder
   in sight.  Those fields become `Member` (`#[repr(transparent)] struct Member(Cell<Value>)`): `get()` is free, and the
   only setter is `set(&self, w: Wb<'_>, v)`, where a `Wb` is made only by `c.wb(holder)` — which runs the barrier — and
   borrows `c`, so it cannot be kept across a GC point.  A Block on the Rust stack (not in a Proc) takes `Wb::root()`.
   This is ASTro's `ARO_GC_WB_AUDIT` (const fields) in Rust form, and it is the todo's "`Member` 型": a forgotten barrier
   is a type error, not a test failure.

What the compiler cannot see is covered at run time: `unsafe` stores (the audit above), and a barrier on the **wrong
holder**.  Both are caught by `VERIFY_WB` (every minor, in the gc_check build, under `SARUBY_GC_STRESS`), which can run
**while the stand-in is still on** — the barriers are checked before anything relies on them — and by the oracle
comparison of 14.5.

**Cost.**  The barrier is `load header; and; cmp; jne` on the holder (the header shares a cache line with `klass` /
`flags`, which every one of these paths has just read).  An accessor-level barrier over-approximates: it also runs for
borrows that store no reference (`pop`, `clear`, a store of an immediate) and remembers an old holder that then gets
nothing young (dropped at the next minor after one scan).  Where a measurement says it matters, a second accessor
without the barrier is added for the provably reference-free operations (`ary_shrink`), and a store into an object
allocated since the last GC point needs none (it is young; a `Fresh<'_>` handle borrowing `c` can say so in the type).
Per benchmark numbers come with unit B1; the closure-heavy and array-push benches are the ones to watch.

**Order of conversion** (each a reviewable unit with its own gate):

| unit | change | gate |
|---|---|---|
| B0 (this unit) | backend, stand-in, `VERIFY_WB` | toy tests; t/hand under `GC=copy_gen` = default build |
| B1 (done 2026-11-27) | barrier in heap.rs's accessors (Array, Hash, ivars, Env, Class, Proc, Data, whole body) + `gen_ivars`; feature `gc-copy-gen` only | default build's code unchanged; `VERIFY_WB` + stress over t/hand lists what is left; sp4 per benchmark `GC=copy_gen` before / after |
| B2 (done 2026-11-28, on its branch) | `Member` for Block, MethodEntry.body, Cref; fibers / threads `keep_remembered` | the same; `Cell<Value>` no longer appears in a heap-owned struct (a heap_audit column) |
| B3 | audit of `unsafe` stores in rt.rs / vm.rs / node.def / heap.rs (baked code included: AOT vs `--plain` under `VERIFY_WB`) | `VERIFY_WB` + stress clean on all t/hand |
| B4 | `Saruby::WRITE_BARRIERS = true`: the precise remembered set is used | t/hand equal with and without `ARO_GC_REMEMBER_ALL`; stress + PURGE; sp4: minor time per benchmark vs the stand-in |
| B5 | hot-path trims where B1's numbers ask for them (barrier-free accessors, `Fresh`) | per benchmark, sp4 |

**B1 as implemented** (2026-11-27, WB agent; record: the trial README's "Phase 3, WB agent (B1)").  `gc::wb(holder)`
is `GcBackend::barrier_wanted` inline (`copy_gen`: load the header, `and`, `cmp`, `je` to the cold call — 4
instructions after the `is_heap` test the accessor already makes) and `barrier_holder` out of line (`gc::wb_slow`).
heap.rs calls it in `body_mut_wb`, which the accessors of kinds with references use (Array, Object ivars, Hash, Class,
Proc, Method, Data, Range, Env, the whole body; the `_and` forms and `env_set_unchecked` call it directly); String and
Bignum keep `body_mut`.  `ivar_set_generic` calls it for the `gen_ivars` owner.  A barrier inside a collection (the
finalizer queue written by `sweep_weak`) cannot borrow the heap the collector holds: it is queued and applied at the end
of `sweep_weak` through `WeakVisitor::barrier_holder`.  Without the feature `wb` is empty and the default build's code is
unchanged.  `ARO_GC_VERIFY_WB=report` lists each unremembered old → young edge (`GcLang::describe_edge`: holder kind and
class, field, the mutator's place) instead of aborting; with `SARUBY_GC_STRESS=1` it is the inventory for B2 / B3.

**B2 as implemented** (2026-11-28, WB2 agent; record: the trial README's "Phase 3, WB2 agent (B2)").  The stores that
do not go through a heap.rs accessor, and what each got:

| memory | holder | written | treatment |
|---|---|---|---|
| `Block` (data, self_, env, proc_val, defined_class) | a Proc (ProcData.blk), or none: a Block on a machine stack | `&mut` through `proc_data_mut` (barriered, B1) or on an owned stack Block; through `&` only in `block_to_proc_raw` (proc_val, when it was UNDEF: so not a Proc's block) | `Member` (heap.rs): `set(&mut self)` is free, `set_wb(&self, Wb, v)` needs `c.wb(holder)`; the one `&` store passes `Wb::no_holder()` (`// wb-audit:`) |
| `MethodEntry.body` | the class whose table publishes the entry; then Block.me, MethodObj.me, RBinding.me, frames | at construction; once more in `define_user_method` (the parked copy, same Proc, before publication) | `MeBody`: no setter outside vm.rs; `restore_parked` takes the class's `Wb`; import_methods builds the entry with its body (`new_me_cref_body`) |
| `Cref` (klass, refinements, def_target) | none: every Cref is in `vm.crefs`, a root of each minor | `cref_set_refinements` | no barrier; a private field keeps construction in vm.rs, whose two constructors push to `vm.crefs` |
| a fiber's / thread's context (value stack, frames, the Blocks on its machine stack, esc_val ...) | the Fiber | while it runs, without barriers | `keep_remembered()` in `FiberData::visit` whenever it has a context, running included (a minor while it runs skips its stacks, and it must not leave the set before it suspends); it enters the set at `start` (fdm's barrier) |
| `ClassData.ancestors` (a RefCell of classes) | the class | under `&` | none: classes are never young (`alloc_by` sends them to `alloc_fixed`); `// wb-audit:` |

Why an entry's body needs no barrier at its other holders: the body is fixed before any holder has the pointer; a holder
gets it either through a barriered store (a class table insert: `class_mut`) or at its own allocation (a Proc's
Block.me, a Method / UnboundMethod, a Binding: young then), and promotion's scan of a young holder remembers it if the
body is still young.  Derived entries (alias, visibility change, module_function, clone, refinements) are new boxes
built with the body (`derive`) and published by a class table insert.  Unvisited holders (call caches, `vm.mcache`,
`InitIds`, `SendWay`) make no edge the collector follows.

Compile-time guards: in the gc-copy-gen build a store through `&` into a Block without a `Wb` does not compile (outside it `Member` is the `Cell` it was, which keeps the default build's code), an entry's body has no setter outside vm.rs in any build; a Cref cannot
be built outside vm.rs; `tools/heap_audit.rb` fails on a Value in a Cell / RefCell of a heap-owned type (Body payloads,
RData impls, Block, MethodEntry and the types they name; the value-stack types are excluded by name) unless the line
says `// wb-audit:`, and on `Wb::no_holder` outside vm.rs / rt.rs or without that comment.  Run time: VERIFY_WB, and
`t/wb_b2.rb` in the trial (the holder made old, a young store, a minor, the use) with a probe build that switches each
item's barriers off.  Without the feature, `Ctx::wb` is empty, `Member` is a `Cell`, and `keep_remembered` is not
called (it would be a virtual call through the `RData` visitor).

Open points for later units: an old fiber's machine stack still forces the heap walk of 14.2 step 2 until roots are
precise; classes are old at birth and written often during boot (each write re-remembers them — cheap, but they are
scanned at the next minor); `koruby`'s young pinned space (ageing non-moving objects) was not copied.

## Fixed space: what may live there (2026-11-30)

Policy (user 2026-11-30): the non-moving space holds only classes / modules, immutable literals (values that never
change after creation) and Encodings.  Pinning is not allowed: `gc::pin`, `Heap::pin` and `GcBackend::pin` are removed
(the pin pass for ambiguous roots, `Pinner`, is unrelated and stays until roots are precise).  `srb_fstr` used to pin a
pool entry that `String#-@` had registered from a frozen receiver; the entry now stays movable in `frozen_lits` (a visited
root) and the literal node gets its own fixed copy.  One observable edge: `s = "ab".dup.freeze; -s` then a later literal
`-"ab"` no longer returns the same object as `s`.  `tools/heap_audit.rb` rejects any `gc::pin` / `.pin(` and any
fixed allocation outside the sites below (`FIXED_SITES`).

Every fixed-space allocation (`gc::fixed` copies a just-made object once; `alloc_fixed` is the direct form):

| site | object | kind | ok? |
|---|---|---|---|
| `gc.rs alloc_by` (`Body::Class`) | every Class / Module | class / module | yes |
| `rt.rs srb_fstr` | frozen String literal (`-"x"`, `"x".freeze`) | immutable literal | yes |
| `rt.rs srb_regex_lit` | frozen Regexp literal (body holds source bytes and a compiled regex, no Values) | immutable literal | yes |
| `rt.rs srb_dregex` (`//o`) | Regexp built once from an interpolation, frozen | literal evaluated once (content decided at run time) | yes, flag: not known at compile time |
| `rt.rs srb_lit_load` | boxed Float / Bignum / Rational / Complex literal (node_lit_obj, made after the parse by `compile.rs lit_fill`; only the literal is fixed; a Rational / Complex may refer to movable Bignum components, as any old object does) | immutable literal | yes |
| `rt.rs srb_range_lit` | frozen Range whose ends are Fixnum / nil (`compile.rs` `lit`), so it holds no heap Value | immutable literal | yes |
| `rt.rs defined_str` | pooled frozen US-ASCII String for `defined?` | immutable | yes |
| `symbol_methods.rs sym_name_str` | `Symbol#name` frozen String (`vm.sym_names`) | Symbol name string | yes |
| `string_methods.rs s_uminus` | `String#-@` pool entry made from an unfrozen receiver (a copy) | immutable pooled String, made at run time | yes, flag: created by a method call, not a literal; unbounded count of distinct strings |
| `marshal.rs interned_str` | same, for `Marshal.load` interned keys | same | yes, same flag |
| `encoding.rs init` | Encoding objects (`enc_objs`) | Encoding | yes |
| `gc.rs` GC test hook (case 4) | a husk probe in a gc_check build | test only | yes, test code |

Flagged (not class / module / literal / Encoding in the strict sense): the `//o` Regexp, and the two run-time `-@`
pools (String#-@, Marshal interned keys).  They are immutable and shared, so nothing breaks, but the pool grows with the
program's data; moving them would need nodes not to hold them by address.  No mutable object lives in fixed space.
Pooled `-@` strings made from a frozen receiver are movable.

## Schedule modes and the failure bundle (gc_check builds only, 2026-11-30)

`SARUBY_GC_STRESS=n` collects at every n-th allocation.  To replay and bisect a failure, a gc_check build (`runtime/gc/sched.rs`) also numbers
allocations from boot (ordinal 1, 2, ...; fixed-space allocations included, a disabled GC still takes an ordinal) and collects at chosen ones.
The default build has none of this (disassembly of `libsaruby.so` identical).  A bad value exits 2 at boot.

| env | meaning |
|---|---|
| `SARUBY_GC_AT=N` | exactly one forced collection, at allocation ordinal N |
| `SARUBY_GC_AT=N1,N2,...` | a list; an item may be a range `A-B` (every ordinal in it) or `A-` (from A on) |
| `SARUBY_GC_RANDOM=seed:p/k` | collect at ordinal n when `splitmix64(seed ^ n*golden) % k < p` (`seed:1/100` = about 1 %); the same seed and program give the same ordinals |
| `SARUBY_GC_MAJOR=1` | every collection (stress, scheduled, threshold) is a major one: copy_gen's minor is replaced by a full collection |

They combine with `SARUBY_GC_STRESS` and `SARUBY_GC_PRECISE_ALL`.  Natural (threshold) collections still happen as usual.

On a panic, a gc_check "stale Value" abort or a collector `die`, one line goes to stderr:

    GCSCHED-FAIL kind=<panic|stale|gc-die> ordinal=<alloc ordinal reached> gcs=<collections so far> stress=<env|-> at=<env|-> random=<env|-> major=<0|1> file=<first non-option argument>

(only when one of the env vars above is set).  A SIGSEGV from a poisoned page prints no line.
`sample/saruby/tools/gc_bisect.rb <saruby> <file.rb>` takes a file that crashes under `SARUBY_GC_STRESS=1` and finds the ordinal N for which
`SARUBY_GC_AT=N` alone crashes (prefix schedules `1-H` doubled then bisected, then `AT=M`; when no single collection reproduces it reports the
range of ordinals that does).  Results: `~/ruby/src/trials/2026-11-30-saruby-gc-schedule/`.
