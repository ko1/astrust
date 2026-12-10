class NL; def to_str; "\n"; end; end
["a\r\n", "a\n\r", "a\n", "a\r", "a", "\r\n"].each do |s|
  p [s, s.chomp(NL.new), s.dup.chomp!(NL.new)]
end
