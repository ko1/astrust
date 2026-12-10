# A frozen Class's clone has a frozen metaclass; remove_const / remove_class_variable on a frozen class raise FrozenError
copy = Class.new.freeze.clone
p copy.frozen?, copy.singleton_class.frozen?
k = Class.new; def k.hi = 1; k.freeze
kc = k.clone
p kc.hi, kc.singleton_class.frozen?, kc.clone(freeze: false).singleton_class.frozen?, kc.dup.singleton_class.frozen?
c = Class.new { class_variable_set(:@@c, 1); const_set(:Y1, 2) }.freeze
def t = (yield) rescue [$!.class, $!.message.sub(/0x\h+/, "0x")]
p t { c.remove_class_variable(:@@c) }
p t { c.send(:remove_const, :Y1) }
p [c.class_variables, c.constants]
m = Module.new { const_set(:Y1, 2) }
p t { m.send(:remove_const, :Y1) }
p m.constants
