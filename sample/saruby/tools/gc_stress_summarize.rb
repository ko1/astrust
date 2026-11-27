#!/usr/bin/env ruby
# gc_stress_summarize.rb RESDIR [--quiet-lists]: summary of one gc_stress_gate.sh (backend, mode) result directory.
# Prints one line per stress variant (files run / same / fail by class / slow) and writes <label>.fail.txt, <label>.slow.txt.
# Exit status 0 always; the caller reads the numbers.
res = ARGV[0] or abort "usage: gc_stress_summarize.rb RESDIR"
base = File.exist?("#{res}/base.tsv") ? File.readlines("#{res}/base.tsv", chomp: true).map { |l| l.split("\t", -1) }.uniq(&:first) : []
done = File.exist?("#{res}/done.list") ? File.readlines("#{res}/done.list").uniq.size : 0
puts "baseline-excluded: #{base.size} files (#{base.map { |b| b[3] }.tally.map { |k, v| "#{v}x #{k}" }.join('; ')}); files with a verdict: #{done}"
File.write("#{res}/base_excluded.txt", base.map { |b| b.values_at(0, 3).join("\t") }.sort.join("\n") + "\n")
Dir["#{res}/*.tsv"].sort.each do |f|
  label = File.basename(f, '.tsv')
  next if label == 'base'
  rows = File.readlines(f, chomp: true).map { |l| l.split("\t", -1) }.reverse.uniq(&:first).reverse # a resumed run may repeat a file
  same = rows.count { |r| r[1] == 'same' }
  slow = rows.select { |r| r[1] == 'slow' }
  fail = rows.select { |r| r[1] == 'fail' }
  classes = fail.group_by { |r| r[3] }.transform_values(&:size).sort_by { |_, n| -n }
  edges = rows.sum { |r| r[4].to_s[/wb_edges=(\d+)/, 1].to_i }
  line = "#{label}: run=#{rows.size} same=#{same} fail=#{fail.size} slow=#{slow.size}"
  line += " wb_edges_reported=#{edges} (in #{rows.count { |r| r[4].to_s =~ /wb_edges=[1-9]/ }} files)" if rows.any? { |r| r[4].to_s.include?('wb_edges') }
  puts line
  crash = fail.count { |r| r[3] =~ /collector abort|VERIFY_WB|panic|SIG|signal/ }
  puts "    pass=#{same} crash=#{crash} differ=#{fail.size - crash} timeout=#{slow.size}  (pass = same output and exit status as the no-stress run)"
  File.write("#{res}/#{label}.pass.txt", rows.select { |r| r[1] == 'same' }.map(&:first).sort.join("\n") + "\n")
  classes.each { |c, n| puts "    #{n}\t#{c}" }
  File.write("#{res}/#{label}.fail.txt", fail.map { |r| r.values_at(0, 2, 3).join("\t") }.sort.join("\n") + "\n")
  File.write("#{res}/#{label}.slow.txt", slow.map { |r| r[0] }.sort.join("\n") + "\n")
  next if ARGV.include?('--quiet-lists')
  classes.first(5).each do |c, _|
    puts "  class: #{c}"
    fail.select { |r| r[3] == c }.first(2).each do |r|
      puts "    #{r[0]}:"
      tail = File.read("#{res}/fail/#{label}/#{r[0]}.tail", mode: 'rb') rescue ''
      t = tail.split("--- last 5 lines of the stress output\n", 2)[1].to_s
      t.lines.each { |l| puts "      | #{l.chomp.scrub[0, 200]}" }
    end
  end
end
