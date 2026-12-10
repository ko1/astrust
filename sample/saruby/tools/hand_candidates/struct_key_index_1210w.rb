# Struct の keyword の鍵（Integer・to_int・混在・範囲外の文）と unpack の offset:（Float・to_int・Bignum）（2026-11-27、監査 r19）
def t(label)
  r = yield
  p [label, r]
rescue Exception => e
  p [label, e.class, e.message.sub(/0x\h+/, "0x")]
end

class TI; def initialize(n) = @n = n; def to_int = (GC.start; @n); end
S = Struct.new(:a, :b, :c, keyword_init: true)
P = Struct.new(:a, :b, :c)

t(1) { S.new(0 => 1).to_a }
t(2) { S.new(-1 => 1).to_a }
t(3) { S.new(3 => 1).to_a }
t(4) { S.new(-4 => 1).to_a }
t(5) { S.new(1.9 => 1).to_a }
t(6) { S.new(TI.new(1) => 1).to_a }
t(7) { S.new(TI.new(9) => 1).to_a }
t(8) { S.new(TI.new("x") => 1).to_a }
t(9) { S.new(2**70 => 1).to_a }
t(10) { S.new("a" => 1, :b => 2, 2 => 3).to_a }
t(11) { S.new("a" => 1, :a => 2).to_a }
t(12) { S.new(0 => 1, :a => 2).to_a }
t(13) { S.new("zz" => 1, 7 => 2, :q => 3) }
t(14) { S.new(nil => 1) }
t(15) { S.new(true => 1) }
t(16) { S.new([] => 1) }
t(17) { S.new(:a => 1, "b" => 2, "c" => 3).to_h }
t(18) { P.new("a" => 1).to_a }
t(19) { P.new(a: 1).to_a }
t(20) { S.new(**{ "a" => 1 }).a }
t(21) { S.new({ "a" => 1 }).a }
t(22) { S.new(TI.new(0) => 1, TI.new(0) => 2).to_a }
t(23) { h = { "a" => 1, 1 => 2 }; S.new(**h); h }
t(24) { 40.times.map { |i| S.new("a" => "x" * 100, 1 => [i], "c" => i.to_s).to_a.last }.last }

t(30) { "abcdef".unpack("a2", offset: TI.new(2)) }
t(31) { "abcdef".unpack1("a2", offset: TI.new(-2)) }
t(32) { "abcdef".unpack("a2", offset: TI.new(7)) }
t(33) { "abcdef".unpack("a2", offset: 2**70) }
t(34) { "abcdef".unpack("a2", offset: 1.5) }
t(35) { "abcdef".unpack("a2", offset: nil) }
t(36) { "abcdef".unpack("a2", offset: "1") }
t(37) { ("ab" * 50).unpack("a3a3", offset: TI.new(1)) }
t(38) { "abcdef".unpack1("a2", offset: TI.new(nil)) }
t(39) { "abcdef".unpack("a2", offset: TI.new(2**70)) }
