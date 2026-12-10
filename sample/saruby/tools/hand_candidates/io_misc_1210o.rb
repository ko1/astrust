# IO.foreach argc before the Enumerator, IO.new sets close-on-exec, IO#wait(nil) message
require "fcntl"
def t; p yield; rescue Exception => e; p [e.class, e.message]; end
t { IO.foreach }
t { IO.foreach("/dev/null").class }
f = File.open(__FILE__)
t { g = IO.new(f.fcntl(Fcntl::F_DUPFD)); r = g.close_on_exec?; g.close; r }
r, w = IO.pipe
t { w.wait(:w, nil) }
t { w.wait(:w, "a") }
