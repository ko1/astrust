# A dup of a module has its own singleton chain: the original's singleton class is not an ancestor (2026-12-10)
module Base; def hi = "Base"; end
module A; extend Base; def self.own = 1; end
B = A.dup
B.extend(Module.new { def hi = "Ext" })
p A.singleton_class.ancestors.size, B.singleton_class.ancestors.size
p B.singleton_class.ancestors.include?(A.singleton_class)
p A.hi, B.hi, B.own
