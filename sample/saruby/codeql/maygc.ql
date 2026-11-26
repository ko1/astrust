/**
 * @name may-GC functions and GC-point calls (sanity)
 * @description Lists the crate's functions that may GC (transitive callers of the src/gc.rs seeds,
 *              indirect Ctx calls counted as GC points) and each GC-point call, to validate the
 *              call graph before the stale-value queries.
 * @kind problem
 * @problem.severity recommendation
 * @id saruby/may-gc
 */

import gc_reach

from AstNode n, string msg
where
  exists(Function f | own(f) and mayGcFn(f) and n = f and msg = "may-gc fn " + f.getName().getText())
  or
  exists(Call c | gcCall(c) and n = c and if unresolvedCtxCall(c) then msg = "gc point (indirect): " + c.toString() else msg = "gc point: " + c.toString())
select n, loc(n) + " " + msg
