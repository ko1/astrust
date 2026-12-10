# waiting for a child / trapping / sleeping opens no descriptor that was not there at boot
if File.directory?("/proc/self/fd")
  fds = -> { Dir.children("/proc/self/fd").size }
  before = fds.()
  system("true")
  pid = spawn("true"); Process.wait(pid)
  old = trap(:USR1) { }
  Process.kill(:USR1, $$); sleep 0.01
  trap(:USR1, old)
  p fds.() - before
else
  p 0
end
