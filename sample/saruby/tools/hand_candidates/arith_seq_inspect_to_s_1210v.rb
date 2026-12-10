# ArithmeticSequence#inspect prints the receiver with to_s (Rational 1/1, not (1/1))
p((0r..1r) % 0.25r)
p(1r.step, 1r.step(2), 1r.step(2, 0.5r), (1/2r).step(0))
p((1..2) % 1, (1..).step(2), 1.step(3, 2), 1.0.step(by: 2))
