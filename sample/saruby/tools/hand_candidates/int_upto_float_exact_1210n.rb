# Integer#upto / downto with a Float limit compare exactly (not through a Float conversion of the counter)
x = 2**62 - 1
p x.upto(x.to_f + 1).to_a.size, x.upto(2.0**62).to_a, (-x - 1).downto(-(2.0**62) - 2).to_a.size
p 3.upto(5.5).to_a, 3.upto(Float::NAN).first(0), 5.downto(2.5).to_a, 3.upto(Float::INFINITY).first(2)
p (2**64).upto(2.0**64 + 1).to_a.size
