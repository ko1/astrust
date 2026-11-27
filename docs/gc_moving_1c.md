# Phase 1c: the builtin ABI for a moving collector

2026-11-28.  Design, with a prototype on a slice of `builtins/array_methods.rs` (branch `c1c-proto`).
Parent: `docs/gc_moving.md` (2 the rooting discipline, 3 the cfunc row, 12.5 threading `sp`, 12.6 the stale-copy
class).  Baseline: koruby_precise v2's convention (`~/ruby/astro/sample/koruby_precise/docs/gc_frame_slots.md`,
`docs/v2_design.md` 0 / 3 / 4 / 5 / 10, `context.h`, `runtime/astro_ref_template.h`), as the user asked
(2026-11-28: 「呼び出し規約は koruby みたいなのじゃダメ？」).  Short answer: yes, that convention, and saruby
already has most of its pieces; the differences are listed in section 5, each with its reason.
Trial record (method, numbers, retractions): `~/ruby/src/trials/2026-11-28-saruby-phase1c-cfunc-abi/`.

Contents: 1 the problem · 2 koruby's convention, piece by piece, in saruby · 3 the ABI · 4 where Rust does
better, and where it cannot · 5 deviations from koruby · 6 one discipline or two builds · 7 what a builtin may
hold · 8 enforcement · 9 rule E · 10 helpers · 11 cost · 12 old and new together · 13 conversion plan and size ·
14 alternatives rejected · 15 open questions.

## 1. The problem

Under `GC=copy` with no machine-stack scan (`SARUBY_GC_PRECISE_ALL=1`) and `SARUBY_GC_STRESS=1`, about 95 % of
t/hand fails (188 of the first 201 files, master d9691e9).  The staged slots below `sp` are updated by the
collector; the Rust copies of them are not: a builtin's `slf: Value`, its `a: &[Value]` (the copy `with_args`
makes), a helper's `Value` parameters, a `let` of a `Vm` root.  Until now the pin pass (parent 13.2 step 2) kept
every page a stack word designates in place, so none of this showed.  Marksweep cannot show it either: it sees a
missing root, never a root whose copy went stale.  This is koruby v1's history (v2_design.md 0: grown under a
scan that hides the misses, then moved) and its 2026-06 pitfall (120 iterator builtins holding `self` in a C
local).

The class is "a `Value` in a Rust local across a GC point".  By the CodeQL work list on master
(`sample/saruby/codeql`, 2026-11-27): 1368 `Value` parameters read after a GC point (857 a builtin's receiver
or argument slice, 511 helpers'), 807 `let` Values, 26 `Vec<Value>` rows.

## 2. koruby's convention, piece by piece, in saruby

| koruby v2 | saruby today | status |
|---|---|---|
| value stack `c->slots`, never moved | `Ctx.stk` (`Stk = &'static [Slot]`, `Slot = Cell<Value>`), never moved | have |
| invariant 1: the `slots` cursor is the first free slot; live below, callee's scratch above | `Ctx.sp`; `c.top()` is the first free slot; `Ctx::live()` is `[0, sp)` | have, but in `Ctx`, not threaded (5.1) |
| invariant 2: only `korb_alloc` publishes `c->slots_top` | there is one top, `Ctx.sp`, always current: nothing to publish and nothing to forget | have (stricter); cost is the `sp` stores of 12.5 |
| invariant 3: no raw value in a C local across a GC point | parent 2.2 (A / B / C / E); **not true of builtins, helpers, rt.rs / vm.rs** | missing: this phase |
| `korb_ref` (pointer to a rooted cell), `KORB_REF_GET` | `&Slot` (`Park::slot`, `gc::kept`) | have the cell; missing as the type builtins and helpers take |
| `korb_slice` (staged cells + count: argv with no copy) | the staged `base[2..2 + argc]` exists; the cfunc gets a **copy** (`with_args` → `&[Value]`) | missing: this phase |
| frame: self at `base[-1]`, args are the callee's locals, no copy | `base[0]` self, `base[1]` env, `base[2..]` args; a Ruby callee uses them in place, a cfunc gets copies | have for Ruby methods; missing for cfuncs |
| `SLOTS_PUSH(slots, v)` → `korb_ref`; popped by returning | `c.park(n, \|c, p\| ..)` (scope), `gc::Held` / `Keep` (`stage(c, 1)` + release), `gc::result_slot` | have (as scopes: 5.2) |
| @child values staged by the generated glue | `child_keep!` / `child_reread!` / `child_done!` — **only under feature `precise`** | have in `precise` builds (section 6) |
| argument kinds: `korb_value` (not needed after a GC point) / `korb_ref` / `korb_slice` | `Value` / `&Slot` / — | the rule is the parent's 2.2 B; this phase gives it types |
| `foo` / `foo_ref` (the value form pushes, then calls the ref form) | `c.precise_cfunc`, `result_slot` | partly; `gc::rooted` (section 7) |
| out-parameters: push a placeholder, pass its ref | `result_slot(c, \|c, st\| ..)` with `st.set(..)` | have |
| `RESULT`, `UNWRAP` / `CHECK` | `RV = Result<Value, Esc>`, `?` | have |
| classes pinned | `Body::Class` in the non-moving space | have |
| checks: type, audit build (`ASTRO_REF_CHECK`), STRESS + PURGE at several intervals, CodeQL | `gc_check` (poison, park check), STRESS + PURGE, CodeQL (`param_` / `value_` / `vec_after_gc`) | have; intervals other than 1 are not in the gate yet (13.2) |
| one discipline in every build | the default build keeps the machine-stack scan; slots for @child and `Held` only under `precise` | different: section 6 |

So "koruby's convention in saruby" is concretely: **a builtin is called with its receiver slot and the slice of
its staged argument slots, never with copies; a helper takes `Value` when it does not need the argument after a
GC point and a slot reference when it does; a new value that must survive is put in a slot first.**  That is
what the parent's phase 1c row said (`Args { base, argc }`); nothing in it needs a second stack or a new root
kind.  It does not by itself mean threading the cursor: 5.1.

## 3. The ABI

### 3.1 Signature

```rust
pub type CFuncS = for<'s> fn(&mut Ctx, Args<'s>, Blk<'s>) -> RV;   // koruby: (CTX *c, slots, korb_ref self, korb_slice argv)
```

`Args<'s>` is the staged call as it stands on the value stack: `head: &'s [Slot; 2]` (`[self, env]`) and
`rest: &'s [Slot]` (the positional arguments).  In machine terms the entry takes `(c, head, rest.ptr, rest.len,
blk)`: five registers, as today's `(c, recv, a.ptr, a.len, blk)`.  The call path builds it from `base` with the
one bounds check `with_args` already makes, and **copies nothing**.

A builtin is written with one macro form and never names its receiver or arguments as `Value`s:

```rust
cfa!(a_include, a_include_s, |c, a, blk| {   // a: Args<'_>; the two names: by-value entry, slots entry (section 12)
    let mut i = 0;
    while i < c.ary_len(a.recv().v(c)) {
        let x = c.ary_get(a.recv().v(c), i);
        if rb_eq(c, x, a.arg(0).v(c))? { return Ok(TRUE); }
        i += 1;
    }
    Ok(FALSE)
});
```

| type | koruby | what it is |
|---|---|---|
| `Args<'s>` | self ref + `korb_slice` | receiver and positional arguments of the activation; `Copy`; made by the call glue only |
| `Arg<'s>` | `korb_ref` | one staged slot: `a.recv()`, `a.arg(i)`, `a.get(i) -> Option<Arg>`, `a.len()`; `Copy` |
| `Rooted` (trait) | `korb_ref` | any cell the collector keeps current: `Arg`, a park slot or `Vm` field (`&Cell<Value>`), `Fixed` |
| `Local<'c>` | — (5.3) | a value read from a root **now**: `r.read(c)`; holds a shared borrow of the context |
| `Fixed` | "immediate / immortal" (v2 4.2) | a `Value` that cannot move: immediate, class, non-moving literal; checked in `gc_check` builds |

* `self`: `a.recv()`.  Positional: `a.arg(i)`, optional `a.get(i)`, count `a.len()`.
* The keyword Hash is the last positional slot when the frame says so (`kw_given(c)`, unchanged): `a.kw(c) ->
  Option<Arg>`; `a.pos(c)` is `a` without it (today's `kw_split`).
* The block is `Blk` as today: a `Block` is visited through the frame chain and its fields are Cells (parent
  12.4), so it is already a root read at use.
* Reading: `r.read(c) -> Local<'c>` to bind; `r.v(c) -> Value` in argument position
  (`c.ary_push(a.recv().v(c), x)`, `f(c, a.arg(0).v(c))`: two-phase borrows, both compile).
* Writing an argument slot is not offered (koruby's `KORB_REF_SET`): a builtin's result goes to a park slot.
* The result is an `RV`, read from its root in the `return` expression (koruby 3.4, path 1).

### 3.2 Helpers: koruby's three argument kinds

| parameter | when | koruby |
|---|---|---|
| `Value` | not read after the helper's first GC point (immediates, classes, "extract scalars first", "stage it first": `funcall`, `rb_eq`, `inspect_value`) | `korb_value` |
| `impl Rooted` / `&Slot` | read after a GC point (grow-then-write, alloc-then-copy, runs Ruby) | `korb_ref` |
| `Args` / `&[Slot]` | a run of rooted cells | `korb_slice` |

Layering as koruby 4.4: the outside takes roots, typed leaves take values (`r.v(c)` is a load; the other
direction needs a slot).  A caller that has only a `Value` uses `gc::rooted(c, v, |c, r| helper(c, r))` (one
parked slot): koruby's `foo` over `foo_ref` (4.5).

## 4. Where Rust does better than discipline + STRESS, and where it cannot

Better:

* **A read that cannot go stale.**  `Local<'c>` borrows the context; every GC point takes `&mut Ctx`; so a
  `Local` used after one is E0502 at compile time.  koruby's `KORB_REF_GET` returns a raw word and "re-read
  after anything that may collect" is found by CodeQL and STRESS.
* **No raw argv.**  `Arg` has no constructor outside `args.rs`, and `Args` only the one the `cfa!` entries call
  (`#[doc(hidden)]`; a grep keeps it there); there is no pointer arithmetic to get wrong.
* **Scopes that cannot leak.**  `Park<'s>` is branded: a slot cannot be used after its scope gave it back
  (koruby: the cursor is popped by returning, and a ref kept past that is a CodeQL / audit matter).
* **Payload borrows** (`c.ary(v) -> &[Value]`) cannot live across a GC point (safe_heap.md); koruby's
  "interior pointer" rule is by review.
* **Write barriers**: the only `&mut` to a payload comes from accessors that run the barrier (parent 14.6);
  koruby uses a `const` audit build.

Cannot:

* `Value` is `Copy` and has no lifetime.  `let x = r.v(c);` then a GC point compiles — exactly koruby's
  "`korb_value` local across a may-GC call".  Same tools as koruby for that: CodeQL and STRESS + PURGE
  (section 8 adds a syntactic lint that makes the common form of it a gate).
* A value **returned** by an allocating call (`c.str_new(..) -> Value`) cannot carry the borrow: it would keep
  `c` mutably borrowed.  (That is the gc-arena redesign: section 14.)
* "Which call is a GC point" is over-approximated by `&mut Ctx` (`ary_push` kills `Local`s though it never
  collects).  Conservative, never unsound; koruby has `ARO_MAYGC` / `ARO_NOGC` annotations checked by CodeQL.
* `Fixed` is a claim checked at run time, as koruby's "immortal" is (the prototype does not check `Fixed::class`
  yet).
* `&Cell<Value>` is a `Rooted` wherever the cell lives, so a cell in a Rust local (which no collector visits)
  passes the type check: koruby's "`KORB_REF_AT(&local)`", which it leaves to CodeQL.  `gc::result_slot` makes
  such a cell on purpose in the default build.  Closing it needs a slot newtype that only the stack hands out; not
  in the prototype.

## 5. Deviations from koruby's form

1. **`sp` stays in `Ctx`; the cursor is not threaded.**  koruby threads `slots` because v1 had two tops (the
   threaded `sp` and `c->sp_top`) that went out of sync; making the parameter the only truth removed the class.
   saruby has one top, in `Ctx`, moved only by LIFO scopes (`stage`, `at_entry` / `enter`, `park`); every
   function that can collect already receives `&mut Ctx`, so the collector always sees the current top
   (invariant 2 holds with no publish point).  Threading it would add a parameter to every function of the
   92k lines and to the generator's ABI for a measured upper bound of about 3 instructions per baked call
   (parent 12.5).  It is a performance item (todo 1.5), independent of this ABI: `Args` is the same either way.
2. **Scratch slots are scopes, not pushes.**  `SLOTS_PUSH` on a by-value cursor pops when the function returns.
   With `sp` in `Ctx` a push must be undone, and Rust has no guard that both borrows `c` to restore `sp` on
   drop and lets the body use `c`; so the form is a closure scope (`park`, `rooted`) or an explicit pair
   (`Held::new` / `release`) on hot paths.  Same slots, same LIFO order; the park check (parent 12.3) asserts it.
3. **`read` returns `Local<'c>`** (section 4).  An addition, not a difference in convention; `.v(c)` is
   `KORB_REF_GET`.
4. **Slots are `Cell<Value>` and `Args` is two references, not a pointer and a count.**  Safe Rust: bounds are
   checked once at the call (as `with_args` does today), `head[0]` needs none.
5. **During the migration only, a converted builtin has two entries** (section 12): the slots entry the call
   cache uses, and a by-value entry `fn(c, Value, &[Value], Blk)` that stages its arguments and calls the same
   body, for callers not yet converted (direct Rust calls, the generic `invoke_cfunc` path).  koruby had no
   migration (v2 was a rewrite; v1 was dropped).  saruby cannot drop 92k lines that pass t/hand.
6. **A fallback representation, only if the measurements force it** (section 6): `Arg` compiled as the plain
   `Value` in the default build (no slot read), slots under `precise`.  The source is identical; it is one
   `cfg`.  Not recommended; it exists so that the conversion does not wait on the decision.

## 6. One discipline, or a default build that keeps the scan?

Today's split has three parts with very different costs:

| part | cost of having it in the default build | today |
|---|---|---|
| builtin / helper ABI on slots (this phase) | expected about zero: the argument copy goes (2 or 6 words per call), a load is paid per receiver / argument read.  **Measured by the prototype** (README) | by-value copies everywhere |
| hand-written values in slots (`park`; `Held`, `result_slot`, `kept` on hot loops) | `park` is in every build already; the hot-loop forms measured 0.2 – 0.6 % on single benchmarks (parent 12.7) | hot ones under `precise` |
| @child values of generated code in slots (`child_keep!`) | estimated about 10 of 84 instructions per call of baked fib (parent 12.7; **not measured**) | under `precise` only |
| the machine-stack scan itself | GC time | default: on |

koruby's argument for one discipline is the one this project just ran into: phase 1f's "293 failing files" was
measured on a collector that cannot see a stale copy, so the number was a lower bound and the real work list
appeared only when the scan was switched off under `copy`.  Code that is exercised only in a special build rots
between sweeps.

Recommendation:

* **Hand-written Rust — builtins, helpers, rt.rs / vm.rs: one discipline in every build** (koruby's form,
  slots, no by-value representation), provided the prototype's sp4 rows show no benchmark above the 0.3 %
  budget of the parent.  This is where the bugs are (all 37 sampled crashes), it is the code agents write
  every day, and the cost is a load.
* **Generated code's @child slots: the user's decision**, with a measurement first.  It is the only part with a
  known, large hot-path cost, and it is generated, so "exercised only in one build" matters less: the generator
  is the single place to get right.  If `copy` / `copy_gen` is to become the default build, the default pays
  this by definition and the split disappears.
* **The scan in the default build**: keep it until the copy sweep (13.2) is at zero — as a net, not as the
  design — then switch `AMBIGUOUS_ROOTS` off for marksweep too, unless the @child cost was judged too high for
  the default build; in that case the default build is the only place a scan remains, covering generated code
  only.

## 7. What a builtin may hold in a Rust local

| held | for how long |
|---|---|
| `Args`, `Arg`, `&Slot`, `Park`, `Blk`, `Fixed` | the whole activation |
| numbers, `bool`, `Sym`, lengths, Rust-owned copies of bytes | the whole activation |
| `Local<'c>` | until the next use of `c` as `&mut` |
| a raw heap `Value` | inside one expression, or a stretch with no GC point (tool-checked) |
| `&[Value]`, `Vec<Value>` of heap values | never across a GC point (parent 2.4; `vec_after_gc` gate) |

A value **produced** inside a builtin survives a GC point through the existing mechanisms, unchanged:
`c.park(n, ..)` (`p.slot(i)` is a `Rooted`, so a parked value is passed to helpers like an argument),
`gc::Held`, `gc::result_slot` + `gc::kept`, `child_keep!`.  New: `gc::rooted(c, v, |c, r| ..)`, a one-slot park
holding `v`.

## 8. How it is enforced

| property | by | how |
|---|---|---|
| a converted builtin has no `Value` copy of `self` / arguments taken at entry | compiler | `cfa!` exposes only `Args` |
| a `Local` is not used after a GC point | compiler | E0502 (section 4) |
| a park slot is not used after its scope; no payload borrow across a GC point | compiler | existing |
| `.v(c)` / `Local::v()` is not bound to a `let` | tool, syntactic | `tools/heap_audit.rb`, column "raw reads bound" (`let … = ….v(…);` in converted files); gate at 0 |
| a raw `Value` (`let`, helper parameter, `Vec`) is not read after a GC point | tool, flow | CodeQL `param_after_gc` / `value_after_gc` / `vec_after_gc`; a converted file enters `codeql/clean_files.txt` (zero rows, ratchet) |
| `Fixed` is fixed | run time | `gc_check`: "immediate or in the non-moving space" at construction |
| the tools' misses (unresolved calls, struct fields, closures) | run time | the copy sweep (13.2): STRESS + PURGE faults on a stale use |
| which calls are GC points | over-approximation | every `&mut Ctx` call |

`let x = r.v(c);` compiles (section 4, "cannot").  The design makes it the odd spelling — the natural binding
`let x = r.read(c);` is checked — and catches the odd spelling with a syntactic lint instead of a flow analysis.

No `unsafe` is added: `Args`, `Arg`, `Local`, `Rooted` are safe code (`stack.rs` stays `forbid(unsafe_code)`).
`heap_audit.rb` total: unchanged (measured value in the README).

## 9. Rule E: roots read once and reused

`let lf = c.vm().loaded_features.get(); …allocate…; c.ary_push(lf, x)` (`require_feature`: 7 of the 37 sampled
crashes).  A `Vm` field is a `Cell<Value>` behind `&'static Vm`, so `&c.vm().loaded_features` is a `Rooted`.

* fix: delete the `let`; pass the cell where a root is taken, or read `.v(c)` at each use;
* find: `value_after_gc` rows whose initializer is `vm().<field>.get()`, a static / thread_local `.get()`, or an
  `ivar_get` / `const_get` of a stable holder.  grep gives candidates (23 `let x = vm().<field>.get();` on
  master outside class fields), CodeQL says which cross a GC point;
* class fields (`c_array`, `e_*`, `m_*`) are `Fixed`: reading them once is fine.

## 10. Helpers that take `Value` and allocate

Rule: 3.2.  Find: `param_after_gc` lists the offending parameters (511 rows outside builtin entries).  Fix: the
helper first; the compiler then lists every caller (a `Value` is not a `Rooted`).  A converted caller passes
its `Arg` / park slot; one that is not wraps the call in `gc::rooted`.  The iterator loops that `inline_iter.rs`
bakes (`a_map_loop` …) take `impl Rooted`; the baked site passes the slot its receiver is staged in.  Those are
hot: stronger model, sp4 numbers.

## 11. Cost

Recommended form (slots in every build), per call of a converted builtin from a call site:

* removed: `with_args`'s copy (argc 1 – 2: two loads and two stores; 3 – 6: six and six) and its closure;
* added: one load per read of the receiver or an argument (the first read replaces the load the caller did to
  pass `recv`); a read repeated after a call is a load where it was a callee-saved register;
* the call path: the cache hit tests `cc.cfunc` as today; converted builtins are held in a second cell tested
  after it (one more test for them until the migration ends and the two become one again).  `CallCache` grows by
  a word meanwhile.
* callers through the by-value entry (direct Rust calls, the generic `invoke_cfunc`): today's copy plus
  `1 + argc` stores and the `sp` bump, until they are converted.

Numbers: the trial README — per-function disassembly of the default build against master (`gn_textcmp.rb`) and
sp4 instruction counts per benchmark for master, the fallback representation (expected: identical code outside
the converted functions) and the slots form.  Nothing here is claimed before those rows exist.

`precise` builds: the same, plus what they already pay.

## 12. Old and new builtins together

* Registration and `MethodEntry` are untouched: a converted builtin is registered by its by-value entry, like
  any other.  The file's `init` lists the pairs (`cfa_pairs!`: by-value entry → slots entry); `fill_cc` looks the pair up when it
  fills a call cache (cold) and stores the slots entry in `CallCache.cfunc_s`.
* An unconverted builtin never has a pair: its path is today's code.
* Anything else that calls a builtin keeps working through the by-value entry, in every build.
* A converted **helper** changes its signature; the compiler lists its callers (section 10).

So each unit is a self-contained merge and the tree is green at each one in all builds.  When the last builtin
is converted: `MKind::Cfunc` holds `CFuncS`, the by-value entries, `with_args`, the pair table and `cfunc_s` are
deleted (one commit; no body changes, because no body names the representation).

## 13. Conversion plan

### 13.1 Size (master d9691e9)

| | count | source |
|---|---|---|
| builtin entries | 2236 (1770 plain `fn(c, slf, a, blk)`, 466 through a file's `cfn!`) in about 65 files | grep |
| receiver / argument parameters read after a GC point | 857 | `param_after_gc` |
| helper `Value` parameters read after a GC point | 511 | `param_after_gc` |
| `let` Values read after a GC point | 807 (rule E roots among them) | `value_after_gc` |
| `Vec<Value>` read after a GC point | 26 rows, 13 true | `vec_after_gc` baseline |

About 2200 sites to fix, and 2236 entries to change in form (about 1380 of them read nothing after a GC point:
form only).  The tools miss some (call resolution is 68 %); the sweep finds those.  The estimate in agent-hours
is in the README ("Size estimate"), from the prototype's measured rate, not guessed here.

### 13.2 The gate and the headline number

**copy-precise-stress failures**: the number of t/hand files (all `*.rb` minus gem_w19_core_fixes_1027,
cruby_test_ruby_fixes_1017, proc_marshal_compat_1018, huge_index_count_1126, range_nmin_stream_1125) for which
the binary of `make GC=copy FEATURES="gc_check precise"`, run with `SARUBY_GC_PRECISE_ALL=1 SARUBY_GC_STRESS=1`
(PURGE is on in that build), does not give the default build's stdout and exit status.  Each process under
`timeout -s KILL 60`, at most 4 at a time, **no address-space limit**: the copy backend reserves a 64 GiB arena
at start, `prlimit --as` under about 131 GiB kills every process with "cannot reserve the heap arena", and the
sweep must fail loudly if that line appears in any output.  Reported with its split: crash (signal / panic /
stale-reference abort), wrong output, timeout.  A unit must not raise it and must bring the crashes whose top
frames are in its files to zero.  Before a unit is done the sweep also runs at stress intervals 7 and 17 on the
files that pass at 1 (koruby: interval 64 alone hid what 1 – 63 showed).  Control with every sweep: the same
binary with the stack scan on passes what the default build passes.

Per unit: all builds without warnings; t/hand of the default build equal to master; the headline sweep;
`heap_audit.rb` (total unchanged, "raw reads bound" 0 for the unit's files); CodeQL gate with the unit's files
added to `clean_files.txt` (sp3, about 15 minutes); for hot files (array, hash, string, numeric, kernel, rt.rs,
vm.rs) sp4 instruction counts per benchmark.

### 13.3 Order

By crash frequency in the sampled copy sweep (37 crashes classified; the full sweep's table replaces this when
it is finished), then by rows:

1. `kernel.rs` require / load (`require_feature`, rule E: in the way of every test that requires) and the
   helpers `vm.rs exc_bt`, `ivar_set_raw`'s callers, `regexp.rs match_new` (5 of 37).
2. `array_methods.rs` (88 rows; `ary_inspect` 7 of 37; the iterator loops) — the prototype slice first.
3. `rt.rs` call helpers (`srb_call_x`, `srb_callx_arg`: a splat Array held across argument evaluation) and node
   bodies that use children after a GC point (parent 12.7: their `Keep` slots are `Rooted`s).
4. `string_methods.rs` (108), `hash_methods.rs` + `hash.rs` (55), `object.rs` (69), `numeric_methods.rs` (54),
   `enum_native.rs` / `enumerator.rs` / `lazy.rs` (93).
5. `io.rs`, `stringio.rs`, `thread.rs`, `socket.rs`, `zlib.rs`, the rest by rows.
6. The removal of the by-value entries (section 12).

Unit: one file, or about 60 entries of a large one.  Unrelated files in parallel; `rt.rs` / `vm.rs` / `node.def`
one agent at a time.

### 13.4 Who can do what

* Cheaper model, mechanical: changing an entry to `cfa!` and following the compiler (each E0502 names the stale
  use; the fix is a re-read), rule E `let`s, helpers off the hot paths, `clean_files.txt`.
* Stronger model: the iterator loops shared with `inline_iter.rs`; `rt.rs` / `vm.rs` / `node.def`; `Vec<Value>`
  rewrites (a semantic choice: parent 2.4); the final removal; every unit's measurement.

## 14. Alternatives rejected

* **Keep pinning `self` / args (mostly-copying).**  Works today and is cheapest.  It is the parent's fallback,
  not the goal (full moving, precise roots), and pins exactly the youngest pages.
* **Handles / double indirection for every value held by Rust.**  Sound by construction.  A second load on every
  heap access in every build, and the table needs scopes anyway; kept for the foreign boundary only.
* **`Value<'gc>` everywhere / a `Local<'gc>` scope API (gc-arena, HandleScope).**  The whole discipline becomes a
  type error, including values produced inside a builtin.  All 92k lines at once (no per-file coexistence), and
  every allocating function would return a value tied to a borrow that excludes `&mut Ctx`.
* **Re-reading through accessor closures (`with_recv(|c, v| ..)`).**  No new types.  A closure per read nests the
  code and breaks `?`; closures on hot paths already cost measurable instructions twice (parent 11, 12.7).
* **Thread the cursor as koruby does.**  Section 5.1: no correctness gain where there is one top; an ABI change
  of every function; a separate performance item.
* **`Value: !Copy` across GC points.**  `Value` is copied by every node and slot access; a linear `Value`
  cannot sit in a `Cell` or a register operand.  `Local` gives the check where it is needed.

## 15. Open questions

For the user:

1. **One discipline for hand-written Rust in every build** (section 6): agreed, if the prototype's sp4 rows are
   within budget?  If a benchmark is over, is a small cost acceptable for the single discipline (the user's
   order puts ASTro principles above performance), or should the fallback representation (5.6) be used?
2. **@child slots in the default build** (section 6): measure it now as its own item, so that the "default build
   keeps the scan" question can be closed with a number?  Related: is `copy` / `copy_gen` meant to become the
   default build?
3. **Threading `sp`** (5.1): stays a separate performance item (todo 1.5) — or does the user want koruby's
   cursor form for its own sake?

For the lead:

4. The CodeQL gate takes about 15 minutes on sp3: in every unit's gate, or nightly with the sweep?
5. The full copy sweep's top-frame table (the previous agent's) to replace 13.3's sample.
