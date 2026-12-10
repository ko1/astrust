# Array#<=> / == / eql? with inline element comparisons: mixed types, redefined <=>, recursion, GC
def t(label)
  r = begin; yield; rescue Exception => e; "#{e.class}: #{e.message}"; end
  puts "#{label}: #{r.inspect}"
end

# mixed element types
t("int")      { [1, 2, 3] <=> [1, 2, 4] }
t("int eq")   { [1, 2, 3] <=> [1, 2, 3] }
t("len")      { [1, 2] <=> [1, 2, 3] }
t("len2")     { [1, 2, 3] <=> [1, 2] }
t("empty")    { [] <=> [] }
t("flo")      { [1.5, 2.5] <=> [1.5, 2.0] }
t("int flo")  { [1, 2] <=> [1.0, 3.0] }
t("nan")      { [Float::NAN] <=> [1.0] }
t("nan2")     { [1, Float::NAN] <=> [1, Float::NAN] }
t("str")      { ["a", "b"] <=> ["a", "c"] }
t("str eq")   { ["a", "b"] <=> ["a", "b"] }
t("sym")      { [:a, :b] <=> [:a, :c] }
t("sym eq")   { [:a, :b] <=> [:a, :b] }
t("sym str")  { [:a] <=> ["a"] }
t("sym ord")  { [:b, :a] <=> [:a, :z] }
t("mixed")    { [1, "a", :b, 2.0] <=> [1, "a", :b, 3.0] }
t("incomp")   { [1, "a"] <=> [1, 2] }
t("nil el")   { [nil] <=> [nil] }
t("nil el2")  { [nil] <=> [1] }
t("not ary")  { [1] <=> 1 }
t("big")      { [2**70, 1] <=> [2**70, 2] }
t("nested")   { [[1, 2], [3]] <=> [[1, 2], [4]] }
t("nested eq"){ [[1, 2], [3]] <=> [[1, 2], [3]] }

# subclasses / user <=>
class MyStr < String; end
t("substr")   { [MyStr.new("a")] <=> ["b"] }
class UC; include Comparable; attr_reader :v; def initialize(v); @v = v; end; def <=>(o); @v <=> o.v; end; end
t("user")     { [UC.new(1), 2] <=> [UC.new(1), 3] }
t("user2")    { [1, UC.new(5)] <=> [1, UC.new(4)] }
class NilCmp; def <=>(o); nil; end; end
t("nil res")  { [NilCmp.new] <=> [NilCmp.new] }
class Co; def <=>(o); 0; end; end
t("co")       { [1, Co.new, 3] <=> [1, Co.new, 4] }
t("int vs obj") { [1] <=> [Co.new] }

# coerce
class Cz; def coerce(o); [o, 5]; end; end
t("coerce")   { [3] <=> [Cz.new] }

# recursion
a = [1]; a << a
t("rec self")  { a <=> a }
b = [1]; b << b
t("rec pair")  { a <=> b }
t("rec ==")    { a == b }
t("rec eql")   { a.eql?(b) }
t("rec eq self") { a == a }
c = [1, 2]; c << c
d = [1, 3]; d << d
t("rec diff")  { c <=> d }
e = [1, 2]; e << e
t("rec same prefix") { c <=> e }
t("rec hash")  { a.hash == a.hash }
t("rec ary in ary") { [a] <=> [b] }

# == / eql?
t("eq int")    { [1, 2] == [1, 2] }
t("eq neq")    { [1, 2] == [1, 3] }
t("eq flo")    { [1, 2.0] == [1, 2] }
t("eql flo")   { [1, 2.0].eql?([1, 2]) }
t("eql eq")    { [1, 2.0, "a", :b].eql?([1, 2.0, "a", :b]) }
t("eq len")    { [1] == [1, 2] }
t("eq nan")    { [Float::NAN] == [Float::NAN] }
n = Float::NAN
t("eq nan same") { [n] == [n] }
t("eql nan same") { [n].eql?([n]) }
t("eq user")   { [UC.new(1)] == [UC.new(1)] }
class EqU; def ==(o); true; end; end
t("eq user ==") { [1, EqU.new] == [1, 5] }
t("eq user ==2") { [EqU.new] == [5] }
t("eq to_ary") { o = Object.new; def o.to_ary; [1]; end; def o.==(x); true; end; [1] == o }
t("eq str")    { ["a", "b"] == ["a", "b"] }
t("eq sym")    { [:a] == [:a] }
t("eq nested") { [[1, [2]]] == [[1, [2]]] }
t("hash eq")   { [1, "a", :b, 2.0].hash == [1, "a", :b, 2.0].hash }

# element methods that run Ruby code and compare arrays again (guard active in the callee)
class Inner; def <=>(o); [1, 2] <=> [1, 3]; end; def ==(o); [1] == [1]; end; end
t("inner cmp") { [Inner.new, 1] <=> [Inner.new, 2] }
t("inner eq")  { [Inner.new, 1] == [Inner.new, 1] }

# GC pressure with user <=> mid-way
class Gc; def <=>(o); GC.start; 0; end; end
t("gc") { x = [1, "q", Gc.new, :z, "tail"]; y = [1, "q", Gc.new, :z, "tails"]; r = x <=> y; GC.start; r }
t("gc ==") { x = [1, "q", Gc.new]; y = [1, "q", Gc.new]; r = x == y; GC.start; r }
t("many") { s = 0; 2000.times { |i| s += ([i, "a#{i}", :s] <=> [i, "a#{i}", :t]) }; s }
t("many eq") { s = 0; 2000.times { |i| s += 1 if [i, "a#{i}"] == [i, "a#{i}"] }; s }

# sort / min / max use the same comparisons
t("sort arys") { [[2, 1], [1, 5], [1, 2], [2, 0]].sort }
t("sort sym")  { [[:b, 1], [:a, 2], [:a, 1]].sort }
t("max arys")  { [[1, 2], [3, 0], [3, 1]].max }

# redefined <=>: must be seen
class Integer
  alias_method :orig_cmp, :<=>
  def <=>(o); o.is_a?(Integer) ? 0 : orig_cmp(o); end
end
t("redef int")  { [1, 2] <=> [5, 9] }
t("redef int flo") { [1.0, 2] <=> [1.0, 9] }
class Integer; alias_method :<=>, :orig_cmp; end
t("restored")   { [1, 2] <=> [5, 9] }

class String
  alias_method :orig_cmp, :<=>
  def <=>(o); -1; end
end
t("redef str")  { ["b"] <=> ["a"] }
t("redef str2") { [1, "b"] <=> [1, "a"] }
class String; alias_method :<=>, :orig_cmp; end
t("str restored") { ["b"] <=> ["a"] }

class Float
  alias_method :orig_cmp, :<=>
  def <=>(o); 1; end
end
t("redef flo")  { [1.0] <=> [2.0] }
t("redef flo int") { [1.0] <=> [2] }
class Float; alias_method :<=>, :orig_cmp; end
t("flo restored") { [1.0] <=> [2.0] }

class Symbol
  alias_method :orig_cmp, :<=>
  def <=>(o); 7; end
end
t("redef sym")  { [:a] <=> [:b] }
t("redef sym2") { [:a, :a] <=> [:a, :b] }
class Symbol; alias_method :<=>, :orig_cmp; end
t("sym restored") { [:a] <=> [:b] }

# == redefinition on elements
class Integer
  alias_method :orig_eq, :==
  def ==(o); true; end
end
t("redef int ==") { [1, 2] == [3, 4] }
t("redef int eql") { [1, 2].eql?([3, 4]) }
class Integer; alias_method :==, :orig_eq; end
t("int == restored") { [1, 2] == [3, 4] }

# inside an active guard (nested call path)
class Deep; def <=>(o); [3, 4] <=> [3, 5]; end; end
t("deep") { [Deep.new] <=> [Deep.new] }
def cmp_in_guard; [[1, 2]] <=> [[1, 3]]; end
t("cmp_in_guard") { cmp_in_guard }
