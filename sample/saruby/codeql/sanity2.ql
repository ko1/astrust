/**
 * @name Extraction sanity for stale_store / visitor_completeness
 * @description One row: how many RData impls, checked (type, field) pairs and store sinks the crate
 *              has.  The gate refuses to pass below a floor, so that "0 rows" cannot be a broken
 *              extraction of impls, field types or call names.
 * @kind problem
 * @problem.severity recommendation
 * @id saruby/sanity2
 */

import gc_reach
import store_lib
import visitor_lib

from Enum body, int impls, int rdataFields, int payloadFields, int stores, int allocs
where
  body.getName().getText() = "Body" and own(body) and
  impls = count(Impl i, string n | rdataImpl(i, n)) and
  rdataFields = count(string n, string f, TypeRepr t | checked(n, f, t, "RData::visit")) and
  payloadFields = count(string n, string f, TypeRepr t, string how | checked(n, f, t, how) and how != "RData::visit") and
  stores = count(Expr o, string d | own(o) and storeSink(o, d)) and
  allocs = count(Call c | allocCall(c))
select body, "sanity2 impls=" + impls + " rdatafields=" + rdataFields + " payloadfields=" + payloadFields + " stores=" + stores + " allocs=" + allocs
