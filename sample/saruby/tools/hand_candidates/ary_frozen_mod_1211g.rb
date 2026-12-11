# Frozen receivers and modification during iteration (Array#delete_at fill map! sort_by! sort! []= replace)
def t(n)
  r = yield
  puts "#{n}: #{r.inspect}"
rescue Exception => e
  puts "#{n}: #{e.class} #{e.message}"
end
[[], [1, 2, 3, 4, 5]].each do |init|
  t("delete_at frozen oob") { a = init.dup.freeze; [a.delete_at(99), a.delete_at(-99)] }
  t("delete_at frozen in") { a = init.dup.freeze; a.delete_at(0) }
  t("sort_by! clear") { a = init.dup; a.sort_by! { |x| a.clear; x.to_s }; a }
  t("fill clear") { a = init.dup; a.fill { |i| a.clear; i }; a }
  t("map! clear") { a = init.dup; a.map! { |x| a.clear; x }; a }
  t("sort! freeze") { a = init.dup; a.sort! { |x, y| a.freeze; 0 }; a }
  t("fill freeze") { a = init.dup; a.fill { |i| a.freeze; i }; a }
  t("fill frozen str len") { a = init.dup.freeze; a.fill(:f, 0, '1') }
  t("fill frozen range") { a = init.dup.freeze; a.fill(:f, 1..2) }
  t("fill frozen") { a = init.dup.freeze; a.fill(:f) }
  t("aset frozen too small") { a = init.dup.freeze; a[-9] = 1 }
  t("aset frozen") { a = init.dup.freeze; a[0] = 1 }
  t("replace frozen bad") { a = init.dup.freeze; a.replace(nil) }
  t("replace frozen") { a = init.dup.freeze; a.replace([1]) }
end
