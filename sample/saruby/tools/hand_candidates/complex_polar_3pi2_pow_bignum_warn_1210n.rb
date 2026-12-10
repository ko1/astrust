# Complex.polar at 3*PI/2 is exact on the axis; Complex ** Bignum warns
pi = Math::PI
p Complex.polar(3, pi / 2 + pi), Complex.polar(2.5, pi / 2 + pi), Complex.polar(Rational(1, 2), pi / 2 + pi)
$stderr = $stdout
p((Complex(1, 2) ** (2**70) rescue $!))
p((Complex(3, 4) ** -(2**70) rescue $!))
p((Complex(0, 2) ** (2**70) rescue $!))
$VERBOSE = nil
p((Complex(1, 2) ** (2**70) rescue $!))
