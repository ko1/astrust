/**
 * @name Rust buffer of Values held across a GC point
 * @description A local Vec / array buffer of Values (invisible to every scan) is read after a GC
 *              point, or iterated by a `for` loop whose body has a GC point (docs/gc_moving.md
 *              2.4).  Kernel#inspect's ivar Vec (fixed in b1b7b72) was the `for` shape.
 * @kind problem
 * @problem.severity error
 * @id saruby/vec-after-gc
 */

import gc_reach

predicate bufDef(Ssa::Definition def) {
  bufVariable(def.getSourceVariable()) and def instanceof Ssa::WriteDefinition
}

module S = Stale<bufDef/1>;

/** `e` with adapter calls (.iter(), .enumerate(), &, ..) stripped. */
Expr iterBase(Expr e) {
  result = e
  or
  result = iterBase(e.(MethodCallExpr).getReceiver())
  or
  result = iterBase(e.(RefExpr).getExpr())
  or
  result = iterBase(e.(ParenExpr).getExpr())
}

/** `e` is (or iterates) a Value buffer. */
predicate overBuf(Expr e) {
  exists(Expr b | b = iterBase(e) |
    valueBufTyped(b) or bufVariable(b.(VariableAccess).getVariable())
  )
}

predicate forOverBuf(ForExpr f, Expr it) {
  own(f) and
  it = f.getIterable() and
  overBuf(it) and
  exists(Call c | gcCall(c) and c.getParentNode+() = f.getLoopBody())
}

from AstNode at, string msg
where
  exists(Ssa::Definition def, Expr use |
    S::stale(def, use) and
    at = use and
    msg = "Value buffer '" + def.getSourceVariable().toString() + "' read after a GC point: its Values are no roots"
  )
  or
  exists(ForExpr f | forOverBuf(f, at) and
    msg = "for over a Value buffer whose body has a GC point: the elements not yet visited are no roots")
select at, loc(at) + " [" + fnName(at) + "] " + msg
