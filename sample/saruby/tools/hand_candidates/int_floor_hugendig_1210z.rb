# Integer#floor / #ceil toward zero with a huge negative digits count is 0 without computing 10**N
def t; r = yield; p r; rescue Exception => e; puts "#{e.class}: #{e.message}"; end
n = -(2**31)
[10**20, 5, 2**62, 2**70, 0].each do |x|
  t { x.floor(n) }
  t { x.floor(n + 1) }
end
[-(10**20), -5, -(2**62), -(2**70)].each do |x|
  t { x.ceil(n) }
  t { x.ceil(n + 1) }
end
t { 123456.floor(-100) }
t { -123456.ceil(-100) }
t { (10**30).floor(-40) }
t { -(10**30).floor(-40) }
t { (10**30 + 7).floor(-3) }
t { -5.floor(-1) }
t { 5.ceil(-1) }
