/** The facts behind visitor_completeness.ql (split out so sanity2.ql can count them). */

import rust
import gc_reach

/** The written types of the fields of struct / enum `n` (by name; own code), with the field name. */
predicate fieldType(string n, string fname, TypeRepr t) {
  exists(Struct s | own(s) and s.getName().getText() = n |
    exists(StructField f | f = s.getFieldList().(StructFieldList).getAField() and fname = f.getName().getText() and t = f.getTypeRepr())
    or
    exists(TupleField f, int i |
      f = s.getFieldList().(TupleFieldList).getField(i) and fname = i.toString() and t = f.getTypeRepr()
    )
  )
  or
  exists(Enum e | own(e) and e.getName().getText() = n |
    exists(Variant v, StructField f |
      v = e.getVariantList().getAVariant() and f = v.getFieldList().(StructFieldList).getAField() and
      fname = v.getName().getText() + "." + f.getName().getText() and t = f.getTypeRepr()
    )
    or
    exists(Variant v, TupleField f, int i |
      v = e.getVariantList().getAVariant() and f = v.getFieldList().(TupleFieldList).getField(i) and
      fname = v.getName().getText() + "." + i.toString() and t = f.getTypeRepr()
    )
  )
}

/** `t` names `Value` / `Member`, or a type that holds one, anywhere inside. */
predicate holdsValue(TypeRepr t) {
  exists(PathTypeRepr p | p = t or p.getParentNode+() = t |
    headName(p) = ["Value", "Member"] or valueBearing(headName(p))
  )
}

/** A struct / enum (by name) with a field that holds a Value (not `Value` itself). */
predicate valueBearing(string n) {
  n != "Value" and
  exists(string f, TypeRepr t | fieldType(n, f, t) and holdsValue(t))
}

/** The trait impl `i` is `impl RData for <struct n>`. */
predicate rdataImpl(Impl i, string n) {
  own(i) and
  i.getTraitTy().(PathTypeRepr).getPath().getSegment().getIdentifier().getText() = "RData" and
  n = headName(i.getSelfTy())
}

/** `e` is `self`, `&mut self`, `&mut *self` ... */
predicate selfArg(Expr e) {
  e.(PathExpr).getPath().getSegment().getIdentifier().getText() = "self"
  or
  selfArg(e.(RefExpr).getExpr())
  or
  selfArg(e.(ParenExpr).getExpr())
  or
  selfArg(e.(PrefixExpr).getExpr())
}

/** `f` is the `visit` of impl `i`, or a function it (transitively) hands `self` to. */
predicate visitsFor(Impl i, Function f) {
  f = i.getAssocItemList().getAnAssocItem() and f.getName().getText() = "visit"
  or
  exists(Function g, Call c |
    visitsFor(i, g) and c.getEnclosingCallable() = g and
    (selfArg(c.getAnArgument()) or selfArg(c.(MethodCallExpr).getReceiver())) and
    callTarget(c, f)
  )
}

/** `fname` is read as `x.fname`, or named in a record pattern, inside `f` (a closure of f too). */
bindingset[fname]
predicate mentions(Function f, string fname) {
  exists(FieldExpr fe | fe.getParentNode+() = f and fe.getIdentifier().getText() = fname)
  or
  exists(StructPatField rp | rp.getParentNode+() = f and rp.getIdentifier().getText() = fname)
  or
  // tuple struct / variant destructuring: any tuple pattern is taken to name all positions
  exists(TupleStructPat tp | tp.getParentNode+() = f and fname.regexpMatch(".*[0-9]"))
}

/** A function that visits Body payloads: free scan / visit functions and every `visit*` method. */
predicate payloadVisitor(Function f) {
  own(f) and f.getName().getText().regexpMatch("(visit|scan|rare_edges|iter_mut)\\w*")
}

/** Struct `n` is stored in a `Body` variant, or in a field of one that is (so a visitor must reach it). */
predicate payloadType(string n) {
  exists(Enum e, TypeRepr t |
    e.getName().getText() = "Body" and own(e) and t = e.getVariantList().getAVariant().getFieldList().(TupleFieldList).getAField().getTypeRepr()
  |
    exists(PathTypeRepr p | p = t or p.getParentNode+() = t | n = headName(p) and valueBearing(n))
  )
  or
  exists(string m, string f, TypeRepr t |
    payloadType(m) and fieldType(m, f, t) and
    exists(PathTypeRepr p | p = t or p.getParentNode+() = t | n = headName(p) and valueBearing(n))
  )
}

/** The field `fname` of `n` (type `t`) is declared where a visitor must handle it; `how` names the rule. */
predicate checked(string n, string fname, TypeRepr t, string how) {
  fieldType(n, fname, t) and holdsValue(t) and
  (
    exists(Impl i | rdataImpl(i, n)) and how = "RData::visit"
    or
    payloadType(n) and not exists(Impl i | rdataImpl(i, n)) and how = "a visit* / scan* / iter_mut function"
  )
}

bindingset[n, fname, how]
predicate visited(string n, string fname, string how) {
  how = "RData::visit" and
  exists(Impl i, Function f | rdataImpl(i, n) and visitsFor(i, f) and mentions(f, fname))
  or
  how = "a visit* / scan* / iter_mut function" and
  exists(Function f | payloadVisitor(f) and mentions(f, fname))
}
