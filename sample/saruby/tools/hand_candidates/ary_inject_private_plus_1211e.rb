# Array#inject(:+) / inject(0, :+) call the operator publicly: a private Integer#+ raises NoMethodError.
p([1, 2, 3].inject(:+))
p([1, 2, 3].inject(0, :+))
class Integer; private :+; end
[[1, 2, 3], [1, 2], [5]].each do |a|
  r = (a.inject(:+) rescue $!.class)
  p r
  r = (a.inject(0, :+) rescue $!.class)
  p r
  r = (a.inject { |x, y| x * y } rescue $!.class)
  p r
end
p((1..3).inject(:+)) rescue p $!.class
