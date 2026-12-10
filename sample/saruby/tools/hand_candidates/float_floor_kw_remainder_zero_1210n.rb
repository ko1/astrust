# Float#floor / ceil / truncate take no keywords; round validates half:'s keys; Integer#remainder's compare-with-zero message
x = Class.new { def coerce(a) [self, a]; end; def %(a) self; end }.new
p (12.remainder(x) rescue $!.message.sub(/#<.*>/, "X"))
p((1.5.floor(half: :up) rescue $!), (1.5.ceil(half: :up) rescue $!), (1.5.truncate(half: :up) rescue $!))
p((1.5.floor(1, half: :up) rescue $!), (1.5.floor(zz: 1) rescue $!), (1.5.floor(1)), (1.55.ceil(1)))
p((15.round(-1, half: :up, zz: 3) rescue $!), (15.round(half: :up, zz: 3) rescue $!), (1.5.round(half: :up, zz: 3) rescue $!))
p((1.5.round(half: :up)), (25.round(-1, half: :even)), (2.5.round(half: :down)))
