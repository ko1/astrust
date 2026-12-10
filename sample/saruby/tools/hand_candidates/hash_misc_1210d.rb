# Hash#merge keeps a subclass receiver's ivars; Hash#fetch cuts the key's inspect to 65 chars; Hash#eql? with a
# to_hash object asks that object's eql?; Enumerable#to_set takes no class argument; Kernel#Complex etc. reject unknown keywords
class HK < Hash
  def initialize(h) = (@x = h; super())
  attr_reader :x
end
a = HK.new(5); a[:k] = 1
m = a.merge(z: 2)
p m.class, m.x, m.instance_variables

p((begin; {}.fetch("g" * 100); rescue KeyError => e; e.message; end))
p((begin; {}.fetch("é" * 66); rescue KeyError => e; e.message.size; end))
p((begin; {}.fetch("g" * 40); rescue KeyError => e; e.message; end))
p [63, 64].map { |n| begin; {}.fetch("g" * n); rescue KeyError => e; e.message.size; end }

o = Object.new
def o.to_hash = {}
def o.eql?(x) = true
def o.==(x) = false
p({}.eql?(o), {} == o)
def o.eql?(x) = false
def o.==(x) = true
p({}.eql?(o), {} == o)

class MySet < Set; end
p((Set[1].to_set(MySet) rescue $!.class), ([1].to_set(MySet) rescue $!.message), (1..2).to_set { _1 * 2 })
p [1, 2].each.to_set.class, Set[1, 2].to_set { _1 + 1 }

p((Complex(1, zzz: 1) rescue $!.message), (Rational(1, zzz: 1, yyy: 2) rescue $!.message), (Integer("1", zzz: 1) rescue $!.message))
p Complex(1, exception: false), Rational("x", exception: false), Float("x", exception: false)
