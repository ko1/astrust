# chunk: nil / :_separator / :_alone are tested by identity, the previous key is compared with ==
k = Class.new do
  def initialize(v) = @v = v
  def ==(o) = true
end
a = [k.new(1), k.new(1), k.new(2)]
p a.chunk { |e| e }.to_a.size
p a.chunk { |e| e }.to_a.map { |_, y| y.size }
p [1, 2, 3].chunk { |e| k.new(e) }.to_a.size
p [1, 1, 2].chunk { |e| e }.to_a
p [1, nil, 2, 3].chunk { |e| e }.to_a
p [1, 2, 3].chunk { |e| e == 2 ? :_separator : e }.to_a
p [1, 2, 3].chunk { |e| e == 2 ? :_alone : true }.to_a
p(([1].chunk { :_x }.to_a rescue $!.class))
