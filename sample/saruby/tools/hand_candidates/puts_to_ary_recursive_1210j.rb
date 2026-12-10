# puts of an object whose #to_ary answers a new Array each time ends with [...]
class Integer; def to_ary = [self, -self]; end
puts 7
puts "--"
class Foo; def to_ary = [self, 1]; end
puts Foo.new
puts "--"
a = [1]; a << a; puts a
