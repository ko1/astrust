# pack of an integer directive: NaN / Infinity is a FloatDomainError; the unknown-directive message inspects the template as a String
def t; r = yield; p r; rescue Exception => e; puts "#{e.class}: #{e.message}"; end
%w[C c S s L l Q q n N v V U w].each do |d|
  t { [Float::NAN].pack(d) }
  t { [Float::INFINITY].pack(d) }
  t { [-Float::INFINITY].pack(d) }
  t { [1.9].pack(d) }
end
t { [1].pack("C\0C") }
t { [1].pack("C\x01C") }
t { [1].pack("C\xffC") }
t { [1].pack("\0") }
t { [1].pack("Cé") }
