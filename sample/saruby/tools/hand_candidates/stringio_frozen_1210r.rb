# A frozen StringIO still reads (its state is a separate holder), dup / clone work; writes and state changes raise FrozenError
require "stringio"
def t(l)
  r = yield
  p [l, r]
rescue => e
  p [l, e.class]
end
io = StringIO.new(+"abc\ndef\n").freeze
t(:frozen) { io.frozen? }
t(:clone) { io.clone.frozen? }
t(:clone_unfrozen) { io.clone(freeze: false).frozen? }
t(:dup) { io.dup.frozen? }
t(:read) { [io.gets, io.pos, io.lineno, io.eof?, io.getc, io.read, io.eof?] }
t(:size) { [io.size, io.string, io.closed?, io.closed_read?, io.closed_write?, io.external_encoding] }
t(:rewind) { io.rewind }
t(:pos_set) { io.pos = 1 }
t(:lineno_set) { io.lineno = 3 }
t(:close) { io.close }
t(:write) { io.write("x") }
t(:string_set) { io.string = "q" }
f = StringIO.new(+"xyz").freeze
g = f.dup
g.read(1)
h = f.clone
h.read(1)
t(:copies) { [f.pos, g.pos, h.pos, g.frozen?, h.frozen?] }
