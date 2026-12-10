# Time#+ / #- take an exact-number-like object that answers to_r and to_int through respond_to_missing? / method_missing
# (a SimpleDelegator); a String, nil or a non-numeric one is still a TypeError
require 'delegate'
class Y
  def initialize(x) = @x = x
  def respond_to_missing?(n, p = false) = @x.respond_to?(n, p)
  def method_missing(n, *a) = @x.__send__(n, *a)
end
t0 = Time.utc(2000, 1, 1)
p t0 + SimpleDelegator.new(1), t0 + SimpleDelegator.new(1.0), t0 + SimpleDelegator.new(Rational(1, 1)), t0 - SimpleDelegator.new(1)
p t0 + Y.new(1), t0 + Y.new(Rational(1, 2)), t0 - Y.new(2)
p((t0 + nil rescue $!), (t0 + "1" rescue $!), (t0 + SimpleDelegator.new("1") rescue $!), (t0 + Y.new("1") rescue $!))
p((t0 + Object.new rescue $!.class), (t0 + Time.utc(2001) rescue $!))
GC.start
p t0 + SimpleDelegator.new(3)
