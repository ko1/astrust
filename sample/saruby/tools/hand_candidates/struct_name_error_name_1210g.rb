S9 = Struct.new(:does_exist)
v9 = S9.new(1)
[:nope, "nope"].each do |k|
  begin
    v9[k]
  rescue NameError => e
    p [e.class, e.message, e.name, e.receiver.class]
  end
  begin
    v9[k] = 1
  rescue NameError => e
    p [e.class, e.message, e.name, e.receiver.class]
  end
end
