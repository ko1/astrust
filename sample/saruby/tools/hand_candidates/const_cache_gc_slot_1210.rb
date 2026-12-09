# a constant holding a fresh object, read in a loop across GC.start (const cache must follow a moved object)
class Box; attr_reader :a; def initialize(n); @a = Array.new(8) { |i| "s#{n}-#{i}" }; end; end
BOX = Box.new(1)
LIST = (0...50).map { |i| "elem#{i}" }
module M; INNER = Box.new(2); def self.get; INNER; end; end
sum = 0
200.times do |i|
  sum += BOX.a.size + LIST.size + M.get.a[3].size
  junk = Array.new(200) { |k| "j#{k}" }
  GC.start if i % 10 == 0
  raise "BOX lost" unless BOX.a[7] == "s1-7" && LIST[49] == "elem49" && M::INNER.a[0] == "s2-0"
end
puts sum
Object.send(:remove_const, :BOX)
BOX = Box.new(3)
GC.start
puts BOX.a[0]
