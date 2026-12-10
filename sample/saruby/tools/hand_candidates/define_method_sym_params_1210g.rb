class C; define_method(:x, &:upcase); end
m = C.instance_method(:x)
p m.parameters, m.arity
p C.new.method(:x).parameters
p :upcase.to_proc.parameters
