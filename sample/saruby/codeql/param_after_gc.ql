/**
 * @name Value parameter read after a GC point
 * @description A `Value` parameter (receiver, argument, helper input) is read after a GC point
 *              in the function without being re-read from its slot or park (docs/gc_moving.md
 *              2.2 A / B).  Immediates and classes passed this way are fine, which the query cannot
 *              tell; it is a work list for the conversion, as koruby_precise's param_after_gc.ql.
 *              One row per parameter (the first stale read, the number of stale reads), tagged
 *              `[boot]` (init code, not counted) when the function runs once at start up.
 * @kind problem
 * @problem.severity warning
 * @id saruby/param-after-gc
 */

import gc_reach
import gc_src

module S = Stale<valueParamDef/1>;

from Ssa::Definition def, int first, int n, string tag
where
  first = min(Expr use | S::stale(def, use) | use.getLocation().getStartLine()) and
  n = count(Expr use | S::stale(def, use)) and
  (if bootFn(def.getControlFlowNode().getAstNode()) then tag = " [boot]" else tag = "")
select def.getControlFlowNode().getAstNode(),
  def.getControlFlowNode().getAstNode().getFile().getRelativePath() + ":" + first + " [" + fnName(def.getControlFlowNode().getAstNode()) + "] Value parameter '" +
    def.getSourceVariable().toString() + "' read after a GC point (" + n + " reads)" + tag
