# A cfunc given 9+ arguments (ArgVals' heap path): the arguments must survive allocation / GC inside it.
# Portable (CRuby too); run with SARUBY_GC_STRESS=1 for the interesting case.
class C
  9.times { |i| define_method("m#{i}") { i } }
end
ok = 0
40.times do |r|
  names = (0..9).map { |i| "m#{i % 9}" }
  res = C.send(:private, *names)            # returns the arguments as an Array (9+ args)
  ok += 1 if res == names && res.map(&:object_id) == names.map(&:object_id)
  res2 = C.send(:public, *names.map { |n| n.dup })
  ok += 1 if res2.size == 10 && res2.all? { |s| s.is_a?(String) && s.start_with?("m") }
  a = (0..11).map { |i| "arg#{r}-#{i}" * 3 }
  GC.start if r % 10 == 0
  ok += 1 if [].push(*a) == a
  e = (0..9).map { |i| "k#{i}" * 4 }
  ok += 1 if [e].each_with_object([]) { |x, m| m << x }.flatten == e
  ok += 1 if e.dup.values_at(*0..9).zip(e).all? { |p, q| p == q }
  ok += 1 if Array.[](*a) == a
  ok += 1 if format("%s" * 12, *a) == a.join
  ok += 1 if Struct.new(*(0..9).map { |i| :"f#{i}" }).new(*e).to_a == e
end
puts ok == 40 * 8 ? "ok" : "NG #{ok}"
