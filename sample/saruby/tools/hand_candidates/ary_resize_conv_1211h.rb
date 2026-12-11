# argument conversions that resize the receiver; each_slice / each_cons convert the size again when iterated
LOG = []
k = Class.new do
  define_method(:to_int) { LOG << :to_int; 1 }
end
a = [10, 20, 30]
p a.each_slice(k.new).to_a, LOG.size; LOG.clear
p a.each_cons(k.new).to_a, LOG.size; LOG.clear
p a.each_slice(k.new).size, LOG.size; LOG.clear

def mk(n, bv, ev, keep)
  cls = Class.new(Numeric) do
    attr_reader :val
    define_method(:initialize) { |ary, val| @ary = ary; @val = val }
    define_method(:<=>) { |o| val <=> (o.is_a?(self.class) ? o.val : o) }
    define_method(:to_int) { @ary.replace(@ary.first(keep)) if @ary.size > keep; val }
    define_method(:coerce) { |o| [o, val] }
  end
  ary = (1..n).to_a
  [ary, Range.new(cls.new(ary, bv), cls.new(ary, ev))]
end
[[50, 60, 10], [5, 60, 10], [10, 60, 10], [11, 60, 10], [0, 60, 0], [1, 60, 0]].each do |b, e, kp|
  a, r = mk(100, b, e, kp); p [b, e, kp, :aref, a[r]]
  a, r = mk(100, b, e, kp); p [b, e, kp, :step, a[r.step(2)]]
  a, r = mk(100, b, e, kp); p [b, e, kp, :values_at, a.values_at(r)]
end

# values_at takes a duck-typed range, but not an arithmetic sequence
x = (0..20).to_a; r = Object.new
r.define_singleton_method(:begin) { x.clear; 0 }
r.define_singleton_method(:end) { 5 }
r.define_singleton_method(:exclude_end?) { false }
p x.values_at(r)
p(([1, 2, 3].values_at((0..2).step(2)) rescue $!.class))

# sample(n): the count's #to_int resizes the receiver; the size is read after it
ary = (1..1000).to_a; n = Object.new
n.define_singleton_method(:to_int) { ary.replace((1..50).to_a); 10 }
g = Object.new; def g.rand(lim) = 49
p((ary.sample(n, random: g) rescue $!))
ary = (1..100).to_a; g2 = Object.new; def g2.rand(lim) = lim - 1
p ary.sample(n, random: g2)
