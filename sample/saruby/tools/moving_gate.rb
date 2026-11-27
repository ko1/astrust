#!/usr/bin/env ruby
# moving_gate.rb: the gate of the moving-GC conversion (docs/gc_moving_1c.md 13.2, docs/gc_moving_1c_recipe.md).
#
#   ruby tools/moving_gate.rb [options] [SARUBY]
#
# Runs t/hand files with SARUBY (default ./saruby; it must be the binary of
# `make GC=copy FEATURES="gc_check precise"`) under SARUBY_GC_PRECISE_ALL=1 (no machine-stack scan) and
# SARUBY_GC_STRESS=<interval> (PURGE is on in that build), cwd = t/hand, stdin /dev/null, `timeout -s KILL`,
# core dumps off, NO address-space limit (GC=copy reserves a 64 GiB arena).
#
# HEADLINE = the number of files that PASS: no crash (signal 4/6/7/11, a Rust panic, the stale-reference abort) and no
# timeout.  With --ref DIR (outputs `<file>.out` of the default build, made by --make-ref) it also counts the files
# whose output is the default build's ("same").
#
#   --list FILE      t/hand file names, one per line (default: every *.rb except the five excluded)
#   --out DIR        outputs `<file>.out` and `state.tsv` (file, class) (default: a new directory under $TMPDIR or /tmp)
#   --base STATE     an earlier state.tsv: print every file whose class changed; exit 1 if a file that passed no longer does
#   --ref DIR        outputs of the default build to compare with
#   --make-ref       run SARUBY with no GC environment and only write outputs to --out (to make a --ref directory)
#   --interval N     SARUBY_GC_STRESS (default 1; a unit is done only when 7 and 17 also pass on what passes at 1)
#   --bt DIR         gdb backtraces (8 frames) of the crashed files -> DIR/<file>.bt, for tools/moving_worklist.rb
#   --jobs N         processes at a time (default 4: the machine is shared)
#   --timeout S      seconds per file (default 60)
#   --hand DIR       t/hand (default ~/ruby/rubyharness/t/hand)
#
# Exit: 0 ok; 1 a regression against --base; 2 the harness is wrong (not the copy / gc_check / no-scan binary, the
# heap arena could not be reserved, a missing file): never a number from a broken run.
require 'optparse'
require 'fileutils'
require 'tmpdir'
EXCLUDED = %w[gem_w19_core_fixes_1027 cruby_test_ruby_fixes_1017 proc_marshal_compat_1018 huge_index_count_1126 range_nmin_stream_1125]
o = { interval: 1, jobs: 4, timeout: 60, hand: File.join(Dir.home, 'ruby/rubyharness/t/hand') }
OptionParser.new do |p|
  p.on('--list FILE') { o[:list] = _1 }
  p.on('--out DIR') { o[:out] = _1 }
  p.on('--base STATE') { o[:base] = _1 }
  p.on('--ref DIR') { o[:ref] = _1 }
  p.on('--make-ref') { o[:make_ref] = true }
  p.on('--bt DIR') { o[:bt] = _1 }
  p.on('--interval N', Integer) { o[:interval] = _1 }
  p.on('--jobs N', Integer) { o[:jobs] = _1 }
  p.on('--timeout S', Integer) { o[:timeout] = _1 }
  p.on('--hand DIR') { o[:hand] = _1 }
end.parse!
bin = File.expand_path(ARGV[0] || './saruby')
def die(msg) = (warn("moving_gate: HARNESS: #{msg}"); exit 2)
die "#{bin} is not executable" unless File.executable?(bin)
die "#{o[:hand]} is not a directory" unless File.directory?(o[:hand])
env = o[:make_ref] ? {} : { 'SARUBY_GC_PRECISE_ALL' => '1', 'SARUBY_GC_STRESS' => o[:interval].to_s }
unless o[:make_ref]
  # the binary must say it is the copy backend with checks, PURGE and no stack scan
  banner = IO.popen(env.merge('ASTRO_GC_BANNER' => '1'), [bin, '-e', '0'], err: [:child, :out], &:read)
  die "not the binary of `make GC=copy FEATURES=\"gc_check precise\"` (banner: #{banner.lines.first.to_s.strip.inspect})" unless banner =~ /gc=copy(-gen)?-check .*purge=true .*precise_all=true/
end
files = if o[:list] then File.readlines(o[:list], chomp: true).reject(&:empty?)
        else Dir.children(o[:hand]).grep(/\.rb\z/).sort.reject { EXCLUDED.include?(_1.delete_suffix('.rb')) } end
die 'empty file list' if files.empty?
files.each { die "#{_1} is not in #{o[:hand]}" unless File.file?(File.join(o[:hand], _1)) }
# read before running: --out may be the directory --base lives in
base = o[:base] && File.readlines(o[:base], chomp: true).to_h { _1.split("\t") }
out = o[:out] ? File.expand_path(o[:out]) : Dir.mktmpdir('moving_gate-')
FileUtils.mkdir_p(out)
store = File.join(File.dirname(bin), 'preload_store')
FileUtils.rm_rf(store)
t0 = Time.now
q = Queue.new; files.each { q << _1 }
Array.new(o[:jobs]) {
  Thread.new do
    while (f = (q.pop(true) rescue nil))
      of = File.join(out, "#{f}.out")
      pid = Process.spawn(env, 'timeout', '-s', 'KILL', o[:timeout].to_s, bin, f, chdir: o[:hand], in: '/dev/null', out: of, err: [:child, :out], rlimit_core: 0)
      _, st = Process.wait2(pid)
      File.open(of, 'a') { |io| io.puts "exit=#{st.exitstatus.inspect} signal=#{st.termsig.inspect}" }
    end
  end
}.each(&:join)
FileUtils.rm_rf(store)
if o[:make_ref]
  puts "moving_gate: reference outputs of #{files.size} files in #{out}"
  exit 0
end
cls = files.to_h do |f|
  s = File.read(File.join(out, "#{f}.out"), encoding: 'BINARY')
  die "#{f}: the heap arena could not be reserved (an address-space limit is set?)" if s.include?('cannot reserve the heap arena')
  c = if s =~ /^exit=nil signal=9$/ then 'timeout'
      elsif s =~ /^exit=nil signal=(6|11|7|4)$|panicked at|a stale reference/ then 'crash'
      else 'pass' end
  [f, c]
end
File.write(File.join(out, 'state.tsv'), cls.map { |f, c| "#{f}\t#{c}\n" }.join)
t = cls.values.tally
line = "HEADLINE pass #{t.fetch('pass', 0)} of #{files.size} (crash #{t.fetch('crash', 0)}, timeout #{t.fetch('timeout', 0)})  interval #{o[:interval]}  #{(Time.now - t0).round}s  out #{out}"
if o[:ref]
  same = files.count do |f|
    r = File.join(o[:ref], "#{f}.out")
    die "#{r} is missing (make it with --make-ref)" unless File.file?(r)
    cls[f] == 'pass' && File.read(r, encoding: 'BINARY') == File.read(File.join(out, "#{f}.out"), encoding: 'BINARY')
  end
  line << "  same-as-default #{same}"
end
puts line
if o[:bt]
  FileUtils.mkdir_p(o[:bt])
  bq = Queue.new; cls.each { |f, c| bq << f if c == 'crash' }
  Array.new(o[:jobs]) {
    Thread.new do
      while (f = (bq.pop(true) rescue nil))
        r = IO.popen(env, ['timeout', '-s', 'KILL', (o[:timeout] + 30).to_s, 'gdb', '-batch', '-ex', 'run', '-ex', 'bt', '--args', bin, f], chdir: o[:hand], in: '/dev/null', err: [:child, :out], &:read)
        File.write(File.join(o[:bt], "#{f}.bt"), r.lines.grep(/^#\d+ /).first(8).map { _1.sub(/ \(.*\) at /, ' at ').sub(/0x[0-9a-f]+ in /, '') }.join)
      end
    end
  }.each(&:join)
  puts "backtraces of #{t.fetch('crash', 0)} crashed files in #{o[:bt]}"
end
rc = 0
if o[:base]
  ch = files.select { base.key?(_1) && base[_1] != cls[_1] }
  puts "changed against #{o[:base]}: " + (ch.empty? ? 'none' : ch.map { [base[_1], cls[_1]] }.tally.map { |(a, b), n| "#{a}->#{b} #{n}" }.join(', '))
  ch.each { puts "  #{_1}: #{base[_1]} -> #{cls[_1]}" }
  if ch.any? { base[_1] == 'pass' }
    puts 'REGRESSION: a file that passed no longer does'
    rc = 1
  end
end
exit rc
