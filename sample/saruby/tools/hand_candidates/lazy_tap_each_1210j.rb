# Enumerator::Lazy#tap_each yields each element and passes it on
r = []
p (1..4).lazy.tap_each { |x| r << x }.map { |x| x * 2 }.first(2), r
p(((1..3).lazy.tap_each rescue [$!.class, $!.message]))
p [[1, 2], [3, 4]].lazy.tap_each { |*a| r << a }.to_a, r
p (1..3).lazy.tap_each { }.size, Enumerator::Lazy.instance_methods(false).include?(:tap_each)
