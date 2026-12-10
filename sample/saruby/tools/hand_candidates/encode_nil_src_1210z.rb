# String#encode(dst, nil): a nil source encoding is the receiver's own
def t; r = yield; [r, r.encoding]; rescue Exception => e; [e.class, e.message]; end
s = "aあ"
p t { s.encode("UTF-8", nil) }
p t { s.encode("UTF-16LE", nil) }
p t { s.encode("EUC-JP", nil) }
p t { s.encode("UTF-8", nil, invalid: :replace) }
p t { s.encode("EUC-JP", nil, xml: :text) }
p t { s.dup.encode!("UTF-16BE", nil) }
p t { s.encode(nil) }
p t { s.encode(nil, "UTF-8") }
