# ArithmeticSequence#inspect prints keyword values with to_s (nil is empty)
p 1.step(by: 2, to: nil), 1.step(by: 2, to: 5), 1.step(by: 2.5, to: 5.5), 1.step(5, by: 2)
puts 1.step(by: 2, to: nil).inspect
