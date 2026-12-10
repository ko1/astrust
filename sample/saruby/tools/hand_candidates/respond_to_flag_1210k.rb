class O; def ==(o) = true; end; h = {a: 1}; o = O.new
p h == o
class O; def respond_to_missing?(m, p = false) = m == :to_hash; end
p h == o
module M; def respond_to?(m, p = false) = m == :to_hash || super; end
class P; include M; def ==(o) = true; end
p h == P.new, GC.count.class
