# Module#using called on another receiver
M = Module.new
def t = (yield rescue $!)
p t { self.using M }
p t { eval("module MM2; Module.new.send(:using, M); end") }
p t { eval("module MM3; Module.new.send(:using, M); end"); :unreachable }.class
p t { Object.new.instance_eval { using M } }.class
module MM4; using M; end
puts "ok"
