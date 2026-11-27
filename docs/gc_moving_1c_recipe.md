# Converting a builtin file to the slot ABI: the recipe

For the agent converting one file of `sample/saruby/src/builtins/` (or helpers in `rt.rs` / `vm.rs` / `kernel.rs`).
Design and reasons: `docs/gc_moving_1c.md`.  Types: `sample/saruby/src/args.rs`.  Worked example: Array#inspect / == /
eql? / include? in `builtins/array_methods.rs`.

**The goal and the number.**  `GC=copy` with **no machine-stack scan** must run everything: a `Value` in a Rust
local is not a root and goes stale when its object moves.  The project's headline number is the count of t/hand
files that pass `tools/moving_gate.rb` (step 6).  Your unit is done when its files' crashes are gone and no file that
passed stops passing.

## 0. The one rule

After any call that takes `&mut Ctx` (allocation, `funcall`, `yield*`, `inspect_value`, `rb_eq`, raising, …) every
heap `Value` you read **before** it is stale.  Read it again from a root: a staged slot (`Args`), a park slot, a `Vm`
field.  The compiler enforces this for values bound with `.read(c)`; nothing enforces it for a plain `Value` in a
`let`, so do not make those.

## 1. Set up the file (once)

```rust
use crate::args::Rooted;          // .read(c) / .v(c) on roots
use crate::{cfa, cfa_pairs};
```

In the file's `init` (where it registers its methods), keep one list of the converted entries:

```rust
cfa_pairs!(a_inspect, a_eq, a_eql, a_include);   // add each entry you convert
```

(`tools/heap_audit.rb` fails if a `cfa!` entry is missing from it.)  Registration (`define_cfunc(c, k, "==", a_eq, 1)`,
`d(c, ...)`) does **not** change, and other files that call `a_eq(c, v, &[w], blk)` keep compiling: a converted builtin
still has a by-value entry of the old type.

## 2. Convert an entry

**Start with the script**: `python3 tools/cfa_convert.py src/builtins/FILE.rs` (in `sample/saruby`; `--dry` to look
first, `--only=name,name` for some entries).  It does this section's rewrite for every `cfn!(name, |c, slf, a, blk|
..)` entry it can do without understanding the body, adds the names to the file's `cfa_pairs!`, and lists the
entries it left alone as `MANUAL` with the reason; those you convert by hand as below.  With `--plain-fn` it also
converts entries written as plain `fn name(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk) -> RV { .. }` (any
parameter names) into `cfa!(name, |c, a, blk| { .. });` — check that each such function really is a method entry.
String literals are never rewritten.  After the script:
compile, fix what the compiler says (step 3), then steps 4 – 6.  The script makes every use of the receiver and of an
argument a fresh read, which is correct but not tuned; it does nothing about values made inside the body (step 5).

Before:

```rust
cfn!(a_foo, |c, slf, a, blk| {                       // or: pub fn a_foo(c: &mut Ctx, slf: Value, a: &[Value], blk: Blk) -> RV {
    let o = a[0];
    let s = c.str_new(b"x");                         // GC point
    c.ary_push(slf, s);                              // slf is stale here under a moving collector
    Ok(o)                                            // o too
});
```

After:

```rust
cfa!(a_foo, |c, a, blk| {                            // a: Args; there is no `slf` and no `&[Value]`
    let (slf, o) = (a.recv(), a.arg(0));             // Arg handles: Copy, valid for the whole call
    let s = c.str_new(b"x");
    c.ary_push(slf.v(c), s);                         // read at the use
    Ok(o.v(c))
});
```

| old | new |
|---|---|
| `slf` | `a.recv()` (an `Arg`); its value now: `a.recv().v(c)` in an argument position, `a.recv().read(c)` to bind |
| `a[i]` | `a.arg(i)` (panics if absent, like `a[i]`: fixed arity) |
| `a.get(i)` / `a.first()` | `a.get(i)` → `Option<Arg>` |
| `a.len()`, `a.is_empty()` | the same |
| `&a[1..]`, `&a[..n]` | `a.from(1)`, `a.first_n(n)` (still `Args`) |
| passing all arguments on at once: `funcall(c, x, mid, a, blk)`, `enum_for(c, slf, sym, a, ..)` | `&a.vals(c)` in the argument position (a `&[Value]`; the callee stages or only inspects them).  Never bind it or keep it across a call |
| `check_argc(c, a, 0, 1)?` | `a.check_argc(c, 0, 1)?` |
| `blk` | unchanged |
| `kw_arg(c, a)` | `a.kw(c)` → `Option<Arg>`: the keyword Hash's slot (read it with `.v(c)` at each use) |
| `let (pos, kw) = kw_split(c, a);` | `let (pos, kw) = a.kw_split(c);` → `(Args, Option<Arg>)`: `pos` is the positional part (`pos.arg(i)`, `pos.len()`), `kw` the Hash's slot.  The Hash stays rooted; do not copy it out |
| `puts_bytes(c, a)` | `puts_args(c, a)` (kernel.rs) |

Inside a payload borrow the context cannot be read (`let v = c.ary_mut(x.v(c)); v.push(y.v(c))` and
`let d = rt_mut(c, t); d.f = x.v(c);` are borrow errors): use `y.raw()` there — no GC point can run while a payload
reference lives — or write it as one expression (`rt_mut(c, t).f = x.v(c);` compiles: the argument is read before
the borrow starts).

**Block cfuncs** (`CBlockFn`: `fn(c, data: Value, args: &[Value], blk, outer)`, made with `Block::cfunc`) are not
covered by `cfa!` yet: `data` and `args` arrive by value.  The collector keeps the block's own copy of `data`
current, but not yours.  If the body needs `data` (or an argument) after a GC point, park it at entry —
`c.park(1, |c, p| { p.set(0, data); ... p.get(0) ... })` — that is the right form until block cfuncs get slots too.

`.v(c)` is for argument positions only: `f(c, x.v(c))`, `c.method(x.v(c), y)`.  **Never** `let v = x.v(c);`
(heap_audit rejects it).  To bind, use `let v = x.read(c);` and then `v.v()` in argument positions: the compiler
stops you from using `v` after the next `&mut Ctx` call.

## 3. What the compiler says, and the fix

* `error[E0502]: cannot borrow *c as mutable because it is also borrowed as immutable … immutable borrow later
  used here` — you used a `Local` (from `.read(c)`) after a call that may collect.  Fix: read the root again after
  the call (`let v = x.read(c);` again, or `x.v(c)` at the use).  Do not "fix" it by changing `.read(c)` to
  `.v(c)` in a `let`.
* `expected Value, found Arg` — add `.v(c)` at that argument.
* `expected impl Rooted / &Slot, found Value` — a helper was converted (step 4) and you hold only a value: if the
  value came from a root, pass the root (`a.arg(0)`, `p.slot(0)`, `&c.vm().field`); if it is a value you just made,
  see step 5; if you are in an unconverted function, wrap: `crate::args::rooted(c, v, |c, r| helper(c, r))`.
* `cannot find value slf` — you left an old use; replace as in the table.
* A closure that captured `slf` / `a[0]` by value (`|c| { … slf … }`): capture the `Arg` instead (it is `Copy`) and
  read it inside.

## 4. Helpers that take `Value`

A helper `fn h(c: &mut Ctx, v: Value, …)` is fine **only if** it does not read `v` after its first GC point.
Otherwise change the parameter to `impl Rooted` and read it at each use, exactly as in step 2:

```rust
pub fn ary_inspect(c: &mut Ctx, slf: impl Rooted) -> RV { … c.ary_len(slf.v(c)) … }
```

The compiler then lists every caller; fix each as in step 3.  If the helper lives in **another** file that someone
else is converting, do not edit it: wrap your call in `crate::args::rooted` only if you hold a bare value, and note
the helper in your report.  The shared helpers everyone depends on are listed in `docs/gc_moving_1c.md` 13.3 and are
converted first, by one agent.

## 5. Other sources of stale values

* **Roots read once and reused (rule E):** `let lf = c.vm().loaded_features.get(); … allocate … use(lf)`.  Delete the
  `let`; read `c.vm().loaded_features.get()` at each use, or pass `&c.vm().loaded_features` (a `&Cell<Value>` is a
  `Rooted`).  Class fields (`c_array`, `e_*`, `m_*`) do not move: reading them once is fine.
* **A value you produced** (`let s = c.str_new(..)`) and need after another GC point: park it.
  ```rust
  c.park(1, |c, p| {
      p.set(0, c.str_new(b"["));
      …                                  // GC points
      c.rstring_mut(p.get(0)).b.push(b']');   // p.get(i) at the use; p.slot(i) is a Rooted for helpers
      Ok(p.get(0))
  })
  ```
  A value used only in the very next call (`let s = c.str_new(..); c.ary_push(x.v(c), s);`) needs nothing.
* **Elements read from a payload** (`let x = c.ary_get(v, i)`) and used after a GC point: read the element again
  by index, or park it.
* **`Vec<Value>` / `&[Value]` kept across a GC point** (`a.to_vec()` then a loop that calls Ruby): iterate by index
  over the rooted source, or keep the values in a parked Ruby Array.  (`docs/gc_moving.md` 2.4.)
* **A pre-GC copy stored into an object or a slot** (the collector then finds a dead address in something it
  scans: the crash shows in a `visit` function or `visit_ctx`, far from the cause).
  ```rust
  let e = RData { src: slf, args: a.to_vec() };      // copies taken here
  let buf = c.str_new(..);                           // GC point
  c.alloc_data(klass, e)                             // stale copies stored: wrong
  ```
  Build the payload **after** the last GC point, from fresh reads (`src: slf.v(c)`), or allocate first and fill
  the fields through the accessor afterwards.  The same for `base[i].set(v)` / `p.set(i, v)` with a `v` read
  before a GC point, and for `ivar_set_raw(c, obj, id, v)` / `hash_aset(c, h, k, v)` where `obj` / `h` / `v` were
  read before one: read them again in the argument list.
* **Node-side helpers** (`rt.rs` `srb_*`, hand-written EVAL bodies in `node.def`): their `Value` parameters are
  node children.  Under feature `precise` each child is kept in a staged slot (`child_keep!`), but the helper gets
  a copy.  A helper that reads a child after a GC point takes the slot (`&Slot`) instead and the EVAL body passes
  the child's `Keep` slot; a child that the helper forwards at once (to `funcall`, a staged call) may stay a value.
  These are on the hot path: stronger model, sp4 numbers, `node.def` changes regenerate `src/node_*.rs`
  (`ruby saruby_gen.rb --input=node.def --output-dir=src`) and both are committed.
* **Loops:** read the roots once per stretch that has no GC point, not at every use, and do GC-free inner work on
  values.  A function that takes `&Ctx` (not `&mut`) cannot collect, so `Local`s live across it.  Example: `a_eq`
  with `eq_quick`.  This matters only for hot methods; correctness first.

## 6. Build and gate (one command per line)

```sh
cd sample/saruby
make                                                  # default build: 0 warnings (grep -c '^warning' in the log)
ruby tools/heap_audit.rb | tail -n 1                  # total must stay 396; no "raw read" / "cfa_pairs" errors
make GC=copy FEATURES="gc_check precise"              # the moving build, no stack scan possible
ruby tools/moving_gate.rb --list LIST --out OUT --base BASE/state.tsv ./saruby
```

* `LIST`: the t/hand files your file owns (from `tools/moving_worklist.rb`, the lead gives it), while you work; the
  whole list (no `--list`) once before you report.
* `BASE/state.tsv`: the state of the commit you started from (the lead gives it, or run the gate on it first).
* It prints `HEADLINE pass N of M (crash X, timeout Y)` and each file whose class changed, and exits 1 if a file
  that passed no longer does.  Exit 2 means the run is invalid (wrong binary, address-space limit): fix the run, do
  not report a number from it.  Never run it under `prlimit --as` / `ulimit -v`.
* A crash that remains: `SARUBY_GC_STRESS=1 SARUBY_GC_PRECISE_ALL=1 gdb -batch -ex run -ex bt --args ./saruby FILE`
  (cwd t/hand).  The top frames are usually an accessor; the function that kept the stale value is the first
  non-accessor frame — or its caller, if it was handed a stale value.
* Comparing lists of file names with `comm` / `sort`: set `LC_ALL=C` for both (without it the two tools can order
  names differently and `comm` prints spurious lines).  `moving_gate.rb --base` does the comparison for you.
* Before reporting: the gate again with `--interval 7` and `--interval 17`.
* After the copy build, `make` again restores the default binary (`.features` must not be committed).
* Then the usual gates for a merge (t/hand of the default build against CRuby master; the lead says which).

## 7. What needs a measurement, and what does not

* Needs sp4 (`bench-lease`): entries on the standard benchmarks' hot paths — Array / Hash / String / Integer / Range
  iteration and element access, `inline_iter.rs` loops, anything in `rt.rs` / `vm.rs` / `node.def`.  Those go to the
  stronger model.
* Does not: everything else.  A converted call costs a few instructions more per root read; that is accepted
  (user, 2026-11-28).  Do not spend time on micro-optimizing cold builtins.

## 8. Report

Lead with the headline number before and after (same list, same interval), then: entries converted / left in the
file, helpers converted, helpers in other files you could not touch, files that changed class, anything you did not
verify.  Commit per working step; no `.features`; no push.
