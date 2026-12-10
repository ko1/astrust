# String#upto where the receiver is longer than the end but sorts below it: yields the receiver once
p "Ab".upto("B").to_a, "Ab".upto("B", true).to_a, "Zb".upto("B").to_a
p "aaa".upto("b").to_a, "Ab".upto("Ab").to_a, "B".upto("Ab").to_a
p ObjectSpace.respond_to?(:_id2ref, true)
