# Class has no #initialize of its own (it is Module#initialize); Class.new(sup) { } still works
p Class.private_instance_methods(false)
p Class.instance_method(:initialize).owner
k = Class.new(String) { def hi = 1 }
p k.superclass, k.new("a").hi
p((Class.new(Class) rescue $!.class))
p((Class.new(1, 2) rescue $!.class))
c = Class.new
p((c.send(:initialize) rescue [$!.class, $!.message]))
p Module.new { def z = 1 }.instance_methods
