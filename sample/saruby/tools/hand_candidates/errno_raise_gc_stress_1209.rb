# Errno raised from cfuncs (File.open / File.read / IO#winsize=) keeps its message and errno across GC.
# Meant for t/hand (copy to ~/ruby/rubyharness/t/hand/); run with SARUBY_GC_STRESS=1 for the interesting case.
require "io/console"
ok = 0
120.times do |i|
  begin
    File.open("/nonexistent_dir_1209/#{i}")
  rescue Errno::ENOENT => e
    ok += 1 if e.errno == Errno::ENOENT::Errno && e.message.start_with?("No such file or directory") && e.message.end_with?("/#{i}")
  end
  begin
    File.read("/nonexistent_dir_1209/x#{i}")
  rescue SystemCallError => e
    ok += 1 if e.errno == 2 && e.message.include?("x#{i}")
  end
  begin
    File.open("/dev/null") { |f| f.winsize = [24, 80] }
  rescue SystemCallError => e
    ok += 1 if e.errno == Errno::ENOTTY::Errno
  end
  GC.start if i % 40 == 0
end
p ok
