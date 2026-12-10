# Comparable#clamp rejects an ArithmeticSequence (not a Range) with TypeError
def t(tag); r = yield; puts "#{tag}: #{r.inspect}"; rescue => e; puts "#{tag}: #{e.class}: #{e.message}"; end
t("pct")  { 5.clamp((1..10) % 2) }
t("step") { 5.clamp((1..10).step(2)) }
t("flt")  { 5.5.clamp((1.0..10.0) % 2) }
t("str")  { "m".clamp("a".."f") }
t("rng")  { 5.clamp(1..3) }
t("endless") { 5.clamp(7..) }
t("excl") { 5.clamp(1...3) }
t("two")  { 5.clamp(1, 3) }
t("obj")  { 5.clamp(Object.new) }
