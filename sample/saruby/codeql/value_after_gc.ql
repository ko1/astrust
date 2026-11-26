/**
 * @name Fresh heap Value held in a Rust local across a GC point
 * @description A `Value` produced by a may-GC call (a fresh, movable heap object) is bound to a
 *              local, another GC point runs, then the same local is read.  A moving collector
 *              updates value-stack slots and parks, not Rust locals (docs/gc_moving.md 2.2).
 *              The Rust form of koruby_precise's value_after_gc.ql.  One row per binding (the first
 *              stale read and the number of stale reads), tagged `[class]` (non-moving, docs 4)
 *              or `[boot]` (init code) when the source suggests it cannot matter.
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

/** The value is a class or module (non-moving space, docs/gc_moving.md 4). */
predicate classSource(Ssa::Definition def) {
  exists(Expr rhs | def.(Ssa::WriteDefinition).assigns(rhs) |
    srcCall(rhs).getStaticTarget().getName().getText().regexpMatch(
      "define_(class|module)\\w*|(new|alloc)_(class|module)\\w*|(class|module)_(new|under|at)\\w*|\\w*singleton_class\\w*|\\w*metaclass\\w*|(real_)?class_of|\\w*_class_under|\\w*_module_under|const_(get|lookup)\\w*|path2(class|module)|\\w*superclass\\w*|\\w*ancestors?\\w*")
  )
}

/** Code that runs once at start up: classes are being defined, no collection is meaningful yet. */
predicate bootFn(AstNode n) { fnName(n).regexpMatch("init|init_\\w+|\\w+_init|setup|boot\\w*|define_\\w+|install\\w*") }

from Ssa::Definition def, int first, int n, string tag
where
  first = min(Expr use | S::stale(def, use) | use.getLocation().getStartLine()) and
  n = count(Expr use | S::stale(def, use)) and
  (
    if classSource(def)
    then tag = " [class]"
    else if bootFn(def.getControlFlowNode().getAstNode()) then tag = " [boot]" else tag = ""
  )
select def.getControlFlowNode().getAstNode(),
  def.getControlFlowNode().getAstNode().getFile().getRelativePath() + ":" + first + " [" + fnName(def.getControlFlowNode().getAstNode()) + "] '" +
    def.getSourceVariable().toString() + "' bound at line " + def.getControlFlowNode().getAstNode().getLocation().getStartLine() +
    ", read after a GC point (" + n + " reads)" + tag
