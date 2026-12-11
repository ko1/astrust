# Lazy#slice_when wraps its result in one Lazy (not two)
l = (1..Float::INFINITY).lazy.slice_when { _2 < _1 }
p l.class
puts l.inspect.gsub(/0x\h+/, "0x")
puts (1..4).lazy.map { _1 * 2 }.slice_when { _2 > _1 + 1 }.inspect.gsub(/0x\h+/, "0x")
p (1..6).lazy.slice_when { _2 % 3 == 0 }.to_a
p [1, 2, 4, 5, 7].lazy.slice_when { _2 != _1 + 1 }.first(2)
p [1, 2, 4].each.slice_when { _2 != _1 + 1 }.to_a
