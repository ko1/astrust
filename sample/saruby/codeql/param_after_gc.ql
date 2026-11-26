/**
 * @name Value parameter read after a GC point
 * @description A `Value` parameter (receiver, argument, helper input) is read after a GC point
 *              in the function without being re-read from its slot or park (docs/gc_moving.md
 *              2.2 A / B).  Immediates and classes passed this way are fine, which the query cannot
 *              tell; it is a work list for the conversion, as koruby_precise's param_after_gc.ql.
 *              One row per parameter (the first stale read, the number of stale reads).
 * @kind problem
 * @problem.severity warning
 * @id saruby/param-after-gc
 */

import gc_reach

predicate valueParam(Ssa::Definition def) {
  exists(Param p, IdentPat pat |
    pat = p.getPat() and
    def.(Ssa::WriteDefinition).getWriteAccess() = pat.getName() and
    p.getTypeRepr().toString() = "Value" and
    own(p)
  )
}

module S = Stale<valueParam/1>;

from Ssa::Definition def, int first, int n
where
  first = min(Expr use | S::stale(def, use) | use.getLocation().getStartLine()) and
  n = count(Expr use | S::stale(def, use))
select def.getControlFlowNode().getAstNode(),
  def.getControlFlowNode().getAstNode().getFile().getRelativePath() + ":" + first + " [" + fnName(def.getControlFlowNode().getAstNode()) + "] Value parameter '" +
    def.getSourceVariable().toString() + "' read after a GC point (" + n + " reads)"
