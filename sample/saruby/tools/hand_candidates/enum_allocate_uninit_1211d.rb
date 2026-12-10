# Enumerator.allocate の未初期化: next 等が SEGV していた。CRuby は ArgumentError「uninitialized enumerator」(todo cruby_cov/error_core:type_data_alloc, 2026-12-05)
$stdout.sync = true
%i[next peek next_values peek_values rewind size each inspect to_s dup clone with_index each_with_index with_object to_a first take lazy map each_slice + hash].each do |m|
  r = begin
    e = Enumerator.allocate
    case m
    when :with_index, :each_with_index, :each, :map then e.send(m) { }
    when :with_object then e.send(m, 1) { }
    when :take then e.take(1)
    when :each_slice then e.each_slice(2) { }
    when :+ then e + [1]
    else e.send(m)
    end
  rescue Exception => x
    [x.class, x.message]
  end
  puts "#{m}: #{r.is_a?(Array) ? r.inspect : r.class}"
end
{ select: ->(e) { e.select { } }, reject: ->(e) { e.reject { } }, zip: ->(e) { e.zip([1]) }, each_cons: ->(e) { e.each_cons(2) { } },
  group_by: ->(e) { e.group_by { } }, partition: ->(e) { e.partition { } }, minmax: ->(e) { e.minmax }, uniq: ->(e) { e.uniq },
  find_index: ->(e) { e.find_index(1) }, tally: ->(e) { e.tally }, filter_map: ->(e) { e.filter_map { } }, take_while: ->(e) { e.take_while { } },
  drop_while: ->(e) { e.drop_while { } }, drop: ->(e) { e.drop(1) }, flat_map: ->(e) { e.flat_map { } }, grep: ->(e) { e.grep(1) },
  entries: ->(e) { e.entries }, sort: ->(e) { e.sort },
  sum: ->(e) { e.sum }, count: ->(e) { e.count }, min: ->(e) { e.min }, include: ->(e) { e.include?(1) }, reduce: ->(e) { e.reduce(:+) } }.each do |n, f|
  r = begin; f.(Enumerator.allocate); rescue Exception => x; [x.class, x.message]; end
  puts "#{n}: #{r.is_a?(Array) ? r.inspect : r.class}"
end
class MyE < Enumerator; end
[:next, :size, :inspect, :each].each do |m|
  r = begin; MyE.allocate.send(m) { }; rescue Exception => x; [x.class, x.message]; end
  puts "MyE #{m}: #{r.inspect[0, 80]}"
end
e = Enumerator.allocate
e.send(:initialize) { |y| y << 1 << 2 }
p [e.next, e.next, e.size]
p((Enumerator.allocate.next rescue $!.class))
