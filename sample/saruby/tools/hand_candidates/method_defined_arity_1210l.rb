# Module#method_defined? takes (name, inherit = true, include_private = false); the others stay 1..2
class A; def f; end; private def g; end; end
def t(tag); r = yield; puts "#{tag}: #{r.inspect}"; rescue Exception => e; puts "#{tag}: #{e.class}: #{e.message.sub(/0x\h+/, 'XX')}"; end
t(:f_tt) { A.method_defined?(:f, true, true) }
t(:g_tt) { A.method_defined?(:g, true, true) }
t(:g_tf) { A.method_defined?(:g, true, false) }
t(:g_t) { A.method_defined?(:g) }
t(:f_four) { A.method_defined?(:f, true, true, 1) }
t(:obj3) { A.method_defined?(Object.new, 1, 2) }
t(:none) { A.method_defined? }
t(:pub3) { A.public_method_defined?(Object.new, 1, 2) }
t(:priv3) { A.private_method_defined?(:g, true, true) }
