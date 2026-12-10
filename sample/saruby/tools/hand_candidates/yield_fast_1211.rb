# break / next / redo / raise in blocks of times / each / take_while / catch, nested yields, TracePoint, GC
def y1; yield 1; yield 2; yield 3; end
def y0; i = 0; while i < 3; yield; i += 1; end; :done; end

p [1, 2, 3, 4, 5].take_while { |x| x < 4 }
p [1, 2, 3].take_while { |x| true }
p [].take_while { |x| true }
p [1, 2, 3].take_while { |x| next false if x == 2; true }
p [1, 2, 3].take_while { |x| break :brk if x == 2; true }
p (begin; [1, 2, 3].take_while { |x| raise "boom" if x == 2; true }; rescue => e; e.message; end)
n = 0
p [1, 2, 3].take_while { |x| n += 1; redo if n == 2; x < 3 }
p n
a = [1, 2, 3, 4]
p a.take_while { |x| a.pop if x == 1; true }
a = [1, 2]
p a.take_while { |x| a << x + 10 if a.size < 6; true }
p [[1, 2], [3, 4]].take_while { |x, y| y < 4 }
p [1, 2, 3].take_while(&:odd?)
p [1, 2, 3].take_while(&->(x) { x < 3 })
p [1, 2, 3].take_while.class

r = []
p 5.times { |i| next if i == 1; break i * 10 if i == 3; r << i }
p r
n = 0
p 4.times { |i| n += 1; redo if n == 2; r << i }
p n
p (begin; 3.times { |i| raise ArgumentError, "t#{i}" if i == 1 }; rescue => e; e.message; end)

p y1 { |x| break x * 100 if x == 2 }
p y1 { |x| next }
n = 0
p y0 { n += 1; redo if n == 2; break n if n > 4 }
p y0 { |a, b| p [a, b] }
p y1 { |a, b| p [a, b] }

p catch(:t) { 10.times { |i| throw :t, i if i == 4 }; :no }
p catch { |tag| 3.times { |i| throw tag, i if i == 1 }; :no }
p catch(:a) { catch(:b) { 5.times { |i| throw :a, i if i == 2 } }; :inner }

# nested yields
def outer; y1 { |x| yield x, x * 2 }; end
outer { |a, b| p [a, b] }
def nest; [1, 2].each { |x| y1 { |y| yield x * 10 + y } }; end
nest { |v| print v, " " }
puts

# $~ and visibility per frame
"abc" =~ /b/
[1].take_while { |x| "xyz" =~ /y/; p $~[0]; false }
p $~[0]
2.times { private; }
# TracePoint b_call counts
cnt = Hash.new(0)
tp = TracePoint.new(:b_call, :b_return) { |t| cnt[t.event] += 1 }
tp.enable
[1, 2, 3, 4].take_while { |x| x < 3 }
3.times { }
y1 { |x| }
tp.disable
p cnt

# GC
GC.start
big = (1..2000).to_a
r = big.take_while { |x| "s#{x}" * 3; x < 1900 }
p r.size, r.last
s = 0
20000.times { |i| s += [i, i + 1].take_while { |x| x < i + 1 }.size }
p s
