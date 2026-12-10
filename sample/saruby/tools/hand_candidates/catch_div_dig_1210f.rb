# catch takes at most one tag; Integer#div(NaN) / ceildiv(NaN) FloatDomainError; dig on true/false/nil names TrueClass etc.; GBK/CP949 0x80
t = ->(&b) { begin; p b.call; rescue Exception => e; p [e.class, e.message]; end }
t.call { catch(:a, :b) { } }
t.call { catch(:a, :b) }
t.call { catch(:a) { throw :a, 3 } }
t.call { 7.div(Float::NAN) }
t.call { 7.div(Float::INFINITY) }
t.call { 7.div(-Float::INFINITY) }
t.call { (2**70).div(Float::NAN) }
t.call { 7.ceildiv(Float::NAN) }
t.call { 7.div(2.0) }
t.call { 7.div(0.0) }
t.call { [true].dig(0, 1) }
t.call { [false].dig(0, 1) }
t.call { [nil, 1].dig(1, 1) }
t.call { { a: true }.dig(:a, 1) }
t.call { S = Struct.new(:a); S.new(true).dig(:a, 1) }
%w[GBK CP949 CP936 GB18030 EUC-KR Big5].each do |e|
  s = "\x80".dup.force_encoding(e)
  p [e, s.valid_encoding?, s.length, s.ord, (0x80.chr(e) rescue $!.class), ("a\x80b".dup.force_encoding(e).chars.size)]
  p [e, ("a\x80\x41".dup.force_encoding(e).valid_encoding?), "\x80".dup.force_encoding(e).inspect]
end
