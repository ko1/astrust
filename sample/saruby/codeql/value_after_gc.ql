/**
 * @name Fresh heap Value held in a Rust local across a GC point
 * @description A `Value` produced by a may-GC call (a fresh, movable heap object) is bound to a
 *              local, another GC point runs, then the same local is read.  A moving collector
 *              updates value-stack slots and parks, not Rust locals (docs/gc_moving.md 2.2).
 *              The Rust form of koruby_precise's value_after_gc.ql.
 * @kind problem
 * @problem.severity error
 * @id saruby/value-after-gc
 */

import gc_reach

/** `e` is a may-GC call returning Value, possibly behind `?` / parentheses. */
predicate freshValue(Expr e) {
  gcCall(e) and valueTyped(e)
  or
  freshValue(e.(TryExpr).getExpr()) and valueTyped(e)
  or
  freshValue(e.(ParenExpr).getExpr())
  or
  // `funcall(c, ..)?` where the call is RV: the `?` is the Value
  gcCall(e.(TryExpr).getExpr()) and valueTyped(e)
}

predicate fresh(Ssa::Definition def) {
  exists(Expr rhs | def.(Ssa::WriteDefinition).assigns(rhs) and freshValue(rhs)) and own(def.getControlFlowNode().getAstNode())
}

module S = Stale<fresh/1>;

/** The innermost call under `e` (through `?` / parentheses). */
Call srcCall(Expr e) {
  result = e or result = srcCall(e.(TryExpr).getExpr()) or result = srcCall(e.(ParenExpr).getExpr())
}

/** The value is a class or module (non-moving space, docs/gc_moving.md 4): reported with a tag, not counted as stale. */
predicate classSource(Ssa::Definition def) {
  exists(Expr rhs | def.(Ssa::WriteDefinition).assigns(rhs) |
    srcCall(rhs).getStaticTarget().getName().getText().regexpMatch(
      "define_(class|module)\\w*|(new|alloc)_(class|module)|(class|module)_(new|under)|\\w*singleton_class\\w*|\\w*metaclass\\w*|(real_)?class_of")
  )
}

from Ssa::Definition def, Expr use, string tag
where
  S::stale(def, use) and
  if classSource(def) then tag = " [class]" else tag = ""
select use, loc(use) + " " +
  "heap Value in '" + def.getSourceVariable().toString() + "' (from $@) read after a GC point: stale under moving GC" + tag,
  def, def.toString()
