require 'stringio'
class A1210; def to_str; "STR"; end; def to_s; "TOS"; end; end
class B1210; def to_ary; [1, 2]; end; def to_s; "BTOS"; end; end
class D1210; def to_ary; nil; end; def to_s; "DTOS"; end; end
class C1210; def to_str; "CSTR"; end; def to_s; "CTOS"; end; end
io = StringIO.new
io.puts A1210.new, B1210.new, C1210.new, D1210.new, [A1210.new, [B1210.new]], nil, [], [nil]
p io.string
