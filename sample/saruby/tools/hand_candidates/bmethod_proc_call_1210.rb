# bmethod / Proc#call paths: arity, return / break / next, super, __method__, blocks, curry, GC
def t(label)
  r = begin; yield; rescue Exception => e; "#{e.class}: #{e.message}"; end
  puts "#{label}: #{r.inspect}"
end

class Base
  def foo(x) = "base#{x}"
  def bar(*a) = "bbar#{a}"
  def zs(*a) = "bzs#{a}"
end
class K < Base
  define_method(:foo) { |x| "k" + super(x) }
  define_method(:ar0) { 0 }
  define_method(:ar1) { |a| a }
  define_method(:ar2) { |a, b| [a, b] }
  define_method(:opt) { |a, b = 5| [a, b] }
  define_method(:rst) { |*a| a }
  define_method(:kw) { |a, k: 1| [a, k] }
  define_method(:ret) { |x| return x * 2; 99 }
  define_method(:nxt) { |x| next x * 3; 99 }
  define_method(:me) { __method__ }
  define_method(:slf) { self.class }
  define_method(:blk) { |&b| b ? b.call(1) : :noblk }
  define_method(:loc) { |x| y = x; z = y + 1; [x, y, z] }
  define_method(:ivs) { |v| @v = v; @v }
  define_method(:redo_t) { |x| @n = (@n || 0) + 1; redo if @n < 3; @n }
  define_method(:bar) { |*a| super(*a) }
  define_method(:rec) { |n| n == 0 ? 0 : 1 + rec(n - 1) }
  define_method(:brk) { |x| [1,2,3].each { |i| break i * x if i == 2 } }
  define_method(:inner_ret) { |x| [1,2].each { |i| return i + x }; :no }
  define_method(:raiser) { |x| raise "boom#{x}" }
end
k = K.new
t(:foo) { k.foo(1) }
t(:ar0) { k.ar0 }
t(:ar0e) { k.ar0(1) }
t(:ar1e) { k.ar1 }
t(:ar1ee) { k.ar1(1, 2) }
t(:ar2) { k.ar2(1, 2) }
t(:ar2e) { k.ar2(1) }
t(:ar2arr) { k.ar2([1, 2]) }
t(:opt) { [k.opt(1), k.opt(1, 2)] }
t(:rst) { [k.rst, k.rst(1, 2)] }
t(:kw) { [k.kw(1), k.kw(1, k: 3)] }
t(:ret) { k.ret(4) }
t(:nxt) { k.nxt(4) }
t(:me) { k.me }
t(:slf) { k.slf }
t(:blk) { [k.blk, k.blk { |x| x + 10 }] }
t(:loc) { k.loc(3) }
t(:ivs) { k.ivs(9) }
t(:redo) { k.redo_t(0) }
t(:bar) { k.bar(1, 2) }
t(:rec) { k.rec(50) }
t(:brk) { k.brk(5) }
t(:inner_ret) { k.inner_ret(5) }
t(:arity) { [K.instance_method(:ar0).arity, K.instance_method(:ar2).arity, K.instance_method(:opt).arity, K.instance_method(:rst).arity] }
t(:params) { K.instance_method(:ar2).parameters }
t(:raise) { k.raiser(1) }
t(:bt) { begin; k.raiser(1); rescue => e; e.backtrace.first[/in .*/]; end }

# define_method with a proc / lambda / method body
class K2
  pr = proc { |a, b| [a, b] }
  la = lambda { |a, b| [a, b] }
  define_method(:from_proc, pr)
  define_method(:from_lambda, la)
  define_method(:from_method, instance_method(:to_s))
end
k2 = K2.new
t(:fp) { k2.from_proc(1, 2) }
t(:fp1) { k2.from_proc(1) }
t(:fl) { k2.from_lambda(1, 2) }
t(:fl1) { k2.from_lambda(1) }
t(:fm) { k2.from_method.class }

# Proc#call: procs vs lambdas
pr = proc { |a, b| [a, b] }
la = lambda { |a, b| [a, b] }
t(:p0) { pr.call }
t(:p1) { pr.call(1) }
t(:p2) { pr.call(1, 2) }
t(:p3) { pr.call(1, 2, 3) }
t(:parr) { pr.call([1, 2]) }
t(:parr1) { pr.([1, 2], 3) }
t(:p_idx) { pr[1, 2] }
t(:p_yield) { pr.yield(1, 2) }
t(:p_eqq) { pr === 5 }
t(:l0) { la.call }
t(:l2) { la.call(1, 2) }
t(:l3) { la.call(1, 2, 3) }
t(:larr) { la.call([1, 2]) }
pr1 = proc { |a| a }
t(:p1arr) { pr1.call([1, 2]) }
t(:p1two) { pr1.call(1, 2) }
pn = proc { 7 }
t(:pn) { [pn.call, pn.call(1, 2)] }
ln = lambda { 7 }
t(:ln) { [ln.call, (ln.call(1) rescue "err")] }
pret = proc { |x| next x + 1; 0 }
t(:pnext) { pret.call(1) }
def mret; pr = proc { return 5 }; pr.call; 6; end
t(:mret) { mret }
def lret; l = lambda { return 5 }; l.call; 6; end
t(:lret) { lret }
def pbrk; pr = proc { break 3 }; pr.call; 6; end
t(:pbrk) { pbrk }
t(:lbrk) { lambda { break 3 }.call }
def mk; proc { return 1 }; end
t(:orphan2) { mk.call }
t(:curry) { la.curry[1][2] }
t(:curry3) { lambda { |a, b, c| [a, b, c] }.curry.(1).(2, 3) }
t(:curryp) { proc { |a, b| [a, b] }.curry[1][2] }
t(:arity_p) { [pr.arity, la.arity, pn.arity, ln.arity, pr1.arity] }
t(:exec) { Object.new.instance_exec(5) { |x| [self.class, x] } }
t(:exec2) { 5.instance_exec(2) { |x| self + x } }
t(:m2p) { 5.method(:+).to_proc.call(3) }
t(:m2p_ar) { 5.method(:+).to_proc.call }
t(:sym2p) { :upcase.to_proc.call("a") }
t(:sym2p0) { :upcase.to_proc.call }
t(:sym2p_arg) { :+.to_proc.call(1, 2) }
t(:sym_map) { %w[a b].map(&:upcase) }
t(:sym_inject) { [1, 2, 3].inject(&:+) }
t(:sym_lambda) { :upcase.to_proc.lambda? }
t(:pblk) { pb = proc { |&b| b.call(2) }; pb.call { |x| x * 2 } }
t(:pself) { o = Object.new; def o.m(&b) = b.call; o.m { self.class } }
t(:procnew) { Proc.new { |x| x }.call(4) }
t(:kwp) { proc { |a, k: 2| [a, k] }.call(1, k: 3) }
t(:kwl) { lambda { |a, k: 2| [a, k] }.call(1, k: 3) }
t(:splatp) { proc { |*a| a }.call(1, 2) }
t(:destr) { proc { |(a, b), c| [a, b, c] }.call([1, 2], 3) }

# GC: allocate inside bmethods / procs, hold values across calls
class G
  define_method(:mk) { |n| a = []; n.times { |i| a << "s#{i}" * 3 }; a }
  define_method(:pass) { |a, b| [a, b, "x" * 5] }
end
g = G.new
acc = []
200.times { |i| acc << g.pass("a#{i}", [i]); acc << g.mk(5) }
puts acc.size, acc.last.inspect, acc[100].inspect
pp2 = proc { |x| [x.to_s * 2, x] }
puts (0...300).map { |i| pp2.call(i) }.last.inspect
puts GC.count >= 0
