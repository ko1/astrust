# Enumerator::Product after allocate / dup; ArithmeticSequence has no allocator (dup raises).
def r; yield; rescue Exception => e; [:exc, e.class, e.message[0, 60]]; end
pr = Enumerator.product([1, 2], [3, 4])
p r { pr.dup.class }
p r { pr.dup.to_a }
p r { pr.dup.size }
p r { pr.with_index.first(2) }
p r { pr.each_with_index { } }
p r { pr.with_object(1) { } }
p r { pr.next }
p r { Enumerator::Product.allocate.class }
p r { Enumerator::Product.allocate.inspect }
p r { 1.step(7, 3).dup }
p r { (1..10).step(3).dup }
p r { x = 1.step(7, 3); x.next; x.dup }
