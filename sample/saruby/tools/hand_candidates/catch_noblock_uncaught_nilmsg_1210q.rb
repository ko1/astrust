# catch without a block: "no block given"; UncaughtThrowError with a nil message: format raises TypeError (2026-12-10)
def t
  r = yield
  p r
rescue Exception => e
  p [e.class, e.message]
end
t { catch }
t { catch(:a) }
t { UncaughtThrowError.new(:t, 1).message }
t { UncaughtThrowError.new(:t, 1, "u %p").message }
t { catch(:a) { throw :b } }
t { catch(:a) { throw :a, 3 } }
