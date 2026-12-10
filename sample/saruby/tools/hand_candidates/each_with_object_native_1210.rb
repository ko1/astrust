# Enumerable#each_with_object on Array / Range / Hash (native loops), subclasses, redefined each, escapes, GC
p [1, 2, 3].each_with_object([]) { |x, m| m << x * 2 }
p (1..5).each_with_object([]) { |x, m| m << x }
p (1...5).each_with_object([]) { |x, m| m << x }
p (5..1).each_with_object([]) { |x, m| m << x }
p({ a: 1, b: 2 }.each_with_object({}) { |(k, v), m| m[v] = k })
p({ a: 1, b: 2 }.each_with_object([]) { |kv, m| m << kv })
p({ a: 1, b: 2 }.each_with_object([]) { |k, v| v << k })
p [[1, 2], [3, 4]].each_with_object([]) { |(a, b), m| m << a + b }
p [[1, 2], [3, 4]].each_with_object([]) { |a, m| m << a }
p [1, 2].each_with_object(5) { |x, m| m }
p [].each_with_object(:memo) { |x, m| raise }
p (1..3).each_with_object("s") { |x, m| m << x.to_s }

# the return value is the memo, whatever the block returns
p [1, 2, 3].each_with_object([]) { |x, m| m << x; 99 }

# arity
p [1, 2].each_with_object([]) { |x| }.size
p [1, 2].each_with_object([]) { |*a| p a }
p [1, 2].each_with_object([]) { |x, m, z| p [x, m, z] }
p [1, 2].each_with_object([], &->(x, m) { m << x })
begin; [1, 2].each_with_object([]) { }; rescue => e; p e.class; end
begin; [1, 2].each_with_object; rescue ArgumentError => e; p e.message; end
begin; [1, 2].each_with_object(1, 2) { }; rescue ArgumentError => e; p e.message; end
p [1, 2].each_with_object([]).class
p [1, 2].each_with_object([]).to_a
p (1..2).each_with_object([]).to_a
p({ a: 1 }.each_with_object([]).to_a)

# break / next / redo / return
p [1, 2, 3].each_with_object([]) { |x, m| break x * 10 if x == 2; m << x }
p (1..9).each_with_object([]) { |x, m| break m if x == 4; m << x }
p({ a: 1, b: 2, c: 3 }.each_with_object([]) { |(k, v), m| break [k, m] if v == 2; m << k })
p [1, 2, 3].each_with_object([]) { |x, m| next if x == 2; m << x }
p (1..3).each_with_object([]) { |x, m| next if x == 2; m << x }
n = 0
p [1, 2].each_with_object([]) { |x, m| n += 1; redo if n == 1; m << [x, n] }
n = 0
p (1..2).each_with_object([]) { |x, m| n += 1; redo if n == 1; m << [x, n] }
def r1; [1, 2, 3].each_with_object([]) { |x, m| return [:ret, x, m] if x == 2; m << x }; end
p r1
def r2; (1..3).each_with_object([]) { |x, m| return [:ret, x, m] if x == 2; m << x }; end
p r2
def r3; { a: 1, b: 2 }.each_with_object([]) { |(k, v), m| return [:ret, k, m] if v == 2; m << k }; end
p r3
begin; [1, 2].each_with_object([]) { |x, m| raise "boom #{x}" }; rescue => e; p e.message; end
p [3, 4].each_with_object([]) { |x, m| catch(:t) { throw :t }; m << x }

# mutation of the receiver during iteration
a = [1, 2, 3]
p a.each_with_object([]) { |x, m| m << x; a << 9 if a.size < 6 }
a = [1, 2, 3, 4]
p a.each_with_object([]) { |x, m| m << x; a.pop }
a = [1, 2, 3, 4]
p a.each_with_object([]) { |x, m| m << x; a.shift }
h = { a: 1, b: 2 }
p h.each_with_object([]) { |(k, v), m| m << k; h[:c] = 3 if k == :a && !h.key?(:c) } rescue p $!.class
h = { a: 1, b: 2, c: 3 }
p h.each_with_object([]) { |(k, v), m| m << k; h.delete(:b) }
h = { a: 1 }
p h.each_with_object([]) { |(k, v), m| m << k; h[:a] = 5 }

# subclasses and redefined each
class MyA < Array; end
p MyA[1, 2].each_with_object([]) { |x, m| m << x }
class MyA2 < Array; def each; yield 100; yield 200; end; end
p MyA2[1, 2].each_with_object([]) { |x, m| m << x }
class MyH < Hash; end
p MyH[a: 1].each_with_object([]) { |(k, v), m| m << [k, v] }
class MyH2 < Hash; def each; yield [:z, 0]; end; end
p MyH2[a: 1].each_with_object([]) { |(k, v), m| m << [k, v] }
class MyR < Range; end
p MyR.new(1, 3).each_with_object([]) { |x, m| m << x }
class MyR2 < Range; def each; yield 7; end; end
p MyR2.new(1, 3).each_with_object([]) { |x, m| m << x }
p ('a'..'d').each_with_object([]) { |x, m| m << x }
p (1.0..2.0).each_with_object([]) { |x, m| m << x } rescue p $!.class
p (1..).each_with_object([]) { |x, m| m << x; break m if x > 3 }
p (1..Float::INFINITY).each_with_object([]) { |x, m| m << x; break m if x > 3 }

class Sx; include Enumerable; def each; yield 1; yield 2, 3; yield; end; end
p Sx.new.each_with_object([]) { |x, m| m << x }

# block locals, closures, $~
c = 0
[1, 2, 3].each_with_object(nil) { |x, m| c += x }
p c
p [1, 2].each_with_object([]) { |x, m| y = x; m << (defined?(zz) ? 1 : y) }
p ["ab", "cd"].each_with_object([]) { |s, m| s =~ /(.)/; m << $1 }

# GC: memo and element survive allocation in the block
r = (1..3000).each_with_object([]) { |i, m| m << "s#{i}" * 3; GC.start if i % 1000 == 0 }
p r.size, r[0], r[-1]
r = Array.new(2000) { |i| "e#{i}" }.each_with_object({}) { |s, m| m[s] = s.dup; GC.start if s == "e1000" }
p r.size, r["e1999"]
h = {}
1500.times { |i| h["k#{i}"] = "v#{i}" }
r = h.each_with_object([]) { |(k, v), m| m << k + v; GC.start if k == "k700" }
p r.size, r[0], r[-1]
r = h.each_with_object([]) { |kv, m| m << kv; GC.start if kv[0] == "k700" }
p r.size, r[-1]
p GC.count > 0
