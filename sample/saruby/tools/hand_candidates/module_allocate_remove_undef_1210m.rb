# Module.allocate is undefined; remove_method of an undef'd name is "not defined" (the undef stays)
def t; yield; rescue Exception => e; [e.class, e.message.gsub(/0x\h+/, "XX")]; end
p t { Module.allocate }
p t { Class.new(Module).allocate }
p Module.respond_to?(:allocate)
p Class.instance_method(:allocate).bind_call(Module).class
p Module.new.class, Class.new(Module).new.class.class
class UM; def x; end; end
class UM; undef_method :x; end
p t { UM.send(:remove_method, :x) }
p UM.instance_methods(false), t { UM.new.x }
class UM2; def y; end; def w; end; end
class UM2; undef_method :y; end
p t { UM2.send(:remove_method, :w, :y, :zz) }
p UM2.instance_methods(false)
