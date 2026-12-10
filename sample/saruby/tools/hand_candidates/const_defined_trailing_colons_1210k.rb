m = Module.new
['A::', '::', 'A::::B', '::A', 'A::B::', ''].each { |s| r = (m.const_defined?(s) rescue $!.message); p [s, r] }
['A::', '::A'].each { |s| r = (Object.const_get(s) rescue $!.message); p [s, r] }
