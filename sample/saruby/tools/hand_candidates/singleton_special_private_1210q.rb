# def of initialize & co. in a singleton class stays public; clone's singleton copy makes them private (2026-12-10)
o = Object.new
def o.hi = 1
def o.initialize_copy(x) = (p [:ic, singleton_methods.sort]; super)
c = o.clone
p c.singleton_methods.sort, c.hi
d = o.dup
p d.singleton_methods
o2 = Object.new
class << o2; def initialize_clone(x) = 1; def initialize = 1; end
p o2.singleton_class.private_method_defined?(:initialize_clone), o2.singleton_methods.sort
p o2.clone.singleton_class.private_method_defined?(:initialize_clone)
