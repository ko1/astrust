/**
 * Shared may-GC reachability for saruby's rooting queries (docs/gc_moving.md 2.1).
 *
 * GC point = a call whose target transitively reaches a seed in src/gc.rs (the allocation entry
 * and the explicit collections), or a call with no resolved target that is handed the Ctx
 * (closures, fn pointers, cfunc tables, dyn: funcall / yield end up here).  A call that takes
 * `&mut Ctx` but resolves to a function that never reaches a seed (ary_push) is not a GC point.
 */

import rust
import codeql.rust.dataflow.Ssa
import codeql.rust.controlflow.ControlFlowGraph
private import codeql.rust.internal.typeinference.TypeInference as TI

/** `file:line` of a node, for the text output (`codeql query run` prints no locations). */
string loc(AstNode n) { result = n.getFile().getRelativePath() + ":" + n.getLocation().getStartLine() }

/** Code of the crate under test (not std, not the vendored deps). */
predicate own(AstNode n) { exists(string p | p = n.getFile().getRelativePath() | not p.matches("codeql/test/%")) }

predicate seed(Function f) {
  f.getFile().getBaseName() = "gc.rs" and
  f.getName().getText() = ["alloc_by", "alloc_with_by", "collect", "collect_minor"]
}

/** `c` resolves to `g` (statically, or to an impl of the trait method it names). */
predicate callTarget(Call c, Function g) {
  g = c.getStaticTarget() or g = c.getARuntimeTarget()
}

/** The function or closure a call is written in. */
Callable enclosing(Call c) { result = c.getEnclosingCallable() }

/** The type of an expression is Ctx or a reference to it (inferred types print their head only). */
predicate ctxTyped(Expr e) { TI::inferType(e, _).toString() = "Ctx" }

/** A call that resolves nowhere but is handed the Ctx: an indirect call, assumed to GC. */
predicate unresolvedCtxCall(Call c) {
  own(c) and
  not exists(c.getStaticTarget()) and
  ctxTyped(c.getAnArgument())
}

predicate mayGcFn(Function f) {
  seed(f)
  or
  exists(Call c | enclosing(c) = f and (unresolvedCtxCall(c) or exists(Function g | callTarget(c, g) and mayGcFn(g))))
}

/** A call expression that is a GC point. */
predicate gcCall(Call c) {
  own(c) and
  (unresolvedCtxCall(c) or exists(Function g | callTarget(c, g) and mayGcFn(g)))
}

predicate gcNode(CfgNode n) { gcCall(n.getAstNode()) }

/** The type of a binding: Value itself (a heap handle unless shown otherwise). */
predicate valueTyped(Expr e) { TI::inferType(e).toString() = "Value" }

string bufHead() { result = ["Vec", "VecDeque", "SmallVec", "AVec"] }

/**
 * A Rust-side buffer of Values by inferred type: a Vec-like whose element type mentions Value
 * (not a `&[Value]` borrowed from the value stack: those slots are roots).
 */
predicate valueBufTyped(Expr e) {
  TI::inferType(e).toString() = bufHead() and TI::inferType(e, _).toString() = "Value"
}

string headName(PathTypeRepr p) { result = p.getPath().getSegment().getIdentifier().getText() }

/** The same by a written type (`let v: Vec<(Sym, Value)>`): inference gives nothing where `vec!` failed to expand. */
predicate valueBufRepr(TypeRepr t) {
  (headName(t) = bufHead() or t instanceof ArrayTypeRepr) and
  exists(PathTypeRepr p | p.getParentNode+() = t and headName(p) = "Value")
}

/** Variable `v` is bound as a Value buffer by some `let`. */
predicate bufVariable(Variable v) {
  exists(LetStmt ls, IdentPat pat | pat = ls.getPat() and v.getPat() = pat and own(ls) |
    valueBufRepr(ls.getTypeRepr()) or valueBufTyped(ls.getInitializer())
  )
}

/** Generic "held across a GC point" over SSA definitions chosen by `src`. */
signature predicate srcSig(Ssa::Definition def);

module Stale<srcSig/1 src> {
  /** a node that (re)writes the same variable ends the hold */
  predicate redef(Ssa::Definition def, CfgNode n) {
    exists(Ssa::Definition d2 | d2.getSourceVariable() = def.getSourceVariable() and d2 != def and d2.getControlFlowNode() = n)
  }

  predicate reach(Ssa::Definition def, CfgNode n, boolean sawGc) {
    src(def) and
    n = def.getControlFlowNode().getASuccessor() and
    (if gcNode(n) then sawGc = true else sawGc = false)
    or
    exists(CfgNode prev, boolean s0 |
      reach(def, prev, s0) and
      not redef(def, prev) and
      not prev = def.getControlFlowNode() and
      n = prev.getASuccessor() and
      (if gcNode(n) then sawGc = true else sawGc = s0)
    )
  }

  /** `d` is `def` or a phi it feeds (a read after an `if` reads the phi). */
  predicate flowsTo(Ssa::Definition def, Ssa::Definition d) {
    src(def) and d = def
    or
    exists(Ssa::Definition m | flowsTo(def, m) and m = d.(Ssa::PhiDefinition).getAnInput())
  }

  predicate stale(Ssa::Definition def, Expr use) {
    exists(Ssa::Definition d | flowsTo(def, d) and use = d.getARead()) and
    reach(def, use.getACfgNode(), true)
  }
}
