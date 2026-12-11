# Array#dig converts its first index with to_int (no Range / ArithmeticSequence slicing)
def t(n)
  r = yield
  puts "#{n}: #{r.inspect}"
rescue Exception => e
  puts "#{n}: #{e.class} #{e.message}"
end
a = [10, 20, [30, 40]]
t("range") { a.dig(0..1) }
t("endless") { a.dig(1..) }
t("aseq") { a.dig((0..2) % 2) }
t("float") { a.dig(1.9) }
t("nested") { a.dig(2, 1) }
t("neg") { a.dig(-1, 0) }
t("str") { a.dig("1") }
t("nil") { a.dig(nil) }
t("oob") { a.dig(9, 1) }
