# Proc#parameters: unknown keywords are refused; Method#to_proc.parameters(lambda: false) turns required into optional
def t; yield; rescue Exception => e; [e.class, e.message]; end
def m(a, b = 1, *c, d:, e: 2, **f, &g) = nil
def n(a, b) = nil
p t { method(:m).to_proc.parameters }
p t { method(:m).to_proc.parameters(lambda: false) }
p t { method(:n).to_proc.parameters(lambda: false) }
p t { method(:n).to_proc.parameters(lambda: true) }
p t { proc { |a| }.parameters(foo: 1) }
p t { proc { |a| }.parameters(foo: 1, bar: 2) }
p t { proc { |a| }.parameters(lambda: true, foo: 1) }
p t { method(:n).to_proc.parameters(foo: 1) }
