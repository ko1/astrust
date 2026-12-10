o2 = Object.new; def o2.to_i = nil
p (Integer(o2) rescue $!.message)
o3 = Object.new; def o3.to_i = true
p (Integer(o3) rescue $!.message)
o4 = Object.new; def o4.to_i = "s"
p (Integer(o4) rescue $!.message)
