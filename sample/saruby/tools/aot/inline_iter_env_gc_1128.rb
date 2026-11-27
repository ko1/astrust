# A baked inline iterator (Range#map / Array#map / #select) whose block reads an outer local,
# with collections landing on the loop's result allocation.  saruby AOT before the fix: SEGV
# (the block frame's self / env slots sat above sp and a collection reset them to nil).
r = 0
j = 0
while j < 200_000
  r += (1..20).map { |x| x + j }.length
  r += [j, 1, 2].map { |x| x + j }.length
  r += [j, 1, 2].select { |x| x > j }.length
  j += 1
end
p r
