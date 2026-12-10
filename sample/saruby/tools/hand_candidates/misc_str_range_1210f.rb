# "".chomp type-checks its argument; Range#first(n) on beginless; Integer(str, bad radix, exception: false)
t = ->(&b) { begin; p b.call; rescue Exception => e; p [e.class, e.message]; end }
t.call { "".chomp(/x/) }
t.call { "".chomp(:a) }
t.call { "".chomp(nil) }
t.call { "".chomp("a") }
t.call { "".dup.chomp!(1) }
t.call { (..5).first }
t.call { (..5).first(2) }
t.call { (1..5).first(2) }
t.call { Integer("1", 37, exception: false) }
t.call { Integer("1", 1, exception: false) }
t.call { Integer("1", -37, exception: false) }
t.call { Integer("z", 10, exception: false) }
t.call { Integer("11", 2, exception: false) }
