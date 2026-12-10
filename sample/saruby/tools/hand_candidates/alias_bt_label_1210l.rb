# the backtrace label of an alias of an inherited class method names the class that defined it
class A; def foo = raise("x"); def blk = [1].each { raise "y" }; end
class B < A; alias bar foo; alias_method :bar2, :foo; alias bblk blk; end
class C < B; alias baz bar; end
def lab
  yield
rescue => e
  puts e.backtrace[0].sub(/.*:(\d+):/, '\1:')
end
lab { B.new.bar }
lab { B.new.bar2 }
lab { B.new.bblk }
lab { C.new.baz }
lab { A.new.foo }
p B.instance_method(:bar).owner, B.instance_method(:bar).name
