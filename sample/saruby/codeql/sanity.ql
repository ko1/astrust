/**
 * @name Extraction / call-graph sanity for the gate
 * @description One row: files, functions, calls, resolved calls, may-GC functions, GC-point calls
 *              of the crate.  The gate refuses to pass when these fall below a floor (a broken
 *              extraction or a missing seed would otherwise look like "0 findings").
 * @kind problem
 * @problem.severity recommendation
 * @id saruby/sanity
 */

import gc_reach

from Enum body, int files, int fns, int calls, int resolved, int gcfns, int gccalls
where
  body.getName().getText() = "Body" and own(body) and
  files = count(File f | f.getBaseName().matches("%.rs") and not f.getRelativePath().matches("codeql/test/%")) and
  fns = count(Function f | own(f)) and
  calls = count(Call c | own(c)) and
  resolved = count(Call c | own(c) and exists(c.getStaticTarget())) and
  gcfns = count(Function f | own(f) and mayGcFn(f)) and
  gccalls = count(Call c | gcCall(c))
select body, "sanity files=" + files + " fns=" + fns + " calls=" + calls + " resolved=" + resolved + " gcfns=" + gcfns + " gccalls=" + gccalls
