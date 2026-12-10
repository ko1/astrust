# String() / Integer() ask an overridden respond_to? (mid, true) before to_str / to_int / to_i, as rb_check_funcall does
o = Object.new
def o.to_s = "o"; def o.to_str = "O"; def o.to_i = 42; def o.to_int = 7
p String(o), Integer(o)
def o.respond_to?(*) = false
p((String(o) rescue $!), (Integer(o) rescue $!))
o2 = Object.new
def o2.respond_to?(m, priv = false) = (($log ||= []) << [m, priv]; m == :to_str)
def o2.to_str = "S"
def o2.to_int = 3
p String(o2), (Integer(o2) rescue $!), $log
o3 = Object.new
def o3.respond_to?(m, priv = false) = m == :to_i
def o3.to_i = 9
def o3.to_int = 1
p Integer(o3)
o4 = Object.new
def o4.respond_to?(m, priv = false) = m == :to_int
def o4.to_int = 11
def o4.to_s = "x"
p Integer(o4), String(o4)
