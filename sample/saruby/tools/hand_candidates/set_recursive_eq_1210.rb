# Set / Hash / Array #hash, == and eql? of structures reaching themselves (rb_hash is the outer recursion guard)
s = Set[1, 2]; s << s; s.reset
inner = Set[1, 2, s]
t = Set[1, 2, inner]
p s == inner, inner == s, inner.eql?(s), s.include?(inner), inner.include?(s), s.include?(s)
p s == t, t == s, Set[s].include?(t), { s => 1 }[t]
p s.hash == t.hash, s.hash == inner.hash, Set[s].hash == s.hash, [s].hash == [t].hash
h = {1 => nil}; h[:a] = h
p h.hash == { a: h }.hash, { a: h }.hash == { a: {} }.hash, h.hash == { 1 => nil, a: {} }.hash
a = [1]; a << a
p a.hash == [1, [1, a]].hash, a == [1, [1, a]], a.hash == [a].hash
x = Set[1]; x << x
p x.hash == Set[x].hash, x.hash == Set[2].hash
