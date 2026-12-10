# Time.at with a bad unit names it by to_s, not inspect
[:foo, "bar", 1, nil].each do |u|
  begin; Time.at(1, 5, u); rescue ArgumentError => e; p e.message; end
end
p Time.at(1, 5, :millisecond).nsec
