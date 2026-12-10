class MyAry < Array; end
class Idx; def to_int; 2; end; end
class Lo; def to_int; -2; end; end

def t(label)
  r = begin; yield; rescue => e; "#{e.class}: #{e.message}"; end
  puts "#{label}: #{r.inspect}"
end

a = (0..9).to_a
small = [1, 2, 3]
e = []
sets = { "a" => a, "small" => small, "empty" => e }
sets.each do |nm, x|
  [-12, -11, -10, -4, -1, 0, 1, 3, 5, 9, 10, 11].each do |s|
    [-1, 0, 1, 2, 3, 4, 7, 10, 11, 100, (1 << 62)].each do |l|
      t("#{nm}[#{s},#{l}]") { x[s, l] }
    end
  end
  [nil, -12, -11, -10, -4, -1, 0, 1, 3, 5, 9, 10, 11].each do |b|
    [nil, -12, -11, -10, -4, -1, 0, 1, 3, 5, 9, 10, 11, 100].each do |en|
      t("#{nm}[#{b.inspect}..#{en.inspect}]") { x[b..en] }
      t("#{nm}[#{b.inspect}...#{en.inspect}]") { x[b...en] }
    end
  end
end

# Float / to_int arguments
t("f1") { a[1.5, 2.5] }
t("f2") { a[1.9..3.2] }
t("f3") { a[Idx.new, 3] }
t("f4") { a[Idx.new..5] }
t("f5") { a[Lo.new, 3] }
t("f6") { a[1, Idx.new] }
t("nil1") { a[nil, 1] }
t("nil2") { a[1, nil] }
t("str") { a["1", 1] }
t("big") { a[(1 << 70), 1] }
t("big2") { a[1..(1 << 70)] }
t("big3") { a[-(1 << 70)..1] }
t("range_str") { a["a".."b"] }
t("argc") { a.[]() }
t("argc3") { a.[](1, 2, 3) }
t("slice") { [a.slice(2, 3), a.slice(2..4), a.slice(-3..)] }

# endless / beginless
t("endless") { [a[3..], a[3...], a[-3..], a[..3], a[...3], a[..-3], a[...-3]] }
t("whole") { [a[0..], a[0, 100]] }

# subclass returns Array in Ruby 3+
m = MyAry.new([1, 2, 3, 4, 5])
t("sub1") { r = m[1, 2]; [r.class, r] }
t("sub2") { r = m[1..3]; [r.class, r] }
t("sub3") { r = m[0, 5]; [r.class, r] }
t("sub4") { r = m[5, 1]; [r.class, r] }
t("sub5") { r = m[6, 1]; [r.class, r] }

# frozen / shared / independence of the result
f = [1, 2, 3, 4, 5].freeze
r = f[1, 3]
t("frozen") { [r.frozen?, r, f.frozen?] }
r << 9
t("frozen2") { [r, f] }
b = [1, 2, 3, 4, 5, 6, 7, 8]
c = b[2, 5]
c[0] = :x
t("indep") { [b, c] }
d = b[1..2]
d << :y << :z
t("indep2") { [b, d] }
t("dup_ids") { x = b[0, 8]; [x.equal?(b), x == b, x.object_id == b.object_id] }
t("nested") { n = [[1], [2], [3]]; s = n[0, 2]; s[0] << 5; n }

# redefining Range#begin / Array#[] is honoured
class Array2 < Array
  def [](*a) = [:over, a]
end
t("override") { Array2.new([1, 2])[0, 1] }

# elements that are heap objects survive a GC between the allocation and the copy
objs = Array.new(20) { |i| "s#{i}" }
res = []
200.times { |i| res << objs[i % 5, 3] << objs[1..(i % 6)] }
GC.start
t("gc") { res.map { |q| q.join(",") }.uniq.sort }

# the same Array sliced while it is mutated by a block-less loop
w = (1..6).to_a
t("grow") { 5.times.map { |i| w << i; w[-3, 2] } }

# take_while / drop_while shapes
t("tw") { [a.take_while { |x| x < 5 }, a.drop_while { |x| x < 5 }, a.take_while { false }, a.take_while { true }] }
t("tw_enum") { a.take_while.class }
