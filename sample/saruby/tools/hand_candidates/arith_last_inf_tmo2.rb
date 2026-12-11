# ArithmeticSequence#last with an infinite Float end raises FloatDomainError at once (it enumerated forever)
def t; p yield; rescue Exception => e; p [e.class, e.message]; end
t { (1..Float::INFINITY).step(1r).last }
t { (1..Float::INFINITY).step(1).last }
t { (1..Float::INFINITY).step(1.0).last }
t { (1..-Float::INFINITY).step(1r).last }
t { (1..Float::INFINITY).step(-1r).last }
t { (-Float::INFINITY..1).step(1r).last }
t { (1..Float::INFINITY).step(1r).last(2) }
t { (1..10).step(3r).last }
t { (1.0..2.0).step(0.5).last }
