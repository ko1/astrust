# Range#initialize freezes only a plain Range: a singleton class with a method keeps it unfrozen
def t(l); r = yield; p [l, r]; rescue Exception => e; p [l, e.class, e.message]; end
t(:instance_eval) { x = Range.allocate; x.instance_eval { initialize 1, 2 }; [x, x.frozen?] }
t(:instance_eval_twice) { x = Range.allocate; x.instance_eval { initialize 1, 2 }; x.instance_eval { initialize 3, 4 } }
t(:singleton_new) { x = Range.allocate; def x.foo; end; x.send(:initialize, 1, 2); [x, x.frozen?] }
t(:singleton_twice) { x = Range.allocate; def x.foo; end; x.send(:initialize, 1, 2); x.send(:initialize, 3, 4) }
t(:plain) { x = Range.allocate; x.send(:initialize, 1, 2); [x, x.frozen?] }
