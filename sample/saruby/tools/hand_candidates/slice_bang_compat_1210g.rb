def t; yield; rescue => e; [e.class, e.message]; end
p t { "h\xE9llo".b.slice!("é") }
p t { "h\xE9llo".b.slice!("zz") }
p t { "aあ".encode("UTF-16LE").slice!("zz") }
p t { "aあ".encode("UTF-16LE").slice!("é") }
s = "hello".b; p [s.slice!("ll"), s]
s = "hello"; p [s.slice!("é"), s]
s = "héllo"; p [s.slice!("é"), s]
