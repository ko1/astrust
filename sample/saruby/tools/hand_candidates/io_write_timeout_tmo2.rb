# IO#timeout applies to a write that blocks on a full pipe (it blocked forever)
r, w = IO.pipe
w.timeout = 0.05
begin
  100.times { w.write("x" * 8192) }
  puts "no timeout"
rescue IO::TimeoutError => e
  p [e.class, e.message]
end
r.close
begin; w.close; rescue IOError, Errno::EPIPE, IO::TimeoutError => e; end
r, w = IO.pipe
w.timeout = 0.5
w.write("ok")
w.close
p r.read
