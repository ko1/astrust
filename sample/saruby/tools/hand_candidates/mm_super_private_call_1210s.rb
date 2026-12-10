# NoMethodError#private_call? after a method_missing that calls super
class MM; def method_missing(n, *a) = n == :ok ? :handled : super; end
def t(n); r = yield; puts "#{n}: #{r.inspect}"; rescue NoMethodError => e; puts "#{n}: #{e.class} #{e.private_call?}"; end
t(1) { MM.new.send(:zz) }
t(2) { MM.new.zz }
t(3) { MM.new.__send__(:zz, 1) }
t(4) { MM.new.public_send(:zz) }
t(5) { MM.new.instance_eval { zz() } }
t(6) { MM.new.send(:ok) }
t(7) { Object.new.send(:zz) }
