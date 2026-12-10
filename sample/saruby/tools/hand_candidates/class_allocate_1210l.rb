# Class.allocate is a TypeError (no uninitialized classes); Class.new and subclasses still work
def t(tag); r = yield; puts "#{tag}: #{r.inspect}"; rescue Exception => e; puts "#{tag}: #{e.class}: #{e.message}"; end
t(:alloc) { Class.allocate }
t(:bind) { Class.instance_method(:allocate).bind_call(Class) }
t(:new) { Class.new.new.class.class }
t(:new_sup) { Class.new(String).superclass }
t(:plain) { Class.new.allocate.class.class }
