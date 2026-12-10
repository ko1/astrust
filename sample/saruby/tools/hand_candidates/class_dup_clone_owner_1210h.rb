# Class has its own dup / clone entries
p Class.instance_methods(false).include?(:dup), Class.instance_methods(false).include?(:clone)
p Class.instance_method(:dup).owner, Class.instance_method(:clone).owner
c = Class.new(String) { def hi = 1 }
p c.dup.superclass, c.clone.new.hi
