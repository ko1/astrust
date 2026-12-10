a = [1, 2, 3]
[nil, 5, :a, 1.5].each do |v|
  r = begin; a.sample(random: v); :ok; rescue => e; [e.class, e.message]; end
  s = begin; a.shuffle(random: v); :ok; rescue => e; [e.class, e.message]; end
  t = begin; a.sample(2, random: v); :ok; rescue => e; [e.class, e.message]; end
  p [v.inspect, r, s, t]
end
