# pack: a template changed by an element conversion raises RuntimeError
fmt = +"CC"; o = Object.new; o.define_singleton_method(:to_int) { fmt.clear; 0 }
p(([o, o].pack(fmt) rescue [$!.class, $!.message]))
fmt = +"CC"; o2 = Object.new; o2.define_singleton_method(:to_int) { fmt << "C"; 0 }
p(([o2, o2, 1].pack(fmt) rescue [$!.class, $!.message]))
p [1, 2].pack("CC"), [1, 2].pack("C*")
