# inject(:+) over Integers sends + publicly: a private Integer#+ raises NoMethodError (custom each, Range, Hash)
k = Class.new { include Enumerable; def each; yield 1; yield 2; end }
Integer.class_eval { alias_method :__orig_plus, :+; private :+ }
begin
  p((k.new.inject(:+) rescue $!.class), ((1..2).inject(:+) rescue $!.class), ({a: 1}.inject(0, :+) rescue $!.class))
  p((k.new.reduce(0, :+) rescue $!.class), ((1..3).reduce(:+) rescue $!.class))
  p((k.new.sum rescue $!.class), ((1..2).sum rescue $!.class))
ensure
  Integer.class_eval { public :+ }
end
p k.new.inject(:+), (1..4).inject(:+), k.new.inject(10) { |a, b| a + b }
