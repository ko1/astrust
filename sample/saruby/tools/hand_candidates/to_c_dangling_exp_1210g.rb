# "1e+" / "1e-": the dangling exponent makes a Float and ends the parse
["1e+", "1e-", "0e+", "1e", "1e+i", "1e+x", "1.5e+", "1/2e+", "1e+@3", "3e+-i", "1+2e-", "1+2e-i", "1e+2", " 1e+ "].each do |s|
  p [s, s.to_c]
  p [s, (Complex(s) rescue $!.class), Complex(s, exception: false)]
end
