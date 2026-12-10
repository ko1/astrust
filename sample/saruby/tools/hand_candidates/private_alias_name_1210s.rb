# the visibility error names the called (alias) name, for a C method and a Ruby one, at a cached site too
class Opts < Hash
  alias _get []
  private :_get
end
class Foo; def bar = 1; alias baz bar; private :baz; protected :bar; end
o = Opts.new.merge!(a: 1)
f = Foo.new
3.times do
  begin; o._get(:a); rescue NoMethodError => e; puts e.message; end
  begin; f.baz; rescue NoMethodError => e; puts e.message; end
  begin; f.bar; rescue NoMethodError => e; puts e.message; end
  begin; o.public_send(:_get, :a); rescue NoMethodError => e; puts e.message; end
end
