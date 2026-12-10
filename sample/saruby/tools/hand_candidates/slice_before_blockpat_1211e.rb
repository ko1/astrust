# Enumerable#slice_before with a pattern and a block: ArgumentError (given N, expected 0); slice_after says "both pattern and block are given".
o = [1,2,3,4,5]
p((o.slice_before(1) { } rescue [$!.class, $!.message]))
p((o.slice_after(1) { } rescue [$!.class, $!.message]))
p((o.each.slice_before(1) { } rescue [$!.class, $!.message]))
p((o.each.slice_after(1) { } rescue [$!.class, $!.message]))
p((o.slice_before(1, 2) rescue [$!.class, $!.message]))
p((o.slice_after(1, 2) rescue [$!.class, $!.message]))
p((o.slice_after rescue [$!.class, $!.message]))
