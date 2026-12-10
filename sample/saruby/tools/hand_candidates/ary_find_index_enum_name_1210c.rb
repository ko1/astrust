# Array#find_index without a block: the Enumerator is named find_index (index and find_index shared one function)
a = [nil, 99, "cat", 99]
p a.find_index(offset: 1)
p a.index(offset: 1)
p a.find_index
p a.index
p a.find_index(offset: 1).each { |e| e == 99 }
p a.index(offset: 1).each { |e| e == 99 }
p a.find_index.inspect, a.rindex.inspect
