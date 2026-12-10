# Struct#values_at too-big index message names the range's last index (2026-12-10)
S = Struct.new(:a, :b, :c)
s = S.new(1, 2, 3)
def t = (yield rescue [$!.class, $!.message])
p t { s.values_at(1..2**62) }
p t { s.values_at(0..2**62) }
p t { s.values_at(0, 2..2**62) }
p t { s.values_at(1..2**61, 1..2**61) }
p t { s.values_at(0...2**62) }
p t { s.values_at(1..2) }
p t { s.values_at(0, 1..4) }
