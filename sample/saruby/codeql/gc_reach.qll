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

/** Name of the innermost `fn` around `n` (a closure reports its enclosing fn): a line-independent key for the ratchet. */
string fnName(AstNode n) {
  exists(Function f |
    f = n.getParentNode+() and
    not exists(Function g | g = n.getParentNode+() and g.getParentNode+() = f) and
    result = f.getName().getText()
  )
  or
  not exists(Function f | f = n.getParentNode+()) and result = "<none>"
}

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

/**
 * `STATIC.get(c)` / `STATIC.set(c, v)`: heap.rs `Global`, a read / write of a pinned root cell.  The
 * extractor cannot resolve a method on a `static`, so without this they read as indirect calls
 * (163 + 58 call sites on master).
 */
predicate globalAccess(MethodCallExpr m) {
  m.getIdentifier().getText() = ["get", "set"] and
  m.getReceiver().(PathExpr).getPath().getSegment().getIdentifier().getText().regexpMatch("[A-Z][A-Z0-9_]+")
}

/** A call that resolves nowhere but is handed the Ctx: an indirect call, assumed to GC. */
predicate unresolvedCtxCall(Call c) {
  own(c) and
  not exists(c.getStaticTarget()) and
  not globalAccess(c) and
  ctxTyped(c.getAnArgument())
}

/** The declared return type head of `f` (`Esc`, `Result`, `RV`, ...). */
string retHead(Function f) { result = headName(f.getRetType().getTypeRepr()) }

/**
 * A function that only builds and returns an error: it returns the bare `Esc`, or it is named like
 * a raiser, returns a Result / RV and contains no `Ok(..)`.  It GCs (the backtrace), but only on the
 * error path, where the caller returns at once: a call to it is not counted as a GC point.
 */
predicate raiser(Function f) {
  retHead(f) = "Esc"
  or
  retHead(f) = ["Result", "RV"] and
  f.getName().getText().regexpMatch(".*(err|raise|fail).*") and
  not exists(CallExpr ok |
    ok.getEnclosingCallable() = f and
    ok.getFunction().(PathExpr).getPath().getSegment().getIdentifier().getText() = "Ok"
  )
}

/** A call to a raiser. */
predicate raiserCall(Call c) { exists(Function g | callTarget(c, g) and raiser(g)) }

/** A call that reaches an allocation / collection, not counting the error-only path (see `raiser`). */
predicate gcReaching(Call c) {
  not raiserCall(c) and (unresolvedCtxCall(c) or exists(Function g | callTarget(c, g) and mayGcFn(g)))
}

predicate mayGcFn(Function f) {
  seed(f)
  or
  exists(Call c | enclosing(c) = f and gcReaching(c))
}

/** A call expression that is a GC point. */
predicate gcCall(Call c) { own(c) and gcReaching(c) }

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
  or
  // inference gives no type for `c.hash_pairs(h)` (Vec<(Value, Value)>, observed with
  // trial/src/debug_for2.ql): take the callee's written return type instead
  exists(Call c, Function g | c = e and callTarget(c, g) and valueBufRepr(g.getRetType().getTypeRepr()))
  or
  e.(MethodCallExpr).getIdentifier().getText() = "hash_pairs"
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

/**
 * `hd.get(v)` of gc.rs `Held`: `v` is only the caller's copy for the build without `precise`, where the machine-stack
 * scan keeps it; under `precise` the call ignores it and reads the slot.  The argument is not a use of a stale Value.
 */
predicate heldGetArg(Expr use) {
  exists(MethodCallExpr m, Function g |
    m.getIdentifier().getText() = "get" and
    m.getArgList().getAnArg() = use and
    callTarget(m, g) and
    g.getParentNode().getParentNode*().(Impl).getSelfTy().(PathTypeRepr).getPath().getSegment().getIdentifier().getText() = "Held"
  )
}

/** Generic "held across a GC point" over SSA definitions chosen by `src`. */
signature predicate srcSig(Ssa::Definition def);

module Stale<srcSig/1 src> {
  /**
   * a node that assigns the same variable (`x = ..`, `let x = ..`) ends the hold; a `&mut` borrow
   * such as `v.push(..)` is also an SSA write there, but the Vec still holds what it held
   */
  predicate redef(Ssa::Definition def, CfgNode n) {
    exists(Ssa::WriteDefinition d2 |
      d2.getSourceVariable() = def.getSourceVariable() and d2 != def and d2.getControlFlowNode() = n and d2.assigns(_)
    )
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

  /**
   * A read of the variable reached from `def` over a path with a GC point and no assignment of the
   * variable.  By path, not by SSA definition: a phi after an `if`, and the borrow-writes of `v.push(..)`,
   * would each start a new SSA definition for the same held value.
   */
  predicate stale(Ssa::Definition def, Expr use) {
    src(def) and
    not heldGetArg(use) and
    exists(Ssa::Definition d | d.getSourceVariable() = def.getSourceVariable() and use = d.getARead()) and
    reach(def, use.getACfgNode(), true)
  }
}
