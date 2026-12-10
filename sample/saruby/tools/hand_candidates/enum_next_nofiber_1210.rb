# Enumerator#next / peek / rewind on a plain Array / Range each (portable; output equals CRuby master)
def show(label)
  r = begin; yield; rescue StopIteration => e; "Stop(#{e.message}, result=#{e.result.inspect})"; rescue => e; "#{e.class}: #{e.message}"; end
  puts "#{label}: #{r.inspect}"
end

# basic, with the result of each in StopIteration
a = [1, 2, 3]
e = a.each
show("a1") { e.next }
show("a2") { e.next }
show("a3") { e.next }
show("a4") { e.next }
show("a5") { e.next }
p e.size
e.rewind
show("a6") { e.next }
show("a7") { e.peek }
show("a8") { e.next }
show("a9") { e.next_values }
show("a10") { e.peek_values }
show("a11") { e.next }
show("a12") { e.peek }

# nil / false / arrays as elements
e = [nil, false, [1, 2], [], [nil]].each
5.times { show("nf") { [e.peek, e.peek_values, e.next_values] } }
e.rewind
5.times { show("nf2") { e.next } }

# the Array changes between next calls: the length is read at each step
a = [1, 2, 3]
e = a.each
show("m1") { e.next }
a << 4
show("m2") { e.next }
a.pop; a.pop; a.pop
show("m3") { e.next }
a.push(9, 8)
show("m4") { e.next }   # exhausted before: stays so
e.rewind
show("m5") { e.next }
a.clear
show("m6") { e.next }
a.replace([7, 7])
e.rewind
show("m7") { e.next }
a[1] = :changed
show("m8") { e.next }

# mixing next with each
a = [10, 20, 30]
e = a.each
show("x1") { e.next }
r = []
e.each { |v| r << v }
p r
show("x2") { e.next }
show("x3") { e.each { |v| r << v * 2 } }
p r
show("x4") { e.next }
show("x5") { e.next }

# feed
e = [1, 2, 3].each
e.next
e.feed :x
show("f1") { e.feed :y }
show("f2") { e.next }
e.feed :z
show("f3") { e.next }
show("f4") { e.next }

# Range
e = (1..3).each
4.times { show("r") { e.next } }
e = (1...3).each
3.times { show("rx") { e.next } }
e = (3..1).each
show("r0") { e.next }
e = (-2..0).each
4.times { show("rn") { e.next } }
e = (1..).each
3.times { show("re") { e.next } }
show("re_peek") { e.peek }
show("re_next") { e.next }
e.rewind
show("re_rw") { e.next }
e = (1..Float::INFINITY).each
3.times { show("rf") { e.next } }
e = (1..3.5).each
4.times { show("rf2") { e.next } }
e = ('a'..'c').each
4.times { show("rs") { e.next } }
e = (1..2**64).each
2.times { show("rb") { e.next } }
e = (2**62 - 2..).each
4.times { show("rbig") { e.next } }

# to_enum / enum_for / each_entry on the same
e = [4, 5].to_enum
show("t1") { e.next }
e = [4, 5].enum_for(:each)
show("t2") { [e.next, e.next, (e.next rescue :stop)] }
e = [[1, 2], [3, 4]].each
show("t3") { [e.next, e.next_values] }
show("t4") { e.size }
e = [4, 5].each_entry
show("t5") { e.next }

# frozen enumerator
e = [1].each.freeze
show("z1") { e.next }
show("z2") { e.peek }
show("z3") { e.rewind }

# dup / clone while a next iteration is live
e = [1, 2].each
e.next
show("d1") { e.dup }
show("d2") { e.clone }
e.rewind
show("d3") { e.dup.next }

# a redefined each: a subclass, a singleton, a redefinition after the first next
class MyA < Array
  def each(&b); return to_enum unless b; yield :mine; super; end
end
e = MyA.new([1, 2]).each
show("s1") { [e.next, e.next, e.next] }
b = [1, 2, 3]
def b.each(&k); return to_enum(:each) unless k; yield :single; yield 0; end
e = b.each
show("s2") { [e.next, e.next, (e.next rescue :stop)] }
b = [1, 2, 3]
e = b.each
e.next
class Array
  alias_method :orig_each_enn, :each
  def each(&blk); return to_enum(:each) unless blk; orig_each_enn { |v| blk.call(v * 100) }; end
end
show("s3") { [e.next, e.next, (e.next rescue :stop)] }   # the iteration started earlier goes on
e2 = [1, 2, 3].each
show("s4") { [e2.next, e2.next, (e2.next rescue :stop)] }
class Array
  alias_method :each, :orig_each_enn
  remove_method :orig_each_enn
end
e3 = [1, 2].each
show("s5") { [e3.next, e3.next, (e3.next rescue :stop)] }

# generic Enumerator and other methods still behave
e = Enumerator.new { |y| y << 1 << 2; y.yield 3, 4; :done }
show("g") { [e.next, e.next, e.next, (e.next rescue $!.result)] }
e = [1, 2, 3].map
show("map") { [e.next, e.next] }
e = [1, 2, 3].each_with_index
show("ewi") { [e.next, e.next] }
e = [1, 2, 3].each_slice(2)
show("es") { [e.next, e.next, (e.next rescue :stop)] }
e = {a: 1}.each
show("h") { [e.next, (e.next rescue :stop)] }
e = 3.times
show("tm") { [e.next, e.next, e.next, (e.next rescue :stop)] }
e = [1, 2, 3].each.lazy
show("lz") { [e.first(2)] }

# an exception object is kept
e = [1].each
e.next
x = (e.next rescue $!)
y = (e.next rescue $!)
p x.class, y.class, x.message == y.message, x.result, y.result

# loop swallows StopIteration and returns the result
e = [1, 2, 3].each
r = []
res = loop { r << e.next }
p r, res

# external iteration of two enumerators in lockstep
e1 = [1, 2, 3].each
e2 = (10..).each
out = []
loop { out << e1.next + e2.next }
p out

# with GC pressure
a = (1..200).to_a
e = a.each
s = 0
loop { s += e.next; "x" * 100 }
p s
GC.start
e = (1..).each
t = 0
1000.times { t += e.next; [t] * 3 }
p t
