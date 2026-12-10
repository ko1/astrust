# a ruby2_keywords-flagged method / proc reports an anonymous ** in #parameters
class R2
  def fwd(a, *args, &blk) = [a, args]
  ruby2_keywords :fwd
  def plain(a, *args, &blk) = [a, args]
end
p R2.instance_method(:fwd).parameters
p R2.instance_method(:plain).parameters
p proc { |*a| }.ruby2_keywords.parameters
p proc { |a, *r| }.parameters
