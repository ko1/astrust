# Marshal.load of a class path that does not resolve: the message carries the path up to and
# including the "::" that follows the failing segment (rb_path_to_class).
module MrX; module Y; end; end
def obj(path) = "\x04\bo:".b + (path.bytesize + 5).chr + path.b + "\x00".b
def t(s)
  p Marshal.load(s)
rescue Exception => e
  p [e.class, e.message]
end
["MrX::N::Foo", "MrX::Foo", "NoSuch9", "NoSuch9::A::B", "MrX::Y::Q", "MrX::Y::", "MrX:Y", "MrX:::Y", "MrX::Y:", "::A", "MrX::", "MrX::Y::Q::R"].each { |s| t(obj(s)) }
["NoSuch::A", "MrX::Z::"].each { |s| t("\x04\bc".b + (s.bytesize + 5).chr + s.b) }
t("\x04\bm".b + 14.chr + "NoSuch9::".b)
