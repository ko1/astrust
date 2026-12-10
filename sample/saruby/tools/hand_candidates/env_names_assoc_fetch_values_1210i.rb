# ENV.assoc checks the name like [] does; ENV.fetch_values; names / values in an ASCII-incompatible encoding are rejected
ENV["SARUBY_1210I"] = "v"
p((ENV.assoc("foo\0bar") rescue $!), ENV.assoc("SARUBY_1210I"), ENV.assoc("SARUBY_NOPE_1210I"))
p ENV.fetch_values("SARUBY_1210I", "SARUBY_1210I"), (ENV.fetch_values("SARUBY_NOPE_1210I") rescue $!.class), ENV.fetch_values("SARUBY_NOPE_1210I") { |k| k.size }
p((ENV.fetch_values("foo\0bar") rescue $!), ENV.fetch_values)
v = "\xa1\xa1".force_encoding("UTF-16LE")
p((ENV[v] rescue $!), (ENV.assoc(v) rescue $!), (begin; ENV["SARUBY_1210I"] = v; rescue => e; e; end))
ENV.delete("SARUBY_1210I")
