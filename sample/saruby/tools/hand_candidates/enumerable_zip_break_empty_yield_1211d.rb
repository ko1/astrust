class S; include Enumerable
  def each; 5.times { |i| $y += 1; yield i + 1 }; end
end
$y = 0
p S.new.zip([1, 2]) { |a| break a }, $y
$y = 0
p S.new.zip([1, 2], [3]) { |a| break a }, $y
$y = 0
p S.new.zip(S.new) { |a| break a }, $y
class N; include Enumerable; def each; yield; yield; end; end
p N.new.cycle { |*a| break a }
p N.new.each_entry { |*a| break a }
p N.new.each_with_index { |*a| break a }
p N.new.first, N.new.first(1)
class N; include Enumerable; def each; yield; yield 1; yield 1, 2; yield [3, 4]; end; end
[:cycle, :each_entry].each do |m|
  r = []; N.new.send(m, *(m == :cycle ? [1] : [])) { |*a| r << a }; p r
  r = []; N.new.send(m, *(m == :cycle ? [1] : [])) { |a| r << a }; p r
  r = []; N.new.send(m, *(m == :cycle ? [1] : [])) { |a, b| r << [a, b] }; p r
end
class S2; include Enumerable; def each; yield 1; yield 2; yield 3; end; end
p S2.new.zip([1, 2]) { |a| $q = a }, S2.new.zip([9].each, S2.new) { |a, b, c| p [a, b, c] }
p (S2.new.zip(3) { } rescue $!.class)
r = []; S2.new.zip([4, 5, 6], 1..2) { |a| r << a }; p r
