# Shift_JIS trail bytes that look like ASCII letters survive case mapping
sj = "\x83\x41\x83\x61\x82\x60".dup.force_encoding("Shift_JIS")
p [sj.valid_encoding?, sj.upcase.bytes, sj.downcase.bytes, sj.swapcase.bytes, sj.capitalize.bytes]
s2 = "a\x83\x41B".dup.force_encoding("Shift_JIS")
p [s2.upcase.bytes, s2.downcase.bytes, s2.swapcase.bytes, s2.capitalize.bytes]
p "AbC".dup.force_encoding("ISO-8859-1").swapcase, "xyz".upcase(:ascii)
