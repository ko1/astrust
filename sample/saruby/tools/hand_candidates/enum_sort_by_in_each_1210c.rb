# Enumerable#sort_by runs its block inside #each: Set#add there raises, and a custom each sees the interleaving
require "set"
s = Set[1, 2, 3]
begin
  s.sort_by { |x| s << 99 + x; x }
rescue => e
  p e.class, e.message
end
p s.to_a
class E
  include Enumerable
  def each
    puts "y1"; yield 3
    puts "y2"; yield 1
    puts "y3"; yield [2, :x]
  end
end
p E.new.sort_by { |x| puts "blk #{x.inspect}"; x.is_a?(Array) ? x[0] : x }
p Set[3, 1, 2].sort_by { |x| -x }
p({a: 2, b: 1}.sort_by { |k, v| v })
