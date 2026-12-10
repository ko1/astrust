# Module.used_modules; Module.used_refinements in CRuby's order (by refined class, latest first)
module RA; refine(String) { def a = 1 }; refine(Integer) { def b = 2 }; end
module RB; refine(Array) { def c = 3 }; end
module RC; refine(String) { def d = 1 }; end
using RA
using RB
using RC
p Module.used_modules
p Module.used_refinements.map { |r| [r.target, r.class] }
