/**
 * Sources shared by value_after_gc / param_after_gc / stale_store: SSA definitions whose Value can
 * be stale (docs/gc_moving.md 2.2).  `Stale<..>` itself is in gc_reach.qll.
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

/** A local bound to a fresh Value (value_after_gc's source). */
predicate freshDef(Ssa::Definition def) {
  exists(Expr rhs | def.(Ssa::WriteDefinition).assigns(rhs) and freshValue(rhs)) and own(def.getControlFlowNode().getAstNode())
}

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

/** A `Value` parameter (param_after_gc's source). */
predicate valueParamDef(Ssa::Definition def) {
  exists(Param p, IdentPat pat |
    pat = p.getPat() and
    def.(Ssa::WriteDefinition).getWriteAccess() = pat.getName() and
    p.getTypeRepr().toString() = "Value" and
    own(p)
  )
}
