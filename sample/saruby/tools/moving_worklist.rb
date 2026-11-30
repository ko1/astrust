#!/usr/bin/env ruby
# moving_worklist.rb BTDIR [LISTDIR]: the conversion work list from the gdb backtraces of a moving_gate.rb run's
# crashes (BTDIR/<file>.bt: lines "#N  function at src/file.rs:line", innermost first).
# For each crashed t/hand file the *owner* is the first frame that is not a generic accessor or call helper: the
# function that kept a stale Value.  Prints, most files first: per source file the number of t/hand files it owns and
# its owner functions; then the files with no saruby frame.  With LISTDIR writes LISTDIR/<src file>.list: the t/hand
# files each source file owns (the subset to run with `moving_gate.rb --list` while converting that file).
# Counts are t/hand files.  The owner is where the crash shows, not always where the fix goes (a caller may have passed
# the stale value in): read the frames above it in the .bt file.
GENERIC = /\A(saruby::)?(vm::Ctx::(ary_vec|ary|ary_get|ary_len|ary_mut|ary_push|rstring|rstring_mut|str_bytes|str_enc|str_len|str_dup|str_eq|class|class_mut|hash|hash_mut|body_of|data|data_mut|proc_data|range|big|float|float_new|ivars|ivars_mut|obj_ivars_mut|alloc.*|str_new.*|ary_new.*)|heap::\w+|array::.*|string::(str_append_str)|hash::(hash_get_opt|hash_set|hash_aset.*|lookup.*|key_hash|ruby_hash|hash_of_obj)|vm::(real_class_of|class_of|ancestors|search_method|lookup_method|lookup_site|call_slow|call_cached\w*|cc_fast.*|site_fast.*|funcall\w*|invoke\w*|ivar_get\w*|ivar_set\w*)|stack::with_args.*|args::enter_v.*|gc::.*|vm::Ctx::park.*|astrust_gc::.*|core::.*|alloc::.*|std::.*)\z/
dir, listdir = ARGV
abort 'usage: moving_worklist.rb BTDIR [LISTDIR]' unless dir && File.directory?(dir)
by_src = Hash.new { |h, k| h[k] = Hash.new { |hh, kk| hh[kk] = [] } }
none = []
bts = Dir[File.join(dir, '*.bt')].sort
abort "no .bt files in #{dir}" if bts.empty?
bts.each do |f|
  name = File.basename(f, '.bt')
  frames = File.readlines(f).filter_map { |l| (m = l.match(/^#\d+\s+(\S+?)(?:<.*)? at (src\/\S+?):(\d+)/)) && [m[1].sub(/::\{closure.*\z/, '').sub(/::\z/, ''), m[2]] }.select { _1[0].start_with?('saruby::') }
  owner = frames.find { |fn, _| fn !~ GENERIC }
  if owner then by_src[owner[1]][owner[0].sub(/\Asaruby::/, '')] << name else none << name end
end
total = bts.size
puts "crashed files with a backtrace: #{total}; with an owner frame: #{total - none.size}; without: #{none.size}"
by_src.sort_by { |_, fns| -fns.values.sum(&:size) }.each do |src, fns|
  n = fns.values.sum(&:size)
  puts format('%5d  %s', n, src)
  fns.sort_by { -_2.size }.first(12).each { |fn, fs| puts format('       %4d  %s', fs.size, fn) }
  more = fns.size - 12
  puts "             (+ #{more} more functions)" if more > 0
  if listdir
    Dir.mkdir(listdir) unless File.directory?(listdir)
    File.write(File.join(listdir, src.tr('/', '_') + '.list'), fns.values.flatten.uniq.sort.map { "#{_1}\n" }.join)
  end
end
puts "no saruby owner frame (fault outside saruby, or gdb timed out): #{none.size}"
