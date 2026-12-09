# f(*obj) / f(x, *obj) where obj#to_a allocates and collects: the receiver, other args and the splat value survive.
# Meant for t/hand; run with SARUBY_GC_STRESS=1 for the interesting case.
class Splat
  def initialize(n) = @n = n
  def to_a
    GC.start
    Array.new(3) { |i| "to_a#{@n}-#{i}" * 4 }
  end
end
class Recv
  def initialize(s) = @s = s
  def f(*a) = [@s, a.size, a.map(&:to_s)]
  def g(x, *a) = [@s, x, a.size]
  def kw(*a, **k) = [a.size, k]
  def pass(*a) = a
  ruby2_keywords :pass
end
ok = 0
60.times do |i|
  r = Recv.new("recv#{i}" * 3)
  sp = Splat.new(i)
  res = r.f(*sp)
  ok += 1 if res[0] == "recv#{i}" * 3 && res[1] == 3 && res[2][2] == "to_a#{i}-2" * 4
  res = r.g("x#{i}" * 3, *sp)
  ok += 1 if res == ["recv#{i}" * 3, "x#{i}" * 3, 3]
  ary = Array.new(4) { |j| "e#{i}-#{j}" }
  res = r.f(*ary)
  ok += 1 if res[1] == 4 && res[2][3] == "e#{i}-3"
  kwa = [1, {a: "v#{i}"}]
  res = r.kw(*kwa)
  ok += 1 if res[0] == 2
  # a ruby2_keywords hash at the end of the splat goes through the general path (keywords)
  fl = r.pass(1, a: "k#{i}" * 3)
  res = r.kw(*fl)
  ok += 1 if res == [1, {a: "k#{i}" * 3}]
  GC.start if i % 20 == 0
end
p ok
p GC.count > 60
