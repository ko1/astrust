# opt_ltlt: Array#<< fast path (plain Array, frozen, subclass, redefinitions), String / Integer / user <<
a = []
a << 1 << 2 << 3
p a
b = [1]
r = (b << 2)
p r.equal?(b), b

class MyAry < Array; end
m = MyAry.new
m << :a << :b
p m, m.class

f = [1, 2].freeze
begin
  f << 3
rescue => e
  p e.class, e.message
end
p f
begin
  MyAry.new.freeze << 1
rescue => e
  p e.class, e.message
end

s = +"ab"
s << "cd" << "e"
p s
p(1 << 4, -3 << 2, 1 << 70, 5 << -1)

class Foo
  def initialize; @l = []; end
  def <<(x); @l << x * 2; self; end
  attr_reader :l
end
o = Foo.new
o << 1 << 2
p o.l

# GC while pushing
g = []
20000.times { |i| g << "s#{i}" << [i] }
GC.start
p g.size, g[39999], g[0]

def pusher(x, v) x << v end
q = []
3.times { |i| pusher(q, i) }
p q

# redefinition in a subclass only
class SubR < Array
  def <<(x); super(x.to_s); end
end
sr = SubR.new
sr << 1 << 2
p sr
pusher(q, 9)
p q

# redefinition in Array itself
class Array
  alias_method :orig_ltlt, :<<
  def <<(x); orig_ltlt(x.to_s); end
end
u = []
u << 1 << 2
pusher(q, 5)
p u, q

# redefinition via prepend
module Pre
  def <<(x); super(x + 100); end
end
Array.prepend(Pre)
pusher(q, 1)
t = []
t << 1
p q, t

