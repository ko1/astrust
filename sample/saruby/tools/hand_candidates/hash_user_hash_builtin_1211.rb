# a user #hash that answers a built-in key's #hash (and eql? true) finds that key, both directions
def mk(v)
  o = Object.new
  o.define_singleton_method(:hash) { v.hash }
  o.define_singleton_method(:eql?) { |x| x == v }
  o.define_singleton_method(:==) { |x| x == v }
  o
end
[1, 2**70, 1.5, "str", :sym, [1, "a"], -7, nil, true, 3.0].each do |v|
  o = mk(v)
  p [v, {v => :a}[o], {o => :b}[v], {v => :a}.key?(o), {o => :b}.key?(v)]
  p [v, [v, o].uniq.size, ([v] & [o]).size, ([v] - [o]).size]
  r = {}.compare_by_identity; r[v] = 1
  p [v, r[o]]
end
a = [1, 2]; h = {a => 1}; a << 3; p h[a]; h.rehash; p h[a]
p 1.hash == 1.hash, "a".hash == "a".hash, :a.hash == :a.hash, 1.5.hash == 1.5.hash, [1].hash == [1].hash
p 1.hash.class, "a".hash.class, [1, "a"].hash.class
p({1=>2}.hash == {1=>2}.hash, [{1=>2}].hash == [{1=>2}].hash)
require "set"
s = Set.new([1, "x", :y]); p s.include?(mk(1)), s.include?(mk("x")), s.include?(mk(:y))
big = {}; 1000.times { |i| big[i] = i; big["k#{i}"] = i }; p big.size, big[500], big["k999"]
1000.times { |i| big[mk(i)] = :u }; p big.size
GC.start; p big[mk(7)]
p Marshal.load(Marshal.dump({1=>2, "a"=>[1]}))
