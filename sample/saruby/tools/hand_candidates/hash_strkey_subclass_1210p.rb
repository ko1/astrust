# a String-subclass key keeps its class (and its #inspect) when the Hash stores the frozen copy
class PS < String; def inspect = "ss"; end
h = { PS.new("k") => 1 }
p h, h.keys[0].class, h.keys[0].frozen?
h2 = {}
h2[PS.new("z")] = 2
p h2, h2.keys[0].class
h3 = {}
h3["plain"] = 3
p h3.keys[0].class, h3.keys[0].frozen?
