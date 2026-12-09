# Proc#== / eql? / hash for Procs that are not iseq blocks: equal to their dup / clone
def chk(name, x, y = nil)
  d = x.dup; c = x.clone
  puts "#{name}: dup==#{x == d} clone==#{x == c} eql=#{x.eql?(d)} hash=#{x.hash == d.hash} chash=#{x.hash == c.hash}"
end
m = 5.method(:+)
chk "method", m.to_proc
chk "sym", :upcase.to_proc
chk "lambda", lambda { 1 }
pr = proc { 1 }
chk "proc", pr
chk "compose", (pr >> pr)
p 5.method(:+).to_proc == 5.method(:+).to_proc
p :a.to_proc == :b.to_proc
p m.to_proc == pr
p m.to_proc.hash == m.to_proc.dup.hash
