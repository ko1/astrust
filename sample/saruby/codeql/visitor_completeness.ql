/**
 * @name Heap payload field holding a Value that no visitor visits
 * @description `RData::visit` has an empty default (object.rs), so a payload whose struct gets a
 *              new `Value` field compiles without tracing it.  For every struct that implements
 *              `RData`, and every struct reachable from a `Body` variant (RHash, ProcData, ...),
 *              a field whose type contains `Value` / `Member` (directly, or in Vec / Option /
 *              tuple / array / Cell, or as a struct / enum that itself holds one) must be
 *              mentioned (`self.f`, a record pattern, or a delegating callee) in its visitor.
 *              RData structs: the `visit` method and the functions it hands `self` to.  Body
 *              payloads: any function named visit* / scan* in the crate (the visitor of a Body
 *              variant is a free function in gc.rs / vm.rs, not a method).  The check is
 *              "mentioned", not "visited with the right call": a field that is read but not
 *              passed to the visitor is not caught.  Reports (type, field).
 * @kind problem
 * @problem.severity error
 * @id saruby/visitor-completeness
 */

import visitor_lib

from string n, string fname, TypeRepr t, string how
where
  checked(n, fname, t, how) and
  // an enum's variant fields are visited by a match, not by name: only structs are judged
  not fname.matches("%.%") and
  not visited(n, fname, how)
select t, loc(t) + " [" + n + "] field '" + fname + "' holds a Value but " + how + " never mentions it"
