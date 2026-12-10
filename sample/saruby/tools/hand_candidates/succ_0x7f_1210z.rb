# String#succ of 0x7f in an encoding that has no 0x80 character of its own length wraps with a carry
def u(s) = [s.succ, s.succ.encoding]
p u("\x7f")
p u("\x7f\x7f")
p u("a\x7f")
p u("\x7e")
p u("\x7f".dup.force_encoding("US-ASCII"))
p u("\x7f".b)
p u("\x7f\x7f".b)
p u("\x7f".dup.force_encoding("ISO-8859-1"))
p u("\u0080")
