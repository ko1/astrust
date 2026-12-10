def t(label)
  r = begin; yield; rescue Exception => e; "#{e.class}: #{e.message[0, 60].gsub(/0x\h+/, 'X')}"; end
  puts "#{label}: #{r.inspect}"
end
class A
  def foo; :a; end
  def priv; 1; end
  def prot; 2; end
  private :priv
  protected :prot
end
class B < A; def foo; :b; end; end
class MM
  def method_missing(n, *a); n == :zork ? [:mm, n] : super; end
  def respond_to_missing?(n, p = false); n == :zork || super; end
end
t("basic") { [A.new, B.new, A.new].map(&:foo) }
t("private") { [A.new].map(&:priv) }
t("protected") { [A.new].map(&:prot) }
t("mm") { [MM.new, MM.new].map(&:zork) }
t("mm_nomethod") { [MM.new].map(&:other) }
t("redef_mid_loop") do
  o = A.new; r = []
  [0, 1, 2, 3].each { |j| A.class_eval { define_method(:foo) { j } }; r << [o, o].map(&:foo) }
  r
end
t("redef_inside_block") do
  o = A.new; r = []; pr = :foo.to_proc
  [o, o, o, o].each_with_index { |x, j| A.class_eval { define_method(:foo) { "v#{j}" } } if j == 2; r << pr.call(x) }
  r
end
t("remove_method") do
  o = B.new; r = []; pr = :foo.to_proc
  r << pr.call(o); B.send(:remove_method, :foo); r << pr.call(o)
  A.send(:remove_method, :foo); r << (pr.call(o) rescue $!.class)
  A.class_eval { def foo; :restored; end }; r << pr.call(o)
  r
end
t("undef") do
  class U; def u; 1; end; end
  o = U.new; pr = :u.to_proc; r = [pr.call(o)]
  U.send(:undef_method, :u); r << (pr.call(o) rescue $!.class)
  r
end
t("singleton") do
  a = A.new; b = A.new; pr = :bar.to_proc
  r = [(pr.call(a) rescue $!.class)]
  def a.bar; :sing; end
  r << pr.call(a) << (pr.call(b) rescue $!.class)
  r
end
t("include_mid") do
  mod = Module.new { def inc; :inc; end }
  o = A.new; pr = :inc.to_proc
  r = [(pr.call(o) rescue $!.class)]
  A.include(mod); r << pr.call(o)
  r
end
t("prepend_mid") do
  mod = Module.new { def foo; [:pre, super]; end }
  o = B.new; pr = :foo.to_proc
  r = [pr.call(o)]
  B.prepend(mod); r << pr.call(o)
  r
end
t("subclasses") { cs = Class.new(A) { def foo; :sub; end }; [A.new, cs.new, B.new].map(&:foo) }
t("visi_change") do
  o = A.new; pr = :foo.to_proc; r = [pr.call(o)]
  A.send(:private, :foo); r << (pr.call(o) rescue $!.class)
  A.send(:public, :foo); r << pr.call(o)
  r
end
t("many_classes") do
  cs = Array.new(300) { |i| Class.new { define_method(:v) { i } } }
  (cs + cs).map { |k| k.new }.map(&:v).sum
end
t("gc") do
  s = 0
  20000.times { |i| s += [i.to_s, "a" * (i % 7)].map(&:size).sum; Class.new { def z; 1; end }.new.then(&:z) if i % 500 == 0 }
  s
end
t("gc_count_rises") { g = GC.count; 30000.times { |i| [i.to_s, i.to_s].map(&:size) }; GC.count > g }
