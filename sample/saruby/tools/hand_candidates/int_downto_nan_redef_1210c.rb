# Integer#upto / #downto with a NaN end never stop (numeric.rb `until from > to`); a redefined Integer#> / #< answering nil is an ArgumentError
a = []; 5.downto(Float::NAN) { |x| a << x; break if a.size == 3 }; p a
a = []; 1.upto(Float::NAN) { |x| a << x; break if a.size == 3 }; p a
a = []; (2**64).downto(Float::NAN) { |x| a << x; break if a.size == 2 }; p a
p 5.downto(Float::NAN).first(2), 5.downto(1.5).to_a, 5.downto(-Float::INFINITY).first(2)
pid = fork do
  $VERBOSE = nil
  class Integer; def >(o) = nil; def <(o) = nil; end
  [-> { 1.upto(3.5) {} }, -> { 3.downto(1.5) {} }, -> { 1.upto(3) {} }, -> { 3.downto(1) {} }].each do |pr|
    begin; pr.call; p :ok; rescue ArgumentError => e; p e.message; end
  end
end
Process.wait(pid)
