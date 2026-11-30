#!/usr/bin/env ruby
# gc_bisect.rb [options] <saruby> <file.rb>
#
# Given a file that crashes under SARUBY_GC_STRESS=1, find the allocation ordinal N at which one forced collection
# (SARUBY_GC_AT=N) reproduces the crash.  Needs a gc_check build (the schedule env vars exist only there):
#   make GC=copy FEATURES="gc_check precise no_stack_scan"
#
# Method (docs/gc_moving.md "Schedule modes"): a prefix schedule SARUBY_GC_AT=1-H (a collection at every ordinal up
# to H) crashes once H reaches a threshold M, so M is found by doubling then bisecting (each try = one run).
# The collection at M is then necessary, so SARUBY_GC_AT=M alone is tried first; if it does not crash, the largest
# lo with SARUBY_GC_AT=lo-M still crashing is bisected and a few single ordinals in lo..M are tried.
# The search assumes "more collections in the prefix never hide a crash"; it is checked by the final single-N run,
# and the result says plainly when no single N reproduced.
#
# A run is a crash when the process is killed by a signal other than our own KILL (timeout) or the cgroup's (oom),
# or exits 101 (panic), or prints a GCSCHED-FAIL line.  Each run is capped by --time seconds and --mem.
#
# options: --time S (default 60)  --mem 4G  --env K=V (repeatable, e.g. SARUBY_GC_PRECISE_ALL=1)  --max-runs N (200)
require 'optparse'
require 'tempfile'
require 'shellwords'

opt = { time: 60, mem: '4G', env: {}, max: 200, quiet: false }
OptionParser.new do |o|
  o.on('--time S', Float) { |v| opt[:time] = v }
  o.on('--mem M') { |v| opt[:mem] = v }
  o.on('--env KV') { |v| k, val = v.split('=', 2); opt[:env][k] = val }
  o.on('--max-runs N', Integer) { |v| opt[:max] = v }
  o.on('-q') { opt[:quiet] = true }
end.parse!
saruby, file = ARGV
abort "usage: gc_bisect.rb [options] <saruby> <file.rb>" unless saruby && file
saruby = File.expand_path(saruby)
file = File.expand_path(file)
abort "no such file: #{saruby} / #{file}" unless File.file?(saruby) && File.file?(file)

$runs = 0
def log(opt, s) = (warn s unless opt[:quiet])

# -> [kind, stderr]; kind is :ok, :crash, :timeout, :oom
def run(opt, saruby, file, env)
  abort "gc_bisect: more than #{opt[:max]} runs" if ($runs += 1) > opt[:max]
  err = Tempfile.new('gcb')
  base = %w[SARUBY_GC_STRESS SARUBY_GC_AT SARUBY_GC_RANDOM SARUBY_GC_MAJOR ASTRO_GC_STRESS].to_h { [_1, nil] }
  cmd = ['systemd-run', '--user', '--scope', '-q', '-p', "MemoryMax=#{opt[:mem]}", '-p', 'MemorySwapMax=0', saruby, file]
  pid = Process.spawn(base.merge(opt[:env]).merge(env), *cmd, in: File::NULL, out: File::NULL, err: err.fileno, chdir: File.dirname(file))
  deadline = Process.clock_gettime(Process::CLOCK_MONOTONIC) + opt[:time]
  st = nil
  until (_, st = Process.wait2(pid, Process::WNOHANG)) && st
    if Process.clock_gettime(Process::CLOCK_MONOTONIC) > deadline
      Process.kill('KILL', pid)
      Process.wait(pid)
      err.rewind
      return [:timeout, err.read]
    end
    sleep 0.02
  end
  err.rewind
  text = err.read
  err.close!
  kind = if text.include?('GCSCHED-FAIL') then :crash
         elsif st.signaled? then st.termsig == 9 ? :oom : :crash
         elsif st.exitstatus == 101 then :crash
         else :ok end
  [kind, text]
end

def crash?(opt, saruby, file, env, what)
  kind, text = run(opt, saruby, file, env)
  log(opt, "  run #{$runs}: #{what} -> #{kind}")
  [kind == :crash, text]
end

k0, = run(opt, saruby, file, {})
abort "gc_bisect: the file does not run cleanly without stress (#{k0}); nothing to bisect" unless k0 == :ok
c, stress_text = crash?(opt, saruby, file, { 'SARUBY_GC_STRESS' => '1' }, 'STRESS=1')
abort "gc_bisect: no crash under SARUBY_GC_STRESS=1 (is this a gc_check build?)" unless c

at = ->(spec) { crash?(opt, saruby, file, { 'SARUBY_GC_AT' => spec }, "AT=#{spec}") }

# 1. M = the least H with a collection at every ordinal 1..H crashing
good = 0
hi = 1
last_text = nil
loop do
  c, t = at.("1-#{hi}")
  if c then last_text = t; break end
  good = hi
  hi *= 2
  abort "gc_bisect: no crash for prefixes up to #{good} (the crash may need the natural collection or an interval)" if hi > 2**40
end
while hi - good > 1
  mid = (good + hi) / 2
  c, t = at.("1-#{mid}")
  if c then hi = mid; last_text = t else good = mid end
end
m = hi

# 2. a single collection at M
c, t = at.(m.to_s)
single = nil
if c
  single = m
  last_text = t
else
  # 3. the largest lo with lo..M still crashing, then single ordinals between
  lo_good = 1
  lo_bad = m + 1
  while lo_bad - lo_good > 1
    mid = (lo_good + lo_bad) / 2
    c2, = at.("#{mid}-#{m}")
    if c2 then lo_good = mid else lo_bad = mid end
  end
  lo = lo_good
  cand = ([lo, lo + 1, lo + 2, (lo + m) / 2, m - 1].select { _1 >= lo && _1 < m }.uniq)
  cand.each do |n|
    c3, t3 = at.(n.to_s)
    if c3 then single = n; last_text = t3; break end
  end
  puts "range: collections at ordinals #{lo}..#{m} reproduce (a single one did not)" unless single
end

line = (last_text || stress_text).lines.grep(/GCSCHED-FAIL/).first&.strip ||
       (last_text || stress_text).lines.map(&:strip).reject(&:empty?).first(3).join(' | ')
if single
  puts "first_single_ordinal: #{single}"
else
  puts "first_single_ordinal: none (prefix threshold M=#{m})"
end
puts "prefix_threshold_M: #{m}"
puts "crash: #{line}"
puts "runs: #{$runs}"
puts "replay: SARUBY_GC_AT=#{single || m} #{saruby} #{file}"
exit(single ? 0 : 2)
