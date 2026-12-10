# BlockLoop in Hash#each / each_pair / each_key / each_value / each_with_index, Array#each_index / reverse_each /
# map! / sort_by / each_slice, Integer#step, Range#each_with_index: break / next / redo / return, arity, splat,
# destructuring, re-entrancy, GC.
def t(l); r = yield; p [l, r]; rescue Exception => e; p [l, :err, e.class, e.message]; end
H = {a: 1, b: 2, c: 3}
t(:h_each2) { r = []; H.each { |k, v| r << [k, v] }; r }
t(:h_each1) { r = []; H.each { |kv| r << kv }; r }
t(:h_each_pair) { r = []; H.each_pair { |k, v| r << k << v }; r }
t(:h_each_splat) { r = []; H.each { |k, *v| r << [k, v] }; r }
t(:h_each_destr) { r = []; {[1, 2] => 3}.each { |(a, b), c| r << [a, b, c] }; r }
t(:h_each_lambda) { r = []; H.each(&->(kv) { r << kv }); r }
t(:h_each_lambda2) { H.each(&->(k, v) { }) }
t(:h_each_next) { r = []; H.each { |k, v| next if v == 2; r << k }; r }
t(:h_each_break) { H.each { |k, v| break k if v == 2 } }
t(:h_each_redo) { n = 0; r = []; H.each { |k, v| n += 1; r << k; redo if n == 2 }; r }
def h_ret; H.each { |k, v| return k if v == 2 }; :no; end
t(:h_each_return) { h_ret }
t(:h_each_modify) { h = {a: 1}; h.each { |k, v| h[:b] = 2 } }
t(:h_each_reenter) { r = []; H.each { |k, v| H.each { |k2, v2| r << v * v2 if k == k2 } }; r }
t(:h_each_key) { r = []; H.each_key { |k| r << k }; r }
t(:h_each_key_break) { H.each_key { |k| break k if k == :b } }
t(:h_each_value) { r = []; H.each_value { |v| r << v * 2 }; r }
t(:h_each_value_next) { r = []; H.each_value { |v| next if v == 1; r << v }; r }
t(:h_ewi) { r = []; H.each_with_index { |(k, v), i| r << [k, v, i] }; r }
t(:h_ewi1) { r = []; H.each_with_index { |x| r << x }; r }
t(:h_ewi_break) { H.each_with_index { |(k, v), i| break [k, i] if i == 1 } }
t(:a_each_index) { r = []; [5, 6, 7].each_index { |i| r << i }; r }
t(:a_each_index_grow) { a = [1, 2]; r = []; a.each_index { |i| r << i; a << 0 if a.size < 4 }; r }
t(:a_each_index_break) { [5, 6, 7].each_index { |i| break i * 10 if i == 1 } }
t(:a_each_index_next) { r = []; [5, 6, 7].each_index { |i| next if i == 1; r << i }; r }
t(:a_each_index_redo) { n = 0; r = []; [5, 6].each_index { |i| n += 1; r << i; redo if n == 1 }; r }
t(:a_reverse_each) { r = []; [1, 2, 3].reverse_each { |x| r << x }; r }
t(:a_reverse_each_shrink) { a = [1, 2, 3, 4]; r = []; a.reverse_each { |x| r << x; a.pop if x == 4 }; r }
t(:a_reverse_each_break) { [1, 2, 3].reverse_each { |x| break x if x == 2 } }
t(:a_reverse_each_destr) { r = []; [[1, 2], [3, 4]].reverse_each { |a, b| r << [a, b] }; r }
t(:a_map_b) { a = [1, 2, 3]; a.map! { |x| x * 2 }; a }
t(:a_map_b_next) { a = [1, 2, 3]; a.map! { |x| next 0 if x == 2; x }; a }
t(:a_map_b_break) { a = [1, 2, 3]; a.map! { |x| break :b if x == 2; x * 10 }; a }
t(:a_map_b_frozen) { [1].freeze.map! { |x| x } }
t(:a_map_b_destr) { a = [[1, 2], [3, 4]]; a.map! { |x, y| x + y }; a }
t(:a_sort_by) { [3, 1, 2].sort_by { |x| -x } }
t(:a_sort_by_str) { %w[bb a ccc].sort_by { |s| s.size } }
t(:a_sort_by_break) { [3, 1, 2].sort_by { |x| break :b if x == 1; x } }
t(:a_sort_by_next) { [3, 1, 2].sort_by { |x| next 0 if x == 1; x } }
t(:a_sort_by_destr) { [[2, :a], [1, :b]].sort_by { |x, y| x } }
t(:a_sort_by_cmp_err) { [1, "a"].sort_by { |x| x } }
t(:a_each_slice) { r = []; [1, 2, 3, 4, 5].each_slice(2) { |s| r << s }; r }
t(:a_each_slice2) { r = []; [1, 2, 3, 4, 5].each_slice(2) { |a, b| r << [a, b] }; r }
t(:a_each_slice_break) { [1, 2, 3, 4].each_slice(2) { |s| break s } }
t(:a_each_slice_next) { r = []; [1, 2, 3, 4].each_slice(2) { |s| next if s[0] == 1; r << s }; r }
t(:a_each_slice_bad) { [1].each_slice(0) { } }
t(:step) { r = []; 1.step(10, 3) { |i| r << i }; r }
t(:step_neg) { r = []; 10.step(1, -4) { |i| r << i }; r }
t(:step_break) { 1.step(10, 3) { |i| break i if i > 4 } }
t(:step_next) { r = []; 1.step(10, 3) { |i| next if i == 4; r << i }; r }
t(:step_redo) { n = 0; r = []; 1.step(5, 2) { |i| n += 1; r << i; redo if n == 1 }; r }
t(:step_float) { r = []; 1.0.step(2.0, 0.5) { |i| r << i }; r }
t(:step_zero) { 1.step(5, 0) { } }
t(:step_kw) { r = []; 1.step(by: 2, to: 6) { |i| r << i }; r }
def step_ret; 1.step(9, 2) { |i| return i if i == 5 }; :no; end
t(:step_return) { step_ret }
t(:r_ewi) { r = []; (1..3).each_with_index { |x, i| r << [x, i] }; r }
t(:r_ewi1) { r = []; (1..3).each_with_index { |x| r << x }; r }
t(:r_ewi_destr) { r = []; (1..3).each_with_index { |*a| r << a }; r }
t(:r_ewi_break) { (1..5).each_with_index { |x, i| break [x, i] if i == 2 } }
t(:r_ewi_next) { r = []; (1..4).each_with_index { |x, i| next if i == 1; r << x }; r }
t(:r_ewi_redo) { n = 0; r = []; (1..3).each_with_index { |x, i| n += 1; r << x; redo if n == 2 }; r }
def r_ewi_ret; (1..5).each_with_index { |x, i| return x if i == 3 }; :no; end
t(:r_ewi_return) { r_ewi_ret }
t(:reentrant) { r = []; [1, 2].each_index { |i| [3, 4].reverse_each { |x| (1..2).each_with_index { |y, j| r << [i, x, y, j] } } }; r }
t(:recur) { def fr(n, a); [1, 2].each_index { |i| a << [n, i]; fr(n - 1, a) if n > 0 && i == 0 }; a; end; fr(2, []) }
t(:blocklocal) { r = []; [1, 2].each_slice(1) { |s; x| x ||= s; r << x }; r }
t(:capture) { ps = []; [1, 2, 3].each_index { |i| ps << -> { i } }; ps.map(&:call) }
t(:capture_h) { ps = []; H.each { |k, v| ps << -> { [k, v] } }; ps.map(&:call) }
t(:raise) { begin; [1, 2].reverse_each { |x| raise "x#{x}" if x == 1 }; rescue => e; e.message; end }
t(:ensure) { r = []; [1, 2].each_index { |i| begin; break if i == 1; ensure; r << :e; end }; r }
t(:throw) { catch(:a) { H.each_key { |k| throw :a, k if k == :b }; :no } }
t(:lastmatch) { r = []; %w[ab cd].each_slice(1) { |(s)| s =~ /(.)/; r << $1 }; r << $~ && $~[0]; r }
t(:self_in_block) { class C; def go; [1].each_index { |x| return self.class }; end; end; C.new.go }
# GC: allocation in every step across the converted loops
t(:gc_h) { h = {}; 2000.times { |i| h[i.to_s] = i.to_s * 2 }; r = []; h.each { |k, v| r << k + v }; h.each_key { |k| r << k + "x" }; h.each_value { |v| r << v + "y" }; h.each_with_index { |(k, v), i| r << "#{k}#{v}#{i}" }; r.size + r.last.size }
t(:gc_a) { a = Array.new(3000) { |i| "s#{i}" }; r = []; a.each_index { |i| r << a[i] + "e" }; a.reverse_each { |s| r << s + "r" }; a.map! { |s| s + "m" }; a.sort_by { |s| s.reverse }.size + a.each_slice(7).to_a.size + r.size }
t(:gc_step) { r = []; 1.step(3000, 1) { |i| r << "s#{i}" }; r.size + r.last.size }
t(:gc_ewi) { r = []; (1..3000).each_with_index { |x, i| r << "#{x}#{i}" }; r.size + r.last.size }
t(:gc_sortby) { a = Array.new(2000) { |i| (i * 7919) % 2000 }; a.sort_by { |x| [x % 10, x.to_s] }.first(3) }
