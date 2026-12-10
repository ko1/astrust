# an `r` suffix ends each operand of String#to_r / Rational(str); no exponent after it
def t = (yield rescue $!)
p "3.0r/2.4R".to_r, "1r".to_r, "1.5r".to_r, "3/4r".to_r, "1e2r".to_r, "1r5".to_r, "3r/4".to_r, "3R/4R".to_r, "1.5r/2".to_r
p t { Rational("3r/4") }, t { Rational("3/4r") }, t { Rational("1e2r") }, t { Rational("3r") }, t { Rational("1r/2r") }
p t { Rational("3r/") }, t { Rational("r") }, t { Rational("3rr") }, t { Rational("3 r/4") }, t { Rational(" 3r/4 ") }, t { Rational("3r/0") }
