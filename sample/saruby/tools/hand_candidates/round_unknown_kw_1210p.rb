# round(half:) with several unknown keywords names all of them
[1, 1.5, 2r].each do |x|
  p((x.round(foo: 1, bar: 2) rescue [$!.class, $!.message]))
  p((x.round(foo: 1) rescue [$!.class, $!.message]))
  p((x.round(half: :up, foo: 1) rescue [$!.class, $!.message]))
end
