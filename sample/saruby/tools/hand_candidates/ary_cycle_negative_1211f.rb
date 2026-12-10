# Array#cycle with a negative count yields nothing (it must not loop forever).
require "timeout"
a = [1, 2]
Timeout.timeout(5) do
  p a.cycle(-1).to_a
  p a.cycle(-5) { |x| raise "yielded" }
  p a.cycle(0).to_a
  p a.cycle(nil).first(3)
  p a.cycle(2).to_a
  p a.cycle(-1).size
  p [].cycle(-1).to_a
  p a.each_entry.cycle(-1).to_a
end
