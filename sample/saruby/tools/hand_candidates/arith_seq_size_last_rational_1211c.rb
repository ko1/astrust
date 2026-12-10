# ArithmeticSequence#size / #last with Rational or Float step over a huge range are computed, not enumerated
def t; p yield; rescue Exception => e; p [e.class, e.message]; end
t { (-(2**70)..0).step(1r).size }
t { (1..2**70).step(1r).size }
t { (1..2**70).step(0.5).size }
t { (1..2**70).step(0.5).last }
t { (1..2**70).step(0.5).last(2) }
t { (1..2**70).step(1r).last }
t { (1..10).step(0.5).last(3) }
t { (1..10).step(1/3r).last }
t { (1..10).step(1/3r).size }
