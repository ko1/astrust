a = [1, 2, 1, 2]
p a.rindex(1, offset: 1)
p a.rindex(1, offset: 3)
p a.rindex(1, offset: 4)
p a.rindex(1, offset: 10)
p a.rindex(2, offset: -2)
p a.rindex(1, offset: -4)
p a.rindex(1, offset: -5)
p a.rindex(2, offset: 0)
p a.rindex(1, offset: 0)
p [].rindex(1, offset: 0)
p [].rindex(1, offset: -1)
p a.rindex(offset: 2) { |x| x == 2 }
p a.rindex(offset: 10) { |x| x == 1 }
p a.rindex(offset: -3) { |x| x == 2 }
p a.rindex(offset: -9) { |x| x == 2 }
p a.rindex(1, offset: 2.9)
p [4, 2, 1, 5, 1, 3].rindex(1, offset: 2)
