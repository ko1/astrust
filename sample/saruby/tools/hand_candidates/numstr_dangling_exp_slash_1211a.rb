# a dangling exponent "e" / "e+" before "/": Rational reads the denominator, String#to_c stops at the exponent
["1e/2", "1.5e/2", "1e+/2", "1e-/2", "1e", "1e ", "1ex", "1e/", "1/2e", "1e/2e", "2/1e/3"].each do |s|
  p [s, (Rational(s) rescue $!.class), Rational(s, exception: false), s.to_r, s.to_c, Complex(s, exception: false)]
end
