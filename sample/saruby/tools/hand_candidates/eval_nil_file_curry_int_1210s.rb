# an explicit nil file of Binding#eval / Kernel#eval is a TypeError; Proc#curry's arity is an int
def t(n); r = yield; puts "#{n}: #{r.inspect}"; rescue Exception => e; puts "#{n}: #{e.class}: #{e.message}"; end
b = binding
t(1) { eval('__FILE__', nil)[0, 7] }
t(2) { eval('__FILE__', b, nil) }
t(3) { eval('__FILE__', nil, nil) }
t(4) { b.eval('__FILE__', nil) }
t(5) { b.eval('__FILE__', nil, 5) }
t(6) { b.eval('__LINE__', "x", 7) }
t(7) { b.eval('__FILE__')[0, 7] }
t(8) { instance_eval('__FILE__', nil)[0, 7] }
t(9) { ->(*a) { a }.curry(2**40) }
t(10) { ->(*a) { a }.curry(-2**40) }
t(11) { ->(*a) { a }.curry(2**31) }
t(12) { ->(*a) { a }.curry(2).(1, 2) }
