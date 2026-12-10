# a user-defined #hash answering a Float is truncated by to_int (NaN / Infinity: FloatDomainError)
def t(v)
  c = Class.new { define_method(:hash) { v } }
  h = {}
  begin; h[c.new] = 1; r = h.size; rescue Exception => e; r = e.class.to_s + ": " + e.message; end
  p [v.class, r]
end
t(1.5); t(2**70 + 0.5); t(2**70); t("x"); t(nil); t(Float::NAN); t(Float::INFINITY); t(1e30); t(-1.5)
o = Class.new { def hash = 1.5; def eql?(x) = true }
p [o.new, o.new].uniq.size
