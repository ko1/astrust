# Marshal of a Range: an allocated, never initialized Range dumps a nil excl and loads back
# uninitialized (unfrozen); an initialized plain Range loads frozen, a subclass instance does not.
def t(l); r = yield; p [l, r]; rescue Exception => e; p [l, e.class, e.message]; end
sub = Class.new(Range)
Object.const_set(:RSub1210x, sub)
t(:dump_alloc) { Marshal.dump(Range.allocate) }
t(:load_alloc) { x = Marshal.load(Marshal.dump(Range.allocate)); [x, x.frozen?] }
t(:load_alloc_init) { x = Marshal.load(Marshal.dump(Range.allocate)); x.send(:initialize, 5, 6); [x, x.frozen?] }
t(:load_alloc_init2) { x = Marshal.load(Marshal.dump(Range.allocate)); x.send(:initialize, 5, 6); x.send(:initialize, 7, 8) }
t(:load_sub) { x = Marshal.load(Marshal.dump(RSub1210x.new(1, 2))); [x, x.class, x.frozen?] }
t(:load_sub_alloc) { x = Marshal.load(Marshal.dump(RSub1210x.allocate)); [x, x.class, x.frozen?] }
t(:load_plain) { x = Marshal.load(Marshal.dump(1..2)); [x, x.frozen?] }
t(:load_excl) { x = Marshal.load(Marshal.dump(1...2)); [x, x.frozen?, x.exclude_end?] }
t(:dump_lit_nil) { [Marshal.dump(nil..nil), Marshal.dump(nil...nil)] }
t(:dump_new_nil) { [Marshal.dump(Range.new(nil, nil)), Marshal.dump(Range.new(nil, nil, true))] }
t(:dump_sub_nil) { Marshal.dump(RSub1210x.new(nil, nil)) }
t(:dump_init_nil) { x = Range.allocate; x.send(:initialize, nil, nil); Marshal.dump(x) }
t(:dump_loaded_alloc) { Marshal.dump(Marshal.load(Marshal.dump(Range.allocate))) }
t(:ivar_range) { x = Marshal.load(Marshal.dump(1..2)); Marshal.load(Marshal.dump(x)) }
