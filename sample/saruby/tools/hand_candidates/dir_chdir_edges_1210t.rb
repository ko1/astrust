# Dir.chdir with no HOME / LOGDIR, unknown keywords of Dir.open, chdir during another thread's chdir block, a plain chdir inside a block warns
def t(tag); r = yield; puts "#{tag}: #{r.inspect}"; rescue Exception => e; puts "#{tag}: #{e.class}: #{e.message}"; end
def Warning.warn(msg, **) = puts("warn: #{msg.sub(/\A\S*:\d+: /, 'F:L: ').lines.first}")
require 'tmpdir'
Dir.mktmpdir do |root|
  here = Dir.pwd
  t(:noarg) { h = ENV.delete("HOME"); l = ENV.delete("LOGDIR"); begin; Dir.chdir; ensure; ENV["HOME"] = h; ENV["LOGDIR"] = l if l; end }
  t(:unknown_kw) { Dir.open(root, xawqij: "a") {} }
  t(:same_thread) { Dir.chdir(root) { Dir.chdir(root) }; :ok }
  t(:other_thread) do
    q = Thread::Queue.new
    th = Thread.new { q.pop; Dir.chdir(here) rescue $!.class }
    Dir.chdir(root) { q.push nil; th.value }
  end
  Dir.chdir(here)
end
