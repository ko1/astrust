/**
 * Extraction / call-graph quality probe, saruby's own sources only: calls and how many resolve,
 * functions, macro calls and how many were not expanded (their arguments are then not in the AST).
 */
import rust

predicate own(AstNode n) { n.getFile().getAbsolutePath().matches("%/sample/saruby/src/%") }

from int calls, int resolved, int fns, int mcs, int mcres, int macros, int unexp, int files
where
  calls = count(Call c | own(c)) and
  resolved = count(Call c | own(c) and exists(c.getStaticTarget())) and
  fns = count(Function f | own(f)) and
  mcs = count(MethodCallExpr m | own(m)) and
  mcres = count(MethodCallExpr m | own(m) and exists(m.getStaticTarget())) and
  macros = count(MacroCall m | own(m)) and
  unexp = count(MacroCall m | own(m) and not m.hasMacroCallExpansion()) and
  files = count(File f | f.getAbsolutePath().matches("%/sample/saruby/src/%.rs"))
select files, fns, calls, resolved, mcs, mcres, macros, unexp
