# Hash#replace TypeError names the class; Array#| with a to_ary answering nil; compare_by_identity on a frozen identity Hash; update whose block clears the receiver
def t; r = yield; p r; rescue Exception => e; p [e.class, e.message]; end
t { {}.replace(nil) }
t { {}.replace([1]) }
t { {}.replace(:s) }
t { {}.replace(1) }
o = Object.new; def o.to_ary = nil
t { [1] | o }
t { [1] + o }
t { [1] & o }
t { [1] - o }
t { [1].concat(o) }
t { h = {a: 1}.compare_by_identity.freeze; h.compare_by_identity.equal?(h) }
t { {a: 1}.freeze.compare_by_identity }
t { h = {a: 1, b: 2}; h.update({a: 1}) { |k, o, n| h.clear; o }; h }
t { h = {a: 1, b: 2}; h.update({a: 1, c: 3}) { |k, o, n| h.clear; 7 }; h }
t { h = {a: 1, b: 2}; h.update({a: 5}) { |k, o, n| o + n } }
