# Integer.sqrt(NaN / Infinity) is FloatDomainError; Float() / Integer() / Rational() / round(half:) reject ASCII-incompatible Strings
# even with exception: false; Rational(x, "1e-99999...") divides by a Float zero
def t = (yield rescue $!)
p t { Integer.sqrt(Float::NAN) }, t { Integer.sqrt(Float::INFINITY) }, t { Integer.sqrt(-Float::INFINITY) }, t { Integer.sqrt(4.5) }, t { Integer.sqrt(-1.0) }
p t { Rational(2, "1e-99999999999999999999") }, t { Rational(2, "-1e-99999999999999999999") }, t { Rational(-2, "1e-99999999999999999999") }
p t { Rational(2, "1e-99999999999999999999", exception: false) }, t { Rational("1e-99999999999999999999", "1e-99999999999999999999") }
p t { Rational("1e-99999999999999999999", 2) }, t { Rational(2, "1e99999999999999999999") }, t { Rational(Rational(1, 3), "1e-99999999999999999999") }
p t { Rational(2, "1e-400").denominator.class }, t { Rational(2.0, "1e-99999999999999999999") }, t { Rational(2, 0.0) }
p t { Float("0".encode("utf-16le")) }, t { Integer("0".encode("utf-16le"), exception: false) }, t { 1.0.round(half: "up".encode("utf-16be")) }
p t { Float("0".encode("utf-16le"), exception: false) }, t { Integer("0".encode("utf-16le")) }, t { Rational("0".encode("utf-16le")) }
