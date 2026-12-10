# super_method of an alias searches past the class that defined the original method
class P1; def m = :p1; end
class P4 < P1; alias m2 m; def m = :p4; end
p P4.instance_method(:m2).owner, P4.instance_method(:m2).super_method
p P4.instance_method(:m).super_method.owner
class Q0; def m = :q0; end
class Q1 < Q0; def m = :q1; end
class Q2 < Q1; alias m2 m; end
p Q2.instance_method(:m2).owner, Q2.instance_method(:m2).super_method.inspect.sub(/ \S+:\d+>/, ">")
class R1 < Q0; alias m3 m; end
p R1.instance_method(:m3).owner, R1.instance_method(:m3).super_method.inspect.sub(/ \S+:\d+>/, ">")
