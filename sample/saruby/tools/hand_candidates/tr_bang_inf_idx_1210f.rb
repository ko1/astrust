# tr! / tr_s! return self when a character matched even if mapped to itself;
# Inf / NaN as a long argument is RangeError (rb_num2long), not FloatDomainError
t = ->(&b) { begin; p b.call; rescue Exception => e; p [e.class, e.message]; end }
t.call { "abc".tr!("a", "a") }
t.call { "abc".tr!("a-c", "a-c") }
t.call { "abc".tr!("x", "a") }
t.call { "abc".tr!("a", "b") }
t.call { "aéc".tr!("a", "a") }
t.call { "abc".tr_s!("a", "a") }
t.call { "abc".tr_s!("x", "a") }
t.call { "abc".tr!("^x", "x") }
t.call { "".tr!("a", "a") }
[Float::INFINITY, -Float::INFINITY, Float::NAN, 2.0**70].each do |f|
  t.call { [1][f] }
  t.call { [1][0, f] }
  t.call { [1] * f }
  t.call { "ab" * f }
  t.call { "ab"[f] }
  t.call { [1, 2].first(f) }
  t.call { [1, 2].rotate(f) }
end
t.call { Float::INFINITY.to_i }
t.call { Integer(Float::NAN) }
t.call { Float::NAN.round }
