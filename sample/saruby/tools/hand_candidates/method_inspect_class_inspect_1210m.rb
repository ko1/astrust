# Method#inspect shows the receiver's class through its #inspect, a differing owner by name
c = Class.new { def foo(a, b = 1) = 1 }
def c.inspect = "Labeled"
sub = Class.new(c)
def sub.inspect = "Sub"
f = ->(s) { s.gsub(/0x\h+/, "X").sub(/ \S+:\d+>/, ">") }
puts f.(c.new.method(:foo).inspect)
puts f.(c.instance_method(:foo).inspect)
puts f.(sub.new.method(:foo).inspect.sub(/\(#<Class:X>\)|\(#<Class:#{c.object_id}>\)/, "(C)"))
puts f.(sub.new.method(:to_s).inspect)
