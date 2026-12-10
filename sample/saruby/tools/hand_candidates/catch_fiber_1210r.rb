# catch tags are per fiber: a throw inside Enumerator#next / a Fiber does not reach a catch outside it
def g
  r = yield
  r
rescue Exception => e
  [e.class, e.message, (e.tag rescue nil)]
end
p g { e = Enumerator.new { |y| y << 1; throw :a, :in_enum }; catch(:a) { e.next; e.next } }
p g { f = Fiber.new { throw :b, 1 }; catch(:b) { f.resume } }
p g { f = Fiber.new { catch(:c) { throw :c, 2 } }; catch(:c) { f.resume } }
p g { catch(:d) { Fiber.new { 1 }.resume; throw :d, 3 } }
p g { e = Enumerator.new { |y| y << catch(:e) { throw :e, 4 } }; catch(:e) { e.next } }
p g { catch(:f) { [1].each { throw :f, 5 } } }
