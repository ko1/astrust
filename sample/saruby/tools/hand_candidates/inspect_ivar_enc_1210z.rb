# Kernel#inspect appends the ivar names / values with encoding negotiation (rb_str_buf_append);
# a name the result cannot take is transcoded into the result's encoding.  A fresh class per case keeps the ivar order.
def t = (yield rescue [$!.class, $!.message])
e = "@\xA4\xA2".force_encoding("EUC-JP"); u = "@い"; s = "@\x82\xA0".force_encoding("Shift_JIS")
[[e], [u], [e, u], [u, e], [e, s], [e, :@a], [u, s], [:@a, e]].each do |names|
  o = Class.new.new
  names.each_with_index { |n, i| o.instance_variable_set(n, i + 1) }
  p t { r = o.inspect; [r.encoding, r.valid_encoding?, r.gsub(/0x\h+/, "X")] }
end
o = Class.new.new; o.instance_variable_set(e, "é"); p t { o.inspect.encoding }
o = Class.new.new; o.instance_variable_set(u, "\xA4\xA2".force_encoding("EUC-JP")); p t { o.inspect.encoding }
o = Class.new.new; o.instance_variable_set(e, "x".encode("EUC-JP")); p t { o.inspect.encoding }
o = Class.new.new; o.instance_variable_set(e, "あ"); p t { o.inspect.encoding }
o = Class.new.new; o.instance_variable_set(e, o)
p t { o.inspect.gsub(/0x\h+/, "X").force_encoding("BINARY") }
o = Class.new.new; o.instance_variable_set(e, [1, :a, nil]); o.instance_variable_set(:@b, "s".encode("EUC-JP"))
p t { o.inspect.gsub(/0x\h+/, "X").force_encoding("BINARY") }
