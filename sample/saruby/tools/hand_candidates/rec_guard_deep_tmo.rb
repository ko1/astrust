# the inspect recursion guard stays O(1) per entry at depth (SystemStackError of a self-referencing user inspect)
x = Object.new
def x.inspect; [self].inspect; end
begin; x.inspect; rescue SystemStackError => e; puts e.class; end
a = []; a << [a]
puts a.inspect
h = {}; h[:a] = h
puts h.inspect
