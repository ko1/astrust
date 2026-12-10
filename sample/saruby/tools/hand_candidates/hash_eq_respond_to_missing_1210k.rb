# Hash#== with a non-Hash asks rb_respond_to(:to_hash), which respond_to_missing? answers too
class P
  def initialize(h) = @h = h
  def ==(o) = o == @h
  def respond_to_missing?(s, p = false) = @h.respond_to?(s, p)
  def method_missing(s, ...) = @h.send(s, ...)
end
p({a: 1} == P.new({a: 1}), {a: 1} == P.new({a: 2}), {a: 1}.eql?(P.new({a: 1})))
class Q; def to_hash = {}; def ==(o) = :yes; end
p({} == Q.new)
