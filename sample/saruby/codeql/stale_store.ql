/**
 * @name Stale Value stored into the heap or a root
 * @description A `Value` that was bound before a GC point (a fresh result held in a local, or a
 *              Value parameter) is read after the point and the read is stored: a field / element
 *              assignment, `Cell::set` / `Member::set` / park `set`, `push` / `insert` on a
 *              non-local buffer, an ary / hash / ivar / env / const setter, or a payload built
 *              for `alloc` / `alloc_with` (the builder runs before the collection, so a value
 *              already stale when it is read there is stored stale).  A moving collector does not
 *              update the local, so the store writes a dead address into a visited slot
 *              (review2.md 1, "stale_heap_store").  Tagged `[class]` / `[boot]` as value_after_gc.
 * @kind problem
 * @problem.severity error
 * @id saruby/stale-store
 */

import gc_reach
import gc_src
import store_lib

module F = Stale<freshDef/1>;

module P = Stale<valueParamDef/1>;

/** `e` is read from a binding that is stale at `use` (kind: where the binding came from). */
predicate staleUse(Ssa::Definition def, Expr use, string kind) {
  F::stale(def, use) and kind = "fresh"
  or
  P::stale(def, use) and kind = "param"
}

/** A stale binding captured by the closure that `alloc_with` runs to build the payload. */
predicate captureSink(Ssa::Definition def, Expr use, string kind, string d) {
  exists(Call ac, ClosureExpr cl |
    allocCall(ac) and cl = ac.getAnArgument() and use = def.getSourceVariable().getAnAccess() and use.getParentNode+() = cl and
    (
      F::reach(def, cl.getACfgNode(), true) and kind = "fresh"
      or
      P::reach(def, cl.getACfgNode(), true) and kind = "param"
    ) and
    d = "the payload closure of " + calleeName(ac) + "()"
  )
}

predicate row(Ssa::Definition def, Expr use, string kind, string d) {
  staleUse(def, use, kind) and sinkOf(use, d)
  or
  captureSink(def, use, kind, d)
}

from Ssa::Definition def, Expr use, string kind, string d, string tag
where
  own(use) and
  row(def, use, kind, d) and
  (
    if classSource(def)
    then tag = " [class]"
    else if bootFn(use) then tag = " [boot]" else tag = ""
  )
select use,
  loc(use) + " [" + fnName(use) + "] stale " + kind + " Value '" + def.getSourceVariable().toString() + "' stored by " + d + tag
