/** The sinks behind stale_store.ql (split out so sanity2.ql can count them). */

import gc_reach
import gc_src

string calleeName(Call c) {
  result = c.(MethodCallExpr).getIdentifier().getText()
  or
  result = c.(CallExpr).getFunction().(PathExpr).getPath().getSegment().getIdentifier().getText()
}

/** A value-constructing call: a variant / tuple struct (`Some(x)`, `Body::Range(a, b, _)`) or `Box::new`. */
predicate ctorCall(CallExpr c) {
  exists(string n | n = calleeName(c) | n.regexpMatch("[A-Z].*") or n = ["new", "from"] and c.getFunction().(PathExpr).getPath().getQualifier().getSegment().getIdentifier().getText() = "Box")
}

/** `result` holds `e` as an element (parentheses, `&`, tuple / array / struct literal field, `Some(..)`, `Box::new(..)`). */
Expr wrapper(Expr e) {
  result.(ParenExpr).getExpr() = e
  or
  result.(RefExpr).getExpr() = e
  or
  result.(CastExpr).getExpr() = e
  or
  result.(TupleExpr).getAField() = e
  or
  result.(ArrayListExpr).getAnExpr() = e
  or
  result.(StructExpr).getStructExprFieldList().getAField().getExpr() = e
  or
  result.(Call).getAnArgument() = e and ctorCall(result)
}

Expr outerOf(Expr e) { result = e or result = outerOf(wrapper(e)) }

predicate allocCall(Call c) {
  calleeName(c) = ["alloc", "alloc_with", "alloc_with_flags", "alloc_fixed", "alloc_by", "alloc_with_by"] and own(c)
}

/** A setter of a heap container, by name (the holder is an Array / Hash / object / env / class). */
bindingset[n]
predicate setterName(string n) {
  n.regexpMatch("(ary|array|hash|ivar|iv|env|cvar|gvar|const|range|struct|slot|obj|class|cls|proc|stack|frame|cref)_\\w*(set|push|store|insert|aset|put|unshift|concat|fill|replace|write|init)\\w*")
  or
  n.regexpMatch("set_(ivar|iv|const|cvar|gvar|slot|env|ary|hash|field|elem|stack|local)\\w*")
}

/** `r` is a local variable bound to a plain (non-heap) buffer, or any bare variable: not a heap place. */
predicate localReceiver(Expr r) {
  exists(Expr s | s = stripRef(r) | s instanceof VariableAccess and not ctxTyped(s))
}

Expr stripRef(Expr e) {
  result = e
  or
  result = stripRef(e.(RefExpr).getExpr())
  or
  result = stripRef(e.(ParenExpr).getExpr())
  or
  result = stripRef(e.(PrefixExpr).getExpr())
}

/** `a` is the holder a setter writes into: its first argument that is not the Ctx (`c.ary_push(a, v)`, `hash_set(c, h, k, v)`). */
predicate holderArg(Call c, Expr a) {
  exists(int i | a = c.getPositionalArgument(i) and not ctxTyped(a) and forall(int j | j in [0 .. i - 1] | ctxTyped(c.getPositionalArgument(j))))
}

/** `o` is stored by a heap / root write; `d` says which. */
predicate storeSink(Expr o, string d) {
  exists(AssignmentExpr a | a.getRhs() = o |
    a.getLhs() instanceof FieldExpr and d = "a field assignment"
    or
    a.getLhs() instanceof IndexExpr and d = "an element assignment"
    or
    a.getLhs().(PrefixExpr).getOperatorName() = "*" and d = "a deref assignment"
  )
  or
  exists(MethodCallExpr m, string n | m.getAnArgument() = o and n = m.getIdentifier().getText() |
    n = ["set", "set_wb", "store", "replace", "set_unchecked"] and d = "." + n + "()"
    or
    n = ["push", "push_back", "push_front", "insert", "extend", "append", "resize", "fill", "extend_from_slice"] and
    (not localReceiver(m.getReceiver()) or ctxTyped(m.getReceiver())) and
    d = "." + n + "() on a non-local buffer"
    or
    setterName(n) and not holderArg(m, o) and d = "." + n + "()"
  )
  or
  exists(CallExpr call0, Call call, string n | call = call0 and call.getAnArgument() = o and n = calleeName(call) and setterName(n) and not holderArg(call, o) and d = n + "()")
}

/** The sink `d` of a stale read `use` (`alloc`-builders by direct position, not by a wrapper chain). */
predicate sinkOf(Expr use, string d) {
  exists(Expr o | o = outerOf(use) and storeSink(o, d))
  or
  exists(Call ac, Expr a |
    allocCall(ac) and a = ac.getAnArgument() and not a instanceof ClosureExpr and use.getParentNode*() = a and
    not exists(ClosureExpr cl | use.getParentNode+() = cl and cl.getParentNode*() = a) and
    d = "the payload given to " + calleeName(ac) + "()"
  )
}
