/**
 * @name Value parameter read after a GC point
 * @description A `Value` parameter (receiver, argument, helper input) is read after a GC point
 *              in the function without being re-read from its slot or park (docs/gc_moving.md 2.2
 *              A / B).  Immediates and classes passed this way are fine, which the query cannot
 *              tell; it is a ratchet, as koruby_precise's param_after_gc.ql.
 * @kind problem
 * @problem.severity warning
 * @id saruby/param-after-gc
 */

import gc_reach

predicate valueParam(Ssa::Definition def) {
  exists(Param p, IdentPat pat |
    pat = p.getPat() and
    def.(Ssa::WriteDefinition).getWriteAccess() = pat.getName() and
    TI2::paramIsValue(p) and
    own(p)
  )
}

module TI2 {
  predicate paramIsValue(Param p) { p.getTypeRepr().toString() = "Value" }
}

module S = Stale<valueParam/1>;

from Ssa::Definition def, Expr use
where S::stale(def, use)
select use, loc(use) + " " +
  "Value parameter '" + def.getSourceVariable().toString() + "' used after a GC point without being re-read from a slot",
  def, def.toString()
