# Method#inspect of a super_method found in an included / prepended module is labelled by the module alone
o = Object.new
m2 = Module.new { def to_s = "p" }
o.singleton_class.prepend(m2)
p o.method(:to_s).super_method.inspect
class A; def f(a) = 1; end
class B < A; def f(a, b = 2) = 2; end
p B.new.method(:f).super_method.inspect.sub(/ \S+:\d+>/, ">")
