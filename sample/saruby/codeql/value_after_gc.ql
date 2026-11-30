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
import gc_src

module S = Stale<freshDef/1>;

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
