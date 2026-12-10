# Array#zip with a lambda block: a lambda of only 2+ required parameters takes the row spread; other shapes get the row as one argument.
def t(tag, l); [1].zip([2], &l); rescue ArgumentError => e; puts "#{tag}: AE #{e.message}"; end
t(1, ->(a, b) { p [a, b] })
t(2, ->(a, b, c = 3) { p [a, b, c] })
t(3, ->(a, *b) { p [a, b] })
t(4, ->(*a, b) { p [a, b] })
t(5, ->(a, k: 1) { p [a, k] })
t(6, ->(a, b, k: 1) { p [a, b, k] })
t(7, ->(a, (b, c)) { p [a, b, c] })
t(8, ->(a, b, c) { p [a, b, c] })
t(9, ->((a, b)) { p [a, b] })
t(10, ->(a, b = 1) { p [a, b] })
t(11, ->(a) { p a })
t(12, ->(*a) { p a })
t(13, proc { |a, b| p [a, b] })
t(14, ->() { p :none })
[1].zip([2], [3], &->(a, b) { p [a, b] }) rescue p $!.message
[1, 2].zip([3, 4], &->(a, b) { p [a, b] })
r = [1, 2].zip([3, 4], &->(a, b) { a + b })
p r
