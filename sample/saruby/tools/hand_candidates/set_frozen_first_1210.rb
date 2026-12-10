# fix-4（2026-11-29）: Set#each の中の delete / subtract(self) が 1 つ飛ばす・凍結した Set の select! / reject! / keep_if / replace / subtract / collect! が FrozenError にならない
def t(l)
  r = begin; yield; rescue Exception => e; [e.class, e.message]; end
  puts "#{l}: #{r.inspect}"
end
s = Set[1, 2].freeze
[[:select!, []], [:reject!, []], [:keep_if, []], [:delete_if, []], [:filter!, []], [:collect!, []], [:map!, []], [:replace, [Set[1]]], [:replace, [s]], [:replace, [1]], [:subtract, [Set[]]], [:subtract, [nil]], [:subtract, [s]], [:merge, [[1]]], [:add, [3]], [:clear, []], [:delete, [1]], [:delete?, [9]]].each do |m, args|
  t("frozen #{m}(#{args.inspect})") { s.send(m, *args) { false }.class }
end
t("unfrozen subtract") { u = Set[1, 2, 3]; u.subtract(Set[2]); u }
t("unfrozen replace") { u = Set[1, 2, 3]; u.replace([7, 8]); u }
t("unfrozen select!") { u = Set[1, 2, 3]; [u.select! { |x| x > 1 }, u] }
t("unfrozen collect!") { u = Set[1, 2, 3]; u.collect! { |x| x * 2 }; u }
t("subtract self") { u = Set[1, 2, 3]; u.subtract(u); u }
t("each delete all") { u = Set[1, 2, 3]; u.each { |x| u.delete(x) }; u }
t("each delete odd") { u = Set[1, 2, 3, 4]; seen = []; u.each { |x| seen << x; u.delete(x) if x.odd? }; [u, seen] }
t("each delete earlier") { u = Set[1, 2, 3, 4]; seen = []; u.each { |x| seen << x; u.delete(1) if x == 2 }; [u, seen] }
t("each delete later") { u = Set[1, 2, 3, 4]; seen = []; u.each { |x| seen << x; u.delete(4) if x == 2 }; [u, seen] }
t("each add") { u = Set[1, 2, 3]; u.each { |x| u << 9 if x == 1 }; u }
t("each break") { u = Set[1, 2, 3]; u.each { |x| break x }; u }
t("each plain") { u = Set[1, 2, 3]; seen = []; u.each { |x| seen << x }; seen }
t("big subtract") { u = Set.new(1..50); u.subtract(u); u.size }
t("sub subtract") { k = Class.new(Set); u = k.new([1, 2, 3]); u.subtract(u); u.size }
