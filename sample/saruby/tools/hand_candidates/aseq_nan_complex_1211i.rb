# ArithmeticSequence#first(n) with a NaN length gives n NaNs (iterating gives none); a Complex step has no #div
n = Float::NAN
def t = (yield rescue [$!.class, $!.message])
p t { (0..4).step(n).first(3) }
p t { (0..4).step(n).take(3) }
p t { (0..4).step(n).each.first(3) }
p t { 0.step(4, n).first(2) }
p t { (0.0..4).step(n).first(2) }
p t { (0..4).step(1.0).first(2) }
p t { a = []; (0..4).step(n) { a << _1 }; a }
p t { (0..4).step(n).first(-1) }
p t { (0..4).step(Complex(1, 0)).first(2) }
p t { (0..4).step(Complex(1, 0)).to_a }
p t { (0..4).step(Complex(1.5, 0)).first(1) }
p t { (0..4).step(Rational(1, 2)).first(3) }
p t { 0.step(4, Complex(1, 0)).first(2) }
